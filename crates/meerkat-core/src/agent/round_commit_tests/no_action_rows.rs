//! A turn that declares no action, through the real agent loop: where the
//! declaration is refused, what a run cursor carries of it, and how a run
//! resumed after a restart ends.
//!
//! The declaring tool of these rows answers as the builtin does: its own
//! answer says the turn ends, and the declaration rides typed on the
//! dispatch's outcome.

use super::*;
use meerkat_core::{KnownNoActionReason, NO_ACTION_TOOL_NAME, NoActionDeclaration};

/// A tool whose call waits for an external callback.
pub(super) const ASK: &str = "ask_user";
/// A tool that appends an assistant message after the round's results.
pub(super) const NOTE: &str = "append_note";
/// What [`NOTE`] appends.
pub(super) const NOTE_TEXT: &str = "a note a sibling tool appended";

/// The model's answer if it is asked after a declaration: no row expects it.
const ASKED_AGAIN: &str = "the model was asked again";

fn declaring_tools() -> Vec<ToolDef> {
    let mut tools = RecordingTools::probes();
    for name in [NO_ACTION_TOOL_NAME, ASK, NOTE] {
        tools.push(ToolDef::new(
            name,
            "fixture",
            serde_json::json!({ "type": "object" }),
        ));
    }
    tools
}

fn declared(reason: KnownNoActionReason) -> Option<NoActionDeclaration> {
    Some(NoActionDeclaration::new(reason))
}

/// The body of a tool result that is JSON.
fn body(result: &ToolResult) -> serde_json::Value {
    serde_json::from_str(&result.text_content())
        .unwrap_or_else(|error| panic!("the result is JSON ({error}): {result:?}"))
}

fn result_of<'a>(results: &'a [ToolResult], call_id: &str) -> &'a ToolResult {
    results
        .iter()
        .find(|result| result.tool_use_id == call_id)
        .unwrap_or_else(|| panic!("no result for {call_id}: {results:?}"))
}

/// A refused declaration: an error result that says, typed, that nothing was
/// recorded and why, and that says nothing of a turn that ends.
fn assert_refused(result: &ToolResult, refusal: &str) {
    assert!(result.is_error, "a refusal is an error result: {result:?}");
    let body = body(result);
    assert_eq!(body["declared"], "no_action");
    assert_eq!(body["recorded"], false);
    assert_eq!(body["refusal"], refusal);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|text| text.starts_with("not recorded:")),
        "{body}"
    );
    assert!(
        body.get("turn").is_none(),
        "a refused declaration ends nothing: {body}"
    );
}

fn run_completed_declarations(events: &[AgentEvent]) -> Vec<Option<NoActionDeclaration>> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::RunCompleted { no_action, .. } => Some(no_action.clone()),
            _ => None,
        })
        .collect()
}

/// A run whose one round declares `reason`, driven to its end, and every
/// checkpoint it wrote.
struct DeclaredRun {
    result: meerkat_core::types::RunResult,
    /// The round's commit after its tools: the tail a restart right after
    /// that commit adopts.
    after_tools: (Session, RunCheckpointReceipt),
    /// The round's first commit, before its tools.
    before_tools: (Session, RunCheckpointReceipt),
}

async fn declared_run(calls: Vec<(&'static str, &'static str, &'static str)>) -> DeclaredRun {
    let client = ScriptedClient::new(vec![Step::Tools(calls), Step::Answer(ASKED_AGAIN)]);
    let tools = RecordingTools::new(declaring_tools(), None);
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
    let result = agent
        .run("start".into())
        .await
        .expect("the declared run completes");
    assert_eq!(client.calls(), 1, "a declared turn asks the model once");
    let commits = checkpointer.commits();
    let commit_at = |awaiting_model: bool| {
        commits
            .iter()
            .find(|(session, _)| {
                cursor_of(session).is_some_and(|cursor| {
                    matches!(cursor.resume_point, RunResumePoint::AwaitingModel) == awaiting_model
                })
            })
            .cloned()
            .expect("the round committed twice")
    };
    DeclaredRun {
        result,
        after_tools: commit_at(true),
        before_tools: commit_at(false),
    }
}

/// The commit after a round's tools carries the declaration they recorded;
/// the round's first commit, before its tools, carries none. A run resumed
/// from the commit after the tools ends as it declared: the model is not
/// asked, no tool runs, and the result and the terminal event are the ones
/// the interrupted run would have given.
#[tokio::test]
async fn a_run_resumed_after_a_declaring_rounds_commit_ends_as_declared_without_the_model() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"already_done"}"#,
    )])
    .await;
    assert_eq!(
        live.result.no_action,
        declared(KnownNoActionReason::AlreadyDone)
    );
    assert_eq!(
        cursor_of(&live.before_tools.0)
            .expect("the first commit")
            .loop_state
            .no_action,
        None,
        "nothing is declared before the round's tools ran"
    );
    let (tail, receipt) = live.after_tools.clone();
    let cursor = cursor_of(&tail).expect("the commit after the tools");
    assert_eq!(
        cursor.loop_state.no_action,
        declared(KnownNoActionReason::AlreadyDone),
        "the commit after the tools carries what they declared"
    );

    let client = ScriptedClient::new(vec![Step::Answer(ASKED_AGAIN)]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let mut agent = build_agent(
        tail,
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let resumed = agent
        .resume_run(cursor.clone(), receipt, Some(tx), None, Vec::new())
        .await
        .expect("the resumed run completes");

    assert_eq!(
        client.calls(),
        0,
        "the model is not asked again for what it declared"
    );
    assert!(tools.dispatched().is_empty(), "no tool runs again");
    assert_eq!(
        resumed.no_action,
        declared(KnownNoActionReason::AlreadyDone)
    );
    assert_eq!(resumed.text, live.result.text);
    assert_eq!(resumed.turns, live.result.turns);
    assert_eq!(resumed.tool_calls, live.result.tool_calls);
    assert!(resumed.structured_output.is_none());

    let events = drain(&mut rx);
    assert!(
        matches!(
            events.first(),
            Some(AgentEvent::RunResumed {
                run_id,
                resume_point: meerkat_core::RunResumePointKind::AwaitingModel,
                ..
            }) if *run_id == cursor.run_id
        ),
        "the resumed run opens with RunResumed: {events:?}"
    );
    assert_eq!(
        run_completed_declarations(&events),
        vec![declared(KnownNoActionReason::AlreadyDone)],
        "one completion, carrying the declaration: {events:?}"
    );
    assert!(
        !events.iter().any(|event| matches!(
            event,
            AgentEvent::TurnStarted { .. }
                | AgentEvent::TurnCompleted { .. }
                | AgentEvent::ToolCallRequested { .. }
        )),
        "the resumed run makes no model turn and requests no call: {events:?}"
    );

    // The transcript is the one the commit wrote: the declaring message and
    // its result, once.
    let session = agent.session();
    assert_eq!(assistant_rows(session).len(), 1);
    assert_eq!(tool_results(session).len(), 1);
    assert!(
        cursor_of(session).is_none(),
        "the run's end clears the cursor"
    );
}

/// A run stopped between the two commits of a declaring round resumes at
/// the round: its calls are dispatched again without the model, so the
/// declaration is made again, once, with the same reason, and the run ends
/// as declared.
#[tokio::test]
async fn a_run_resumed_inside_a_declaring_round_declares_again_once_and_ends() {
    let stopped = stop_inside_first_round(
        vec![
            ("call-1", "probe", "{}"),
            ("call-na", NO_ACTION_TOOL_NAME, r#"{"reason":"superseded"}"#),
        ],
        declaring_tools(),
        "probe",
    )
    .await;
    assert!(matches!(
        stopped.cursor.resume_point,
        RunResumePoint::ToolsPending { .. }
    ));
    assert_eq!(
        stopped.cursor.loop_state.no_action, None,
        "the first commit precedes the declaration"
    );

    let client = ScriptedClient::new(vec![Step::Answer(ASKED_AGAIN)]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        stopped.tail.clone(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        false,
        None,
    )
    .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let resumed = agent
        .resume_run(
            stopped.cursor.clone(),
            stopped.receipt.clone(),
            Some(tx),
            None,
            Vec::new(),
        )
        .await
        .expect("the resumed run completes");

    assert_eq!(
        client.calls(),
        0,
        "the staged round stands in for the model"
    );
    let mut dispatched = tools
        .dispatched()
        .into_iter()
        .map(|(call_id, _)| call_id)
        .collect::<Vec<_>>();
    dispatched.sort();
    assert_eq!(
        dispatched,
        ["call-1", "call-na"],
        "each staged call is dispatched again, once"
    );
    assert_eq!(resumed.no_action, declared(KnownNoActionReason::Superseded));
    assert_eq!(resumed.turns, 1);
    assert_eq!(resumed.tool_calls, 2);

    let events = drain(&mut rx);
    assert_eq!(
        run_completed_declarations(&events),
        vec![declared(KnownNoActionReason::Superseded)],
        "{events:?}"
    );
    let session = agent.session();
    let results = tool_results(session);
    assert_eq!(results.len(), 2, "the round's results, once: {results:?}");
    let answer = result_of(&results, "call-na");
    assert!(!answer.is_error);
    assert_eq!(body(answer)["turn"], "ends");
    assert_eq!(body(answer)["reason"], "superseded");

    // The resumed round's commit after its tools carries the declaration
    // made again, the same reason, once.
    let carried = checkpointer
        .commits()
        .iter()
        .filter_map(|(session, _)| cursor_of(session))
        .filter_map(|cursor| cursor.loop_state.no_action)
        .collect::<Vec<_>>();
    assert_eq!(
        carried,
        vec![NoActionDeclaration::new(KnownNoActionReason::Superseded)]
    );
}

/// The carried reason is a vocabulary that may grow. A cursor that carries a
/// word this build does not know is read, the word is kept as written, and
/// the resumed run continues as a run without the member does: with its next
/// model request. It does not end with a reason its machine cannot record.
#[tokio::test]
async fn a_resumed_run_that_does_not_know_the_carried_word_asks_the_model() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"already_done"}"#,
    )])
    .await;
    let (tail, receipt) = live.after_tools.clone();
    let cursor = cursor_of(&tail).expect("the commit after the tools");

    // The same cursor as another build wrote it, with a word of its own.
    let mut stored = serde_json::to_value(&cursor).expect("the cursor encodes");
    stored["loop_state"]["no_action"]["reason"] = serde_json::json!("deferred_to_owner");
    let cursor: SessionRunCursor =
        serde_json::from_value(stored.clone()).expect("a word this build does not know decodes");
    assert_eq!(
        serde_json::to_value(&cursor).expect("the cursor encodes"),
        stored,
        "the word is written back as it was written"
    );
    let mut tail = tail;
    tail.set_run_cursor(&cursor).expect("the cursor encodes");

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let mut agent = build_agent(
        tail,
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    let resumed = agent
        .resume_run(cursor, receipt, None, None, Vec::new())
        .await
        .expect("the resumed run completes");
    assert_eq!(client.calls(), 1, "the run makes its next model request");
    assert_eq!(resumed.text, "done");
    assert_eq!(resumed.no_action, None);
}

/// A copy of `RunLoopCarryOver` as released in v0.9.19
/// (`crates/meerkat-core/src/session.rs`, lines 3953 to 3987 at that tag):
/// the same members with the same serde attributes, and no member for a
/// declaration.
#[derive(Debug, serde::Deserialize)]
struct ReleasedRunLoopCarryOver {
    #[serde(default)]
    turn_count: u32,
    #[serde(default)]
    tool_call_count: u32,
    #[serde(default)]
    has_visible_or_actionable_output: bool,
    #[serde(default)]
    turn_elapsed_ms: u64,
    #[serde(default)]
    usage: Option<crate::session::RunUsageCarryOver>,
    #[serde(default)]
    pending_ops: Vec<crate::session::RoundPendingOperation>,
    #[serde(default)]
    staged_model_routing: Option<crate::session::StagedModelRoutingCarryOver>,
    #[serde(default)]
    model_operation_sequence: u64,
}

/// The released reader decodes a cursor whose loop state carries the
/// declaration: it has no member for it, ignores it and reads every member
/// it has unchanged. A cursor of a round that declared nothing is written
/// without the member.
#[tokio::test]
async fn a_released_reader_decodes_a_cursor_that_carries_a_declaration() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"waiting_on_another"}"#,
    )])
    .await;
    let cursor = cursor_of(&live.after_tools.0).expect("the commit after the tools");
    let written = serde_json::to_value(&cursor.loop_state).expect("the loop state encodes");
    assert_eq!(
        written["no_action"],
        serde_json::json!({ "reason": "waiting_on_another" })
    );
    let released: ReleasedRunLoopCarryOver =
        serde_json::from_value(written).expect("the released reader decodes the loop state");
    assert_eq!(released.turn_count, cursor.loop_state.turn_count);
    assert_eq!(released.tool_call_count, cursor.loop_state.tool_call_count);
    assert_eq!(
        released.has_visible_or_actionable_output,
        cursor.loop_state.has_visible_or_actionable_output
    );
    assert_eq!(released.turn_elapsed_ms, cursor.loop_state.turn_elapsed_ms);
    assert_eq!(released.usage, cursor.loop_state.usage);
    assert_eq!(released.pending_ops, cursor.loop_state.pending_ops);
    assert_eq!(
        released.staged_model_routing,
        cursor.loop_state.staged_model_routing
    );
    assert_eq!(
        released.model_operation_sequence,
        cursor.loop_state.model_operation_sequence
    );

    let undeclared = cursor_of(&live.before_tools.0).expect("the first commit");
    assert!(
        serde_json::to_value(&undeclared.loop_state)
            .expect("the loop state encodes")
            .get("no_action")
            .is_none(),
        "a loop state without a declaration is written without the member"
    );
}

/// A declared turn reports what its own declaring message said. A sibling
/// tool of the round that appended an assistant message after the round's
/// results does not become the turn's text.
#[tokio::test]
async fn a_declared_turn_reports_its_own_message_not_one_a_sibling_tool_appended() {
    let live = declared_run(vec![
        ("call-note", NOTE, "{}"),
        (
            "call-na",
            NO_ACTION_TOOL_NAME,
            r#"{"reason":"nothing_to_do"}"#,
        ),
    ])
    .await;
    assert_eq!(
        live.result.no_action,
        declared(KnownNoActionReason::NothingToDo)
    );
    assert_eq!(
        live.result.text, "",
        "the declaring message said nothing; the sibling's appended message is not its text"
    );
    assert!(
        assistant_rows(&live.after_tools.0).iter().any(|row| {
            row.blocks.iter().any(
                |block| matches!(block, AssistantBlock::Text { text, .. } if text == NOTE_TEXT),
            )
        }),
        "the sibling's message is in the transcript"
    );
}

/// A copy of `SessionEffect` as released in v0.9.19
/// (`crates/meerkat-core/src/ops.rs`, lines 83 to 104 at that tag): the same
/// tag and the same closed set of three values.
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "effect_type", rename_all = "snake_case")]
enum ReleasedSessionEffect {
    ReplaceMobToolAuthorityContext {
        #[allow(dead_code)]
        authority_context: crate::service::MobToolAuthorityContext,
    },
    RequestDeferredTools {
        #[allow(dead_code)]
        authorities: Vec<crate::session::DeferredToolLoadAuthority>,
    },
    AppendAssistantBlocks {
        blocks: Vec<AssistantBlock>,
    },
}

/// A declaration in a reply whose other call suspends the turn for an
/// external callback is not recorded, and its call is answered so, typed:
/// the turn is suspended, not ended. The staged batch, the one stored holder
/// of a round's session effects, holds the sibling's effect and no value the
/// released reader does not know: a declaration is no session effect and
/// nothing stores it.
#[tokio::test]
async fn a_declaration_beside_a_suspending_call_is_answered_not_recorded_and_never_staged() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![
            ("call-ask", ASK, "{}"),
            (
                "call-na",
                NO_ACTION_TOOL_NAME,
                r#"{"reason":"nothing_to_do"}"#,
            ),
            ("call-note", NOTE, "{}"),
        ]),
        Step::Answer(ASKED_AGAIN),
    ]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
    let error = agent
        .run("start".into())
        .await
        .expect_err("the callback suspends the turn");
    assert!(
        matches!(error, AgentError::CallbackPending { .. }),
        "{error:?}"
    );
    assert_eq!(client.calls(), 1);

    let batch = agent
        .session()
        .pending_callback_tool_batch()
        .expect("the staged batch decodes")
        .expect("the suspended batch is staged");
    assert_eq!(batch.pending_tool_use_ids, ["call-ask"]);
    assert_refused(
        result_of(&batch.completed_results, "call-na"),
        "turn_suspended",
    );
    assert!(!result_of(&batch.completed_results, "call-note").is_error);

    // The stored record, as written, read with the released enum.
    let stored = agent
        .session()
        .metadata()
        .get(crate::session::SESSION_PENDING_CALLBACK_BATCH_KEY)
        .cloned()
        .expect("the staged batch is stored");
    let effects: Vec<ReleasedSessionEffect> =
        serde_json::from_value(stored["batch"]["session_effects"].clone())
            .expect("the released reader decodes every staged effect");
    assert!(
        matches!(
            effects.as_slice(),
            [ReleasedSessionEffect::AppendAssistantBlocks { blocks }]
                if matches!(blocks.as_slice(), [AssistantBlock::Text { text, .. }] if text == NOTE_TEXT)
        ),
        "the batch stages the sibling's effect and nothing else: {effects:?}"
    );
}

/// A run that must answer in a required output form cannot end by declaring
/// no action: the declaration is refused, typed, the turn goes on, and the
/// run ends with its answer in that form and without a declaration.
#[tokio::test]
async fn a_run_that_owes_a_structured_answer_refuses_the_declaration_and_goes_on() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![(
            "call-na",
            NO_ACTION_TOOL_NAME,
            r#"{"reason":"nothing_to_do"}"#,
        )]),
        Step::Answer("the answer is 42"),
        Step::Answer(r#"{"answer": "42"}"#),
    ]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let schema = meerkat_core::OutputSchema::new(serde_json::json!({
        "type": "object",
        "properties": { "answer": { "type": "string" } },
        "required": ["answer"]
    }))
    .expect("a schema");
    let mut agent: TestAgent = AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        .output_schema(schema)
        .build_standalone(Arc::clone(&client), Arc::clone(&tools), Arc::new(NoopStore))
        .await;
    let result = agent
        .run("What is the answer?".into())
        .await
        .expect("the run completes with its answer");

    assert_eq!(
        client.calls(),
        3,
        "the declaring turn, the turn after the refusal, and the extraction"
    );
    assert_eq!(result.no_action, None, "the run did not end as declared");
    assert_eq!(
        result
            .structured_output
            .as_ref()
            .expect("the answer in its form")["answer"],
        "42"
    );
    let results = tool_results(agent.session());
    assert_refused(result_of(&results, "call-na"), "output_form_required");
}

/// A call the host dispatches itself runs in no round of a turn: a
/// declaration there has no turn to end. The call is answered with the typed
/// refusal, as a tool result and not as a failure of the dispatch, and
/// nothing of the declaration is left to apply.
#[tokio::test]
async fn a_declaration_in_a_call_the_host_dispatches_is_refused_typed() {
    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "host-1".into(),
            NO_ACTION_TOOL_NAME.into(),
            serde_json::json!({ "reason": "nothing_to_do" }),
        ))
        .await
        .expect("the host call is answered, not failed");
    assert_refused(&outcome.result, "no_turn_round");
    assert_eq!(
        outcome.no_action_declaration(),
        None,
        "nothing of the declaration is left on the outcome"
    );
    assert!(
        outcome.session_effects.is_empty(),
        "and no session effect stands in for it: {:?}",
        outcome.session_effects
    );
    assert_eq!(
        tools.dispatched(),
        vec![("host-1".to_string(), None)],
        "the call ran once, outside any round"
    );
}

/// An agent on a turn authority that records no declaration, as a host's
/// own authority without a machine field for one.
async fn build_agent_recording_no_declaration(
    session: Session,
    client: &Arc<ScriptedClient>,
    tools: &Arc<RecordingTools>,
    checkpointer: Option<Arc<RecordingCheckpointer>>,
    content_turn: bool,
) -> TestAgent {
    let mut builder = AgentBuilder::new()
        .resume_session(session)
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::recording_no_declaration(),
        ));
    if content_turn {
        builder = builder.with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        );
    }
    if let Some(checkpointer) = checkpointer {
        builder = builder.with_checkpointer(checkpointer);
    }
    builder
        .build_standalone(Arc::clone(client), Arc::clone(tools), Arc::new(NoopStore))
        .await
}

/// A turn authority that records no declaration cannot end a turn by one:
/// the declaring call is answered with the typed refusal, the turn goes on,
/// and the run ends with the model's own answer and without a declaration.
#[tokio::test]
async fn an_authority_that_records_no_declaration_refuses_it_and_the_turn_goes_on() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![(
            "call-na",
            NO_ACTION_TOOL_NAME,
            r#"{"reason":"nothing_to_do"}"#,
        )]),
        Step::Answer("nothing here needs me"),
    ]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let mut agent =
        build_agent_recording_no_declaration(fresh_session(), &client, &tools, None, true).await;
    let result = agent
        .run("start".into())
        .await
        .expect("the run completes with the model's answer");

    assert_eq!(
        client.calls(),
        2,
        "the declaring turn and the turn after the refusal"
    );
    assert_eq!(result.no_action, None, "the run did not end as declared");
    assert_eq!(result.text, "nothing here needs me");
    let results = tool_results(agent.session());
    assert_refused(result_of(&results, "call-na"), "not_supported");
}

/// A cursor that carries a declaration, resumed on a turn authority that
/// records none: the run cannot end as declared there, so it asks the model,
/// as a run resumed without the member does.
#[tokio::test]
async fn a_resumed_run_on_an_authority_that_records_no_declaration_asks_the_model() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"already_done"}"#,
    )])
    .await;
    let (tail, receipt) = live.after_tools.clone();
    let cursor = cursor_of(&tail).expect("the commit after the tools");
    assert_eq!(
        cursor.loop_state.no_action,
        declared(KnownNoActionReason::AlreadyDone)
    );

    let client = ScriptedClient::new(vec![Step::Answer("it is done already")]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let mut agent = build_agent_recording_no_declaration(
        tail,
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
    )
    .await;
    let resumed = agent
        .resume_run(cursor, receipt, None, None, Vec::new())
        .await
        .expect("the resumed run completes");

    assert_eq!(client.calls(), 1, "the model is asked");
    assert!(tools.dispatched().is_empty(), "no tool runs again");
    assert_eq!(resumed.no_action, None);
    assert_eq!(resumed.text, "it is done already");
}
