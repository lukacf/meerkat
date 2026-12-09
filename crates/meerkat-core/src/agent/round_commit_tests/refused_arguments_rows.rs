//! A tool call whose arguments use a key the JSON layer reserves for
//! itself, through the real agent loop: the call is answered with an
//! ordinary tool error that names the reserved namespace and is never
//! dispatched, its sibling runs, the turn goes on, and nothing of the
//! refused arguments is staged or stored.

use super::*;
use crate::agent::refusal_warning_capture::RefusalWarnings;

/// Arguments with a reserved key beside an ordinary one.
const RESERVED_ARGUMENTS: &str =
    r#"{"path":"private-notes.txt","$serde_json::private::RawValue":"{}"}"#;
/// The namespace the JSON layer reserves, as a refusal names it.
const RESERVED_NAMESPACE: &str = "`$serde_json::private::`";

fn refused_round() -> Vec<Step> {
    vec![
        Step::Tools(vec![
            ("call-1", "probe", RESERVED_ARGUMENTS),
            ("call-2", "probe2", "{}"),
        ]),
        Step::Answer("done"),
    ]
}

fn result_of<'a>(results: &'a [ToolResult], call_id: &str) -> &'a ToolResult {
    results
        .iter()
        .find(|result| result.tool_use_id == call_id)
        .unwrap_or_else(|| panic!("no result for {call_id}: {results:?}"))
}

/// The arguments the transcript keeps for the call `call_id`.
fn stored_arguments(session: &Session, call_id: &str) -> String {
    assistant_rows(session)
        .into_iter()
        .flat_map(|row| row.tool_calls())
        .find(|call| call.id == call_id)
        .unwrap_or_else(|| panic!("no stored call {call_id}"))
        .args
        .get()
        .to_string()
}

/// What a refusal's result says: the reserved namespace, and nothing of the
/// arguments that were refused.
fn assert_names_the_reserved_key_only(text: &str) {
    assert!(
        text.contains(RESERVED_NAMESPACE),
        "the result names the reserved key: {text}"
    );
    assert!(
        !text.contains("private-notes") && !text.contains("RawValue"),
        "the result holds nothing of the refused arguments: {text}"
    );
}

/// What the model sees of such a call: an error result for the call that
/// names the reserved key. The call is not dispatched, the other call of
/// the round runs, and the model is asked again with both results and
/// answers.
#[tokio::test]
async fn a_call_with_a_reserved_key_in_its_arguments_is_answered_by_a_tool_error_naming_the_reserved_key()
 {
    let client = ScriptedClient::new(refused_round());
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;

    let result = agent.run("start".into()).await.expect("the run completes");
    assert_eq!(result.text, "done");

    assert_eq!(
        tools
            .dispatched()
            .into_iter()
            .map(|(call_id, _)| call_id)
            .collect::<Vec<_>>(),
        vec!["call-2".to_string()],
        "the refused call is never dispatched, its sibling is"
    );

    let results = tool_results(agent.session());
    let refused = result_of(&results, "call-1");
    assert!(
        refused.is_error,
        "the refusal is an error result: {refused:?}"
    );
    assert_names_the_reserved_key_only(&refused.text_content());
    let sibling = result_of(&results, "call-2");
    assert!(!sibling.is_error);
    assert_eq!(sibling.text_content(), "probe2 ok");

    assert_eq!(
        client.calls(),
        2,
        "the model is asked again after the round"
    );
    let asked_again = client.requests().pop().expect("the second request");
    let seen: Vec<ToolResult> = asked_again
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    let seen_refusal = result_of(&seen, "call-1");
    assert!(
        seen_refusal.is_error,
        "the model sees the refusal as the call's result"
    );
    assert_names_the_reserved_key_only(&seen_refusal.text_content());

    assert_eq!(
        stored_arguments(agent.session(), "call-1"),
        "{}",
        "the transcript keeps an empty argument object for the refused call"
    );
}

/// A durable round with such a call commits: what it commits reads back,
/// keeps an empty argument object for the refused call and its error
/// result, and stages nothing a restart could dispatch.
#[tokio::test]
async fn a_durable_round_with_a_call_refused_for_a_reserved_key_commits_and_reads_back() {
    let client = ScriptedClient::new(refused_round());
    let tools = RecordingTools::new(RecordingTools::probes(), None);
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

    let result = agent.run("start".into()).await.expect("the run completes");
    assert_eq!(result.text, "done");

    let commits = checkpointer.commits();
    assert!(!commits.is_empty(), "the round's results are committed");
    for (index, (session, _)) in commits.iter().enumerate() {
        let written = serde_json::to_string(session).expect("the committed session serializes");
        assert!(
            !written.contains("private-notes"),
            "commit {index} holds nothing of the refused arguments"
        );
        let read_back: Session =
            serde_json::from_str(&written).expect("the committed session reads back");
        let cursor = read_back
            .try_run_cursor()
            .expect("the committed cursor decodes");
        assert!(
            !matches!(
                cursor.map(|cursor| cursor.resume_point),
                Some(RunResumePoint::ToolsPending { .. })
            ),
            "commit {index} stages no round: a refused call is never dispatched after a restart"
        );
        for row in assistant_rows(&read_back) {
            for call in row.tool_calls() {
                assert!(
                    !call.args.get().contains("$serde_json::private::"),
                    "commit {index} keeps no reserved key in the arguments of {}",
                    call.id
                );
            }
        }
    }

    let (second, _) = commits
        .iter()
        .find(|(session, _)| !tool_results(session).is_empty())
        .expect("a commit carries the round's results");
    assert_eq!(stored_arguments(second, "call-1"), "{}");
    assert!(result_of(&tool_results(second), "call-1").is_error);
    assert_eq!(
        tools
            .dispatched()
            .into_iter()
            .map(|(call_id, _)| call_id)
            .collect::<Vec<_>>(),
        vec!["call-2".to_string()]
    );
}

/// A call dispatched outside a round, as a host's own call or a live
/// session's is, enters through the same check: it is answered by a tool
/// error that names the reserved key, as an outcome and not as a failure of
/// the dispatch, and its tool does not run. That holds wherever the
/// reserved key stands among the keys of its object.
#[tokio::test]
async fn a_call_dispatched_outside_a_round_with_a_reserved_key_is_answered_by_a_tool_error_naming_the_reserved_key()
 {
    for (case, arguments) in [
        (
            "the reserved key is the first key of the written arguments",
            serde_json::json!({ "path": "private-notes.txt", "$serde_json::private::RawValue": "{}" }),
        ),
        (
            "a key that sorts before the reserved key is written first",
            serde_json::json!({ "!path": "private-notes.txt", "$serde_json::private::RawValue": "{}" }),
        ),
    ] {
        let client = ScriptedClient::new(vec![Step::Answer("done")]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
        let outcome = agent
            .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                "host-1".into(),
                "probe".into(),
                arguments,
            ))
            .await
            .unwrap_or_else(|error| panic!("{case}: the call is answered, not failed: {error}"));
        assert!(
            outcome.result.is_error,
            "{case}: the answer is an error result: {:?}",
            outcome.result
        );
        assert_names_the_reserved_key_only(&outcome.result.text_content());
        assert!(
            tools.dispatched().is_empty(),
            "{case}: the tool does not run: {:?}",
            tools.dispatched()
        );
    }
}

/// A run killed inside a round with such a call continues under the same
/// run id by asking the model again. The round takes no first commit, so
/// the run's latest checkpoint is the round before it; the model answers
/// the round anew, the refused call of that answer gets its tool error, and
/// no refused call is dispatched in either run. Every commit of both runs
/// reads back.
#[tokio::test]
async fn a_run_killed_inside_a_round_with_a_refused_call_continues_under_its_run_id_by_asking_the_model_again()
 {
    fn reads_back_without_a_reserved_key(commits: &[(Session, RunCheckpointReceipt)], run: &str) {
        for (index, (session, _)) in commits.iter().enumerate() {
            let written = serde_json::to_string(session).expect("the committed session serializes");
            let read_back: Session = serde_json::from_str(&written)
                .unwrap_or_else(|error| panic!("{run}: commit {index} reads back: {error}"));
            read_back
                .try_run_cursor()
                .unwrap_or_else(|error| panic!("{run}: the cursor of commit {index}: {error:?}"));
            for row in assistant_rows(&read_back) {
                for call in row.tool_calls() {
                    assert!(
                        !call.args.get().contains("$serde_json::private::"),
                        "{run}: commit {index} keeps no reserved key in the arguments of {}",
                        call.id
                    );
                }
            }
        }
    }
    fn dispatched_ids(tools: &RecordingTools) -> Vec<String> {
        tools
            .dispatched()
            .into_iter()
            .map(|(call_id, _)| call_id)
            .collect()
    }

    // Round 0 commits as any round. Round 1 holds the refused call beside a
    // call that never returns: the run is killed while that call runs.
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-0", "probe", "{}")]),
        Step::Tools(vec![
            ("call-1", "probe", RESERVED_ARGUMENTS),
            ("call-2", "probe2", "{}"),
        ]),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), Some("probe2"));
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
    run_until_stopped(agent.run("start".into()), &tools.entered).await;
    assert_eq!(
        dispatched_ids(&tools),
        vec!["call-0".to_string(), "call-2".to_string()],
        "the run was killed inside the round, while the call beside the refused one ran"
    );

    let (tail, receipt) = checkpointer.tail();
    let cursor = cursor_of(&tail).expect("the round before left the run's cursor");
    assert_eq!(cursor.round, 0);
    assert!(
        matches!(cursor.resume_point, RunResumePoint::AwaitingModel),
        "the round with the refused call staged nothing: {:?}",
        cursor.resume_point
    );
    reads_back_without_a_reserved_key(&checkpointer.commits(), "the killed run");

    let client = ScriptedClient::new(vec![
        Step::Tools(vec![
            ("call-1-again", "probe", RESERVED_ARGUMENTS),
            ("call-2-again", "probe2", "{}"),
        ]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let checkpointer = RecordingCheckpointer::new();
    let mut agent = build_agent(
        tail,
        &client,
        &tools,
        Some(Arc::clone(&checkpointer)),
        false,
        None,
    )
    .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let result = agent
        .resume_run(cursor.clone(), receipt, Some(tx), None, Vec::new())
        .await
        .expect("the run continues to its end");
    assert_eq!(result.text, "done");
    assert_eq!(
        client.calls(),
        2,
        "the model is asked again for the round, then once more after it"
    );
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
        "the run continues under its run id: {events:?}"
    );
    assert_eq!(
        dispatched_ids(&tools),
        vec!["call-2-again".to_string()],
        "the refused call of the round's new answer is not dispatched either"
    );
    let results = tool_results(agent.session());
    let refused = result_of(&results, "call-1-again");
    assert!(refused.is_error);
    assert_names_the_reserved_key_only(&refused.text_content());
    assert!(!result_of(&results, "call-2-again").is_error);
    reads_back_without_a_reserved_key(&checkpointer.commits(), "the continued run");
}

/// A call the response itself reports as refused, whose block holds `null`
/// in the place of the arguments, is settled like one the loop finds: an
/// empty argument object in its block and its refusal under its id. A call
/// that is carried keeps its arguments.
#[test]
fn a_call_reported_as_refused_with_the_response_is_settled_like_one_the_loop_finds() {
    let mut reported_block = tool_use("call-1", "probe", "{}");
    if let AssistantBlock::ToolUse { args, .. } = &mut reported_block {
        *args = Box::<RawValue>::default();
    }
    let mut response = LlmStreamResult::new(
        vec![
            reported_block,
            tool_use("call-2", "probe2", RESERVED_ARGUMENTS),
            tool_use("call-3", "probe", r#"{"path":"a.txt"}"#),
        ],
        StopReason::ToolUse,
        mock_usage(),
    )
    .with_refused_tool_arguments(vec![meerkat_core::RefusedToolArguments::new(
        "call-1",
        meerkat_core::ToolArgumentsRefusal::ReservedKey,
        57,
    )]);

    let refused = response
        .settle_refused_tool_arguments()
        .expect("the refused calls are settled");
    assert_eq!(
        refused.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["call-1", "call-2"],
        "the reported call and the one the loop finds are refused, the carried one is not"
    );
    assert!(
        response.refused_tool_arguments().is_empty(),
        "the report is taken with the settlement"
    );
    let stored: Vec<(&str, &str)> = response
        .blocks()
        .iter()
        .filter_map(|block| match block {
            AssistantBlock::ToolUse { id, args, .. } => Some((id.as_str(), args.get())),
            _ => None,
        })
        .collect();
    assert_eq!(
        stored,
        vec![
            ("call-1", "{}"),
            ("call-2", "{}"),
            ("call-3", r#"{"path":"a.txt"}"#),
        ]
    );
}

/// One warning is logged for a refused call: it carries the size of the
/// refused arguments and the fact, and nothing of the arguments. The call
/// that is carried logs none.
#[tokio::test]
async fn one_warning_is_logged_for_a_refused_call_with_the_size_of_its_arguments_and_nothing_of_them()
 {
    let (warnings, _installed) = RefusalWarnings::install();

    let client = ScriptedClient::new(refused_round());
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
    agent.run("start".into()).await.expect("the run completes");

    let logged = warnings.logged();
    let [warning] = logged.as_slice() else {
        panic!("one warning for the one refused call: {logged:?}");
    };
    assert_states_the_refusal_and_its_size_only(warning, RESERVED_ARGUMENTS.len());
}

/// What the one warning of a refusal holds: the size of the refused
/// arguments and the fact, and nothing of the arguments.
fn assert_states_the_refusal_and_its_size_only(warning: &str, arguments_bytes: usize) {
    assert!(
        warning.contains(&format!("arguments_bytes={arguments_bytes} ")),
        "the warning carries the size of the refused arguments: {warning}"
    );
    assert!(
        warning.contains("reserved"),
        "the warning states the fact: {warning}"
    );
    assert!(
        !warning.contains("private-notes") && !warning.contains("RawValue"),
        "the warning holds nothing of the refused arguments: {warning}"
    );
}

/// A call the response reports as refused logs its one warning when the
/// response is settled, with the size the report states. The call that is
/// carried beside it logs none.
#[test]
fn one_warning_is_logged_for_a_call_the_response_reports_as_refused() {
    let (warnings, _installed) = RefusalWarnings::install();

    let mut reported_block = tool_use("call-1", "probe", "{}");
    if let AssistantBlock::ToolUse { args, .. } = &mut reported_block {
        *args = Box::<RawValue>::default();
    }
    let mut response = LlmStreamResult::new(
        vec![
            reported_block,
            tool_use("call-2", "probe", r#"{"path":"a.txt"}"#),
        ],
        StopReason::ToolUse,
        mock_usage(),
    )
    .with_refused_tool_arguments(vec![meerkat_core::RefusedToolArguments::new(
        "call-1",
        meerkat_core::ToolArgumentsRefusal::ReservedKey,
        57,
    )]);
    let refused = response
        .settle_refused_tool_arguments()
        .expect("the reported call is settled");
    assert_eq!(
        refused.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["call-1"]
    );

    let logged = warnings.logged();
    let [warning] = logged.as_slice() else {
        panic!("one warning for the one reported call: {logged:?}");
    };
    assert_states_the_refusal_and_its_size_only(warning, 57);
}

/// A call dispatched outside a round, as a host's own call or a live
/// session's is, logs the one warning of its refusal.
#[tokio::test]
async fn one_warning_is_logged_for_a_refused_call_dispatched_outside_a_round() {
    let (warnings, _installed) = RefusalWarnings::install();

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "host-1".into(),
            "probe".into(),
            serde_json::json!({ "path": "private-notes.txt", "$serde_json::private::RawValue": "{}" }),
        ))
        .await
        .expect("the call is answered, not failed");
    assert!(outcome.result.is_error);

    let logged = warnings.logged();
    let [warning] = logged.as_slice() else {
        panic!("one warning for the one refused call: {logged:?}");
    };
    assert_states_the_refusal_and_its_size_only(warning, RESERVED_ARGUMENTS.len());
}

/// A call staged by a round's first commit is checked again when its run is
/// resumed. A staged call whose arguments hold a reserved key, in each form
/// a cursor can hold, is answered with the tool error and is not dispatched;
/// the call staged beside it is dispatched again under its call id; the
/// transcript keeps an empty argument object for the refused call; one
/// warning is logged for it; and every commit of the resumed run reads back
/// without a reserved key.
#[tokio::test]
async fn a_staged_call_with_a_reserved_key_is_refused_when_its_run_is_resumed() {
    for (case, staged) in [
        (
            "the reserved key behind a key that sorts before it",
            r#"{"!path":"private-notes.txt","$serde_json::private::RawValue":"{}"}"#,
        ),
        (
            "another key of the reserved namespace as the first key",
            r#"{"$serde_json::private::Other":"private-notes.txt","q":1}"#,
        ),
        (
            "the reserved key deep in an array",
            r#"{"q":[1,{"!path":"private-notes.txt","$serde_json::private::RawValue":"x"}]}"#,
        ),
    ] {
        let mut stopped = stop_inside_first_round(
            vec![
                ("call-1", "probe", r#"{"q":1}"#),
                ("call-2", "probe2", r#"{"r":2}"#),
            ],
            RecordingTools::probes(),
            "probe2",
        )
        .await;
        let RunResumePoint::ToolsPending { assistant_message } = &mut stopped.cursor.resume_point
        else {
            panic!("{case}: the first commit staged the round");
        };
        for block in &mut assistant_message.blocks {
            if let AssistantBlock::ToolUse { id, args, .. } = block
                && id == "call-1"
            {
                *args = RawValue::from_string(staged.to_string())
                    .expect("the staged arguments are JSON text");
            }
        }
        let mut tail = stopped.tail.clone();
        tail.set_run_cursor(&stopped.cursor)
            .unwrap_or_else(|error| panic!("{case}: the cursor is recorded: {error:?}"));
        let written = serde_json::to_string(&tail).expect("the tail serializes");
        let tail: Session = serde_json::from_str(&written)
            .unwrap_or_else(|error| panic!("{case}: the tail reads back: {error}"));
        let cursor = cursor_of(&tail).expect("the cursor reads back");

        let (warnings, _installed) = RefusalWarnings::install();
        let client = ScriptedClient::new(vec![Step::Answer("done")]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = build_agent(
            tail,
            &client,
            &tools,
            Some(Arc::clone(&checkpointer)),
            false,
            None,
        )
        .await;
        let result = agent
            .resume_run(cursor, stopped.receipt.clone(), None, None, Vec::new())
            .await
            .unwrap_or_else(|error| panic!("{case}: the run continues to its end: {error}"));
        assert_eq!(result.text, "done", "{case}");

        assert_eq!(
            tools
                .dispatched()
                .into_iter()
                .map(|(call_id, _)| call_id)
                .collect::<Vec<_>>(),
            vec!["call-2".to_string()],
            "{case}: the refused staged call is not dispatched, the call beside it is"
        );
        assert_eq!(
            client.calls(),
            1,
            "{case}: the model is asked after the round only"
        );
        let results = tool_results(agent.session());
        let refused = result_of(&results, "call-1");
        assert!(
            refused.is_error,
            "{case}: the refusal is an error result: {refused:?}"
        );
        assert_names_the_reserved_key_only(&refused.text_content());
        assert!(!result_of(&results, "call-2").is_error, "{case}");
        assert_eq!(
            stored_arguments(agent.session(), "call-1"),
            "{}",
            "{case}: the transcript keeps an empty argument object for the refused call"
        );
        assert_eq!(
            stored_arguments(agent.session(), "call-2"),
            r#"{"r":2}"#,
            "{case}: the call beside it keeps its arguments"
        );

        let commits = checkpointer.commits();
        assert!(!commits.is_empty(), "{case}: the resumed run commits");
        for (index, (session, _)) in commits.iter().enumerate() {
            let written = serde_json::to_string(session).expect("the committed session serializes");
            // The refusal's own result names the reserved namespace; the
            // refused arguments' keys and values are what must be absent.
            assert!(
                !written.contains("private-notes")
                    && !written.contains("private::RawValue")
                    && !written.contains("private::Other"),
                "{case}: commit {index} of the resumed run holds nothing of the refused arguments"
            );
            let read_back: Session = serde_json::from_str(&written)
                .unwrap_or_else(|error| panic!("{case}: commit {index} reads back: {error}"));
            read_back
                .try_run_cursor()
                .unwrap_or_else(|error| panic!("{case}: the cursor of commit {index}: {error:?}"));
            for row in assistant_rows(&read_back) {
                for call in row.tool_calls() {
                    assert!(
                        !call.args.get().contains("$serde_json::private::"),
                        "{case}: commit {index} keeps no reserved key in the arguments of {}",
                        call.id
                    );
                }
            }
        }

        let logged = warnings.logged();
        let [warning] = logged.as_slice() else {
            panic!("{case}: one warning for the one refused staged call: {logged:?}");
        };
        assert!(
            warning.contains(&format!("arguments_bytes={} ", staged.len())),
            "{case}: the warning carries the size of the refused arguments: {warning}"
        );
        assert!(
            !warning.contains("private-notes"),
            "{case}: the warning holds nothing of the refused arguments: {warning}"
        );
    }
}

/// A staged call of a kind a resume does not dispatch again keeps its answer
/// when its staged arguments hold a reserved key. A call to one of Core's
/// comms tools that sends to another agent is answered as a call whose
/// outcome is unknown, since the run that staged it may have sent it, and
/// not with the refusal of its arguments. It is not sent again, and the
/// transcript keeps an empty argument object for it.
#[tokio::test]
async fn a_staged_send_with_a_reserved_key_keeps_its_uncertain_outcome_when_its_run_is_resumed() {
    let comms = ToolDef::new(
        "send",
        "sends to a peer",
        serde_json::json!({ "type": "object" }),
    )
    .with_provenance(crate::ToolProvenance::new(
        crate::ToolSourceKind::Comms,
        "comms",
    ));
    let mut tool_defs = RecordingTools::probes();
    tool_defs.push(comms);
    let mut stopped = stop_inside_first_round(
        vec![("call-1", "send", r#"{"to":"peer"}"#)],
        tool_defs.clone(),
        "send",
    )
    .await;
    let RunResumePoint::ToolsPending { assistant_message } = &mut stopped.cursor.resume_point
    else {
        panic!("the first commit staged the round");
    };
    for block in &mut assistant_message.blocks {
        if let AssistantBlock::ToolUse { id, args, .. } = block
            && id == "call-1"
        {
            *args = RawValue::from_string(
                r#"{"!to":"private-notes.txt","$serde_json::private::RawValue":"{}"}"#.to_string(),
            )
            .expect("the staged arguments are JSON text");
        }
    }
    let mut tail = stopped.tail.clone();
    tail.set_run_cursor(&stopped.cursor)
        .unwrap_or_else(|error| panic!("the cursor is recorded: {error:?}"));
    let written = serde_json::to_string(&tail).expect("the tail serializes");
    let tail: Session = serde_json::from_str(&written).expect("the tail reads back");
    let cursor = cursor_of(&tail).expect("the cursor reads back");

    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let tools = RecordingTools::new(tool_defs, None);
    let mut agent = build_agent(
        tail,
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        false,
        None,
    )
    .await;
    agent
        .resume_run(cursor, stopped.receipt.clone(), None, None, Vec::new())
        .await
        .expect("the resumed run completes");

    assert!(
        tools.dispatched().is_empty(),
        "the message is not sent again: {:?}",
        tools.dispatched()
    );
    let results = tool_results(agent.session());
    let answer = result_of(&results, "call-1");
    assert!(answer.is_error, "the answer is an error result: {answer:?}");
    let text = answer.text_content();
    assert!(
        text.contains("outcome_uncertain"),
        "the model is still told that the call may have been delivered: {text}"
    );
    assert!(
        !text.contains("`$serde_json::private::`"),
        "the answer is not the refusal of the arguments: {text}"
    );
    assert_eq!(
        stored_arguments(agent.session(), "call-1"),
        "{}",
        "the transcript keeps an empty argument object for the call"
    );
}
