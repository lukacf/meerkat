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

/// How many completions of a run `events` hold.
fn run_completed_count(events: &[AgentEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, AgentEvent::RunCompleted { .. }))
        .count()
}

/// What the session has on record for its last run: the declaration, if
/// that run ended by declaring.
fn recorded(session: &Session) -> Option<NoActionDeclaration> {
    session.no_action_record().map(|record| record.declaration)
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
    /// The session as the run's end left it.
    session: Session,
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
        session: agent.session().clone(),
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
        recorded(&live.session),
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
        recorded(agent.session()),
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
        run_completed_count(&events),
        1,
        "one completion: {events:?}"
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
    assert_eq!(
        recorded(agent.session()),
        declared(KnownNoActionReason::Superseded)
    );
    assert_eq!(resumed.turns, 1);
    assert_eq!(resumed.tool_calls, 2);

    let events = drain(&mut rx);
    assert_eq!(run_completed_count(&events), 1, "{events:?}");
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
    assert_eq!(recorded(agent.session()), None);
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
        recorded(&live.session),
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
    assert_eq!(
        recorded(agent.session()),
        None,
        "the run did not end as declared"
    );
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

/// A turn that answers a prompt a person or a caller sent cannot end by
/// declaring no action. The runtime that starts the turn says so in the
/// turn's overlay; the declaration is then refused, typed, the turn goes on,
/// and the run ends with the model's prose and without a declaration. The
/// same agent's next turn, started without the entry, may end by one.
#[tokio::test]
async fn a_turn_that_answers_an_operator_prompt_refuses_the_declaration_and_goes_on() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![(
            "call-na",
            NO_ACTION_TOOL_NAME,
            r#"{"reason":"nothing_to_do"}"#,
        )]),
        Step::Answer("the build is green"),
        Step::Tools(vec![(
            "call-wake",
            NO_ACTION_TOOL_NAME,
            r#"{"reason":"nothing_to_do"}"#,
        )]),
    ]);
    let tools = RecordingTools::new(declaring_tools(), None);
    // Staging a turn overlay needs the generated tool visibility authority,
    // as a runtime-backed session has.
    let visibility: Arc<dyn crate::ToolVisibilityOwner> =
        Arc::new(crate::tool_scope::GeneratedTestToolVisibilityOwner::new());
    let mut agent: TestAgent = AgentBuilder::new()
        .resume_session(fresh_session())
        .with_turn_state_handle(Arc::new(
            crate::agent::test_turn_state_handle::TestTurnStateHandle::new(),
        ))
        .with_runtime_execution_kind_for_test(
            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        )
        .with_tool_visibility_owner(
            crate::tool_scope::generated_test_tool_visibility_owner_from(visibility),
        )
        .build_standalone(Arc::clone(&client), Arc::clone(&tools), Arc::new(NoopStore))
        .await;
    agent
        .set_turn_tool_overlay(Some(crate::service::TurnToolOverlay {
            dispatch_context: std::collections::BTreeMap::from([(
                crate::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
                serde_json::json!(true),
            )]),
            ..Default::default()
        }))
        .expect("the turn's overlay is set");
    let result = agent
        .run("What is the state of the build?".into())
        .await
        .expect("the run completes with the model's answer");

    assert_eq!(
        client.calls(),
        2,
        "the declaring request and the one after the refusal"
    );
    assert_eq!(result.text, "the build is green", "the caller is answered");
    assert_eq!(
        recorded(agent.session()),
        None,
        "the run did not end as declared"
    );
    let results = tool_results(agent.session());
    assert_refused(result_of(&results, "call-na"), "answers_operator_prompt");

    // The entry lives with the turn's overlay and is cleared with it: a
    // turn a wake starts, which carries none, ends by the declaration.
    agent
        .set_turn_tool_overlay(None)
        .expect("the turn's overlay is cleared");
    agent
        .run("A nightly check woke you.".into())
        .await
        .expect("the woken run completes");
    assert_eq!(client.calls(), 3, "the declaring request ends the turn");
    assert!(
        recorded(agent.session()).is_some(),
        "the woken run ended as declared"
    );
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
    assert_eq!(
        recorded(agent.session()),
        None,
        "the run did not end as declared"
    );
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
    assert_eq!(recorded(agent.session()), None);
    assert_eq!(resumed.text, "it is done already");
}

/// The run id a declared run's commit after its tools names.
fn run_of(live: &DeclaredRun) -> meerkat_core::lifecycle::RunId {
    cursor_of(&live.after_tools.0)
        .expect("the commit after the tools")
        .run_id
}

/// A declared run leaves ONE record of its end, on its session: the run and
/// the reason. Its result is the result of any completed run and holds no
/// member for the declaration, and the session's final save carries the
/// record without a run cursor. A run that answers in prose leaves nothing
/// on record, and the next run on the session removes an earlier record
/// when it starts.
#[tokio::test]
async fn a_declared_run_leaves_one_record_on_its_session_and_none_on_its_result() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"waiting_on_another"}"#,
    )])
    .await;
    let record = live
        .session
        .no_action_record()
        .expect("the declared run is on record");
    assert_eq!(record.run_id, run_of(&live));
    assert_eq!(
        Some(record.declaration),
        declared(KnownNoActionReason::WaitingOnAnother)
    );
    assert!(
        cursor_of(&live.session).is_none(),
        "the record is written with the save that removes the cursor"
    );
    let result = serde_json::to_value(&live.result).expect("the result encodes");
    assert!(
        result.get("no_action").is_none(),
        "the run's result is the result of any completed run: {result}"
    );

    // The next run on the session answers in prose: nothing stays on record.
    let client = ScriptedClient::new(vec![Step::Answer("an ordinary answer")]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let mut agent = build_agent(live.session.clone(), &client, &tools, None, true, None).await;
    let answered = agent
        .run("and now?".into())
        .await
        .expect("the next run completes");
    assert_eq!(answered.text, "an ordinary answer");
    assert_eq!(
        agent.session().no_action_record(),
        None,
        "the record speaks of the last run only"
    );
}

/// A later run by a build that does not know the record does not remove it:
/// such a build keeps the member as it is and appends its own run's
/// messages. The read then answers that nothing is on record, never the
/// earlier run's reason.
#[tokio::test]
async fn a_later_run_by_a_build_without_the_record_is_never_answered_with_the_old_reason() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"already_done"}"#,
    )])
    .await;
    assert!(live.session.no_action_record().is_some());

    // What a build without the record does on its next run: the member
    // stays, and the run's own messages follow, stamped with its run id.
    let mut session = live.session;
    session.push(Message::User(meerkat_core::types::UserMessage::text(
        "a later prompt".to_string(),
    )));
    let mut answer = BlockAssistantMessage::new(
        vec![AssistantBlock::Text {
            text: "a later answer".to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
    );
    answer.identity = meerkat_core::types::TranscriptMessageIdentity::default()
        .with_run_id(meerkat_core::lifecycle::RunId::new());
    session.push(Message::BlockAssistant(answer));
    assert!(
        session
            .metadata()
            .contains_key(crate::session::SESSION_NO_ACTION_RECORD_KEY),
        "the member is still in the document"
    );
    assert_eq!(
        session.no_action_record(),
        None,
        "the last run is another run: nothing is on record for it"
    );
}

/// The record is bound to its run and its session. A copy of it in another
/// session is not answered, a fork does not carry it, and a record whose
/// reason or run was edited is not answered: each reads as nothing on
/// record, never as a reason the session's last run did not declare.
#[tokio::test]
async fn a_copied_or_edited_record_is_not_answered() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"not_addressed_to_me"}"#,
    )])
    .await;
    let key = crate::session::SESSION_NO_ACTION_RECORD_KEY;
    let stored = live
        .session
        .metadata()
        .get(key)
        .cloned()
        .expect("the record is stored");

    // The same transcript and the same member, in another session.
    let mut copy = fresh_session();
    for message in live.session.messages() {
        copy.push(message.clone());
    }
    copy.set_metadata_unchecked_for_test(key, stored.clone());
    assert_ne!(copy.id(), live.session.id());
    assert_eq!(
        copy.no_action_record(),
        None,
        "a record copied into another session is not answered"
    );

    // A fork is another session.
    let fork = live.session.fork();
    assert_eq!(
        fork.no_action_record(),
        None,
        "a fork has no run of its own on record"
    );

    // Another reason under the same binding.
    let mut edited = live.session.clone();
    let mut value = stored.clone();
    value["reason"] = serde_json::json!("superseded");
    edited.set_metadata_unchecked_for_test(key, value);
    assert_eq!(
        edited.no_action_record(),
        None,
        "an edited reason is not answered"
    );

    // Another run under the same binding.
    let mut moved = live.session.clone();
    let mut value = stored.clone();
    value["run_id"] =
        serde_json::to_value(meerkat_core::lifecycle::RunId::new()).expect("a run id");
    moved.set_metadata_unchecked_for_test(key, value);
    assert_eq!(
        moved.no_action_record(),
        None,
        "a record moved to another run is not answered"
    );

    // Another place in the transcript under the same binding.
    let mut shifted = live.session.clone();
    let mut value = stored;
    value["transcript_len"] = serde_json::json!(live.session.messages().len() + 1);
    shifted.set_metadata_unchecked_for_test(key, value);
    assert_eq!(
        shifted.no_action_record(),
        None,
        "a record moved to another place in the transcript is not answered"
    );

    // A member that does not decode.
    let mut broken = live.session.clone();
    broken.set_metadata_unchecked_for_test(key, serde_json::json!("nothing_to_do"));
    assert_eq!(broken.no_action_record(), None);

    // Control: the untouched record is answered.
    assert_eq!(
        live.session
            .no_action_record()
            .map(|record| record.declaration),
        declared(KnownNoActionReason::NotAddressedToMe)
    );
}

/// A host cannot write the record through the session's raw metadata: the
/// key is the session's own.
#[test]
fn the_record_key_is_refused_to_raw_metadata_writes() {
    let mut session = fresh_session();
    session.set_metadata(
        crate::session::SESSION_NO_ACTION_RECORD_KEY,
        serde_json::json!({"run_id": "x", "reason": "nothing_to_do", "binding": "y"}),
    );
    assert!(
        !session
            .metadata()
            .contains_key(crate::session::SESSION_NO_ACTION_RECORD_KEY),
        "a raw write of the record's key is refused"
    );
}

/// A copy of the session document as v0.9.19 reads and writes it
/// (`crates/meerkat-core/src/session.rs` at that tag: `SessionSerde`, lines
/// 1075 to 1089, and the borrowed writer beside it): closed at the top
/// level, with metadata as an open map. Messages, times and usage are kept
/// as raw values here: the rows are about the top level and the map.
#[derive(Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
struct ReleasedSessionDocument {
    version: u32,
    id: serde_json::Value,
    messages: Vec<serde_json::Value>,
    created_at: serde_json::Value,
    updated_at: serde_json::Value,
    #[serde(default)]
    metadata: serde_json::Map<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    usage: Option<serde_json::Value>,
    #[serde(default)]
    model_routing_control: Vec<serde_json::Value>,
}

/// The document of `session` as the released reader decodes it.
fn released_document(session: &Session) -> ReleasedSessionDocument {
    serde_json::from_value(serde_json::to_value(session).expect("the session encodes"))
        .expect("the released reader decodes a document that carries the record")
}

/// The session this build reads from a document the released writer wrote.
fn reread(document: &ReleasedSessionDocument) -> Session {
    serde_json::from_value(serde_json::to_value(document).expect("the released writer encodes"))
        .expect("this build reads the rewritten document")
}

/// A build without the record reads the document that carries it (the
/// record adds no member at the document's closed top level; it is one
/// entry of the open metadata map) and writes the map back as it read it.
/// What this build then answers:
///
/// - after a rewrite alone, the record: the document is as the declared run
///   left it;
/// - after that build's later run that answered, nothing: the member is
///   still in the document, and the transcript no longer ends where the
///   declared run left it;
/// - after that build's later run that saved its prompt and no answer,
///   nothing, for the same reason.
///
/// The earlier run's reason is answered in none of them.
#[tokio::test]
async fn a_released_reader_keeps_the_record_and_its_later_runs_are_answered_with_nothing() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"superseded"}"#,
    )])
    .await;
    let key = crate::session::SESSION_NO_ACTION_RECORD_KEY;

    // Read and rewritten, nothing else.
    let document = released_document(&live.session);
    assert!(
        document.metadata.contains_key(key),
        "the released reader holds the member in its metadata map"
    );
    let rewritten = reread(&document);
    assert_eq!(
        rewritten.no_action_record(),
        live.session.no_action_record(),
        "a rewrite alone keeps the record"
    );
    assert_eq!(
        recorded(&rewritten),
        declared(KnownNoActionReason::Superseded)
    );

    // That build's later run, which answered: its prompt and its stamped
    // answer follow, and the member is still there.
    let prompt = serde_json::to_value(Message::User(meerkat_core::types::UserMessage::text(
        "a later prompt",
    )))
    .expect("a user message encodes");
    let mut answer = BlockAssistantMessage::new(
        vec![AssistantBlock::Text {
            text: "a later answer".to_string(),
            meta: None,
        }],
        StopReason::EndTurn,
    );
    answer.identity = meerkat_core::types::TranscriptMessageIdentity::default()
        .with_run_id(meerkat_core::lifecycle::RunId::new());
    let answer = serde_json::to_value(Message::BlockAssistant(answer)).expect("an answer encodes");

    let mut answered = released_document(&live.session);
    answered.messages.push(prompt.clone());
    answered.messages.push(answer);
    assert!(answered.metadata.contains_key(key));
    assert_eq!(
        reread(&answered).no_action_record(),
        None,
        "a later run that answered is never answered with the earlier run's reason"
    );

    // That build's later run, which saved its prompt and no answer.
    let mut unanswered = released_document(&live.session);
    unanswered.messages.push(prompt);
    assert!(unanswered.metadata.contains_key(key));
    assert_eq!(
        reread(&unanswered).no_action_record(),
        None,
        "a later run that left only its prompt is not answered with the earlier run's reason"
    );
}

/// The record has one writer in this build, the declared end of a run, and
/// no raw metadata call sets, backfills or removes it. What the binding
/// shows is that a stored record is consistent with its session, its run,
/// its reason and the transcript's length; it does not show who wrote the
/// document. A document written outside this API (by a writer of the
/// store, or decoded from bytes a host authored) is answered when it is
/// consistent: that is the stated limit, and the last assertion is its row.
#[tokio::test]
async fn the_record_has_one_writer_and_its_binding_shows_consistency_not_authorship() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"already_done"}"#,
    )])
    .await;
    let key = crate::session::SESSION_NO_ACTION_RECORD_KEY;
    let stored = live
        .session
        .metadata()
        .get(key)
        .cloned()
        .expect("the record is stored");

    // No raw call changes the member of a session that holds it.
    let mut session = live.session.clone();
    session.set_metadata(key, serde_json::json!("overwritten"));
    assert!(!session.backfill_metadata_if_absent(key, serde_json::json!("backfilled")));
    session.remove_metadata(key);
    assert_eq!(
        session.metadata().get(key),
        Some(&stored),
        "raw metadata calls leave the record as its one writer wrote it"
    );

    // Nor does one set it on a session that holds none.
    let mut bare = fresh_session();
    bare.set_metadata(key, stored.clone());
    assert!(!bare.backfill_metadata_if_absent(key, stored));
    assert!(!bare.metadata().contains_key(key));

    // The limit: a document authored outside this API that carries a
    // consistent member is answered. The binding is consistency, not
    // authorship.
    let authored = reread(&released_document(&live.session));
    assert_eq!(authored.no_action_record(), live.session.no_action_record());
}

/// The stated limit of the read. A run that started later and stored
/// nothing (it was stopped before its first save, as by a process death,
/// or it failed there) is not in the stored document: the document is the
/// one the declared run left, so its record is still answered, and it
/// names the declared run, not the later one. The live session of the
/// later run answers nothing. A caller that asks about a run compares the
/// record's run id.
#[tokio::test]
async fn a_later_run_that_stored_nothing_leaves_the_stored_record_naming_the_earlier_run() {
    let live = declared_run(vec![(
        "call-na",
        NO_ACTION_TOOL_NAME,
        r#"{"reason":"nothing_to_do"}"#,
    )])
    .await;
    let earlier = run_of(&live);

    let client = ScriptedClient::new(vec![Step::Hang]);
    let tools = RecordingTools::new(declaring_tools(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        live.session.clone(),
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        true,
        None,
    )
    .await;
    let stopped = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        agent.run("a later prompt".into()),
    )
    .await;
    assert!(
        stopped.is_err(),
        "the later run is stopped before its model answered"
    );
    assert!(
        checkpointer.commits().is_empty(),
        "the later run stored nothing"
    );
    assert_eq!(
        agent.session().no_action_record(),
        None,
        "the later run's live session answers nothing"
    );

    // The stored document is the one the declared run left.
    let stored = live
        .session
        .no_action_record()
        .expect("the stored document still holds the declared run's record");
    assert_eq!(
        stored.run_id, earlier,
        "the record names the run it is about, which is not the later run"
    );
    // A reader that holds another run's id is answered nothing for it; one
    // that holds the declared run's id is answered its record.
    assert_eq!(
        live.session
            .no_action_record_for_run(&meerkat_core::lifecycle::RunId::new()),
        None
    );
    assert_eq!(
        live.session.no_action_record_for_run(&earlier),
        Some(stored)
    );
}
