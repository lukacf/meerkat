//! A tool call whose arguments use a key the JSON layer reserves for
//! itself, through the real agent loop: the call is answered with an
//! ordinary tool error that names the reserved namespace and is never
//! dispatched, its sibling runs, the turn goes on, and nothing of the
//! refused arguments is staged or stored. A call staged before a restart is
//! checked again when its run is resumed: with such a key it is answered as
//! a call whose outcome is unknown, whatever its class, and is not
//! dispatched again.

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

/// Stop inside a comms send, after the dispatcher recorded it. Even if a
/// sibling's arguments were refused, the durable tail must remember the send.
/// A restart answers both calls without asking the model to regenerate them.
#[tokio::test]
async fn a_refused_sibling_preserves_the_interrupted_send_across_restart() {
    let send = ToolDef::new(
        "send_message",
        "sends to a peer",
        serde_json::json!({ "type": "object" }),
    )
    .with_provenance(crate::ToolProvenance::new(
        crate::ToolSourceKind::Comms,
        "comms",
    ));
    let mut defs = RecordingTools::probes();
    defs.push(send);
    let mut stopped = stop_inside_first_round(
        vec![
            ("bad", "probe", RESERVED_ARGUMENTS),
            (
                "sent",
                "send_message",
                r#"{"peer_id":"peer","body":"start","handling_mode":"queue"}"#,
            ),
        ],
        defs.clone(),
        "send_message",
    )
    .await;
    assert_eq!(stopped.first_keys.len(), 1);
    assert_eq!(stopped.first_keys[0].0, "sent");
    let bytes = serde_json::to_string(&stopped.tail).unwrap();
    assert!(!bytes.contains("private-notes"));
    assert!(!bytes.contains("private::RawValue"));
    stopped.tail = serde_json::from_str(&bytes).unwrap();
    stopped.cursor = cursor_of(&stopped.tail).expect("the checkpoint survives a store round trip");

    let tools = RecordingTools::new(defs, None);
    let agent = resume_to_its_end(&stopped, &tools, RecordingCheckpointer::new(), Vec::new()).await;
    assert!(tools.dispatched().is_empty());
    assert!(tools.plans_resolved().is_empty());
    let results = tool_results(agent.session());
    assert_eq!(results.len(), 2);
    for (result, id, code) in [
        (&results[0], "bad", "invalid_arguments"),
        (&results[1], "sent", "outcome_uncertain"),
    ] {
        assert_eq!(result.tool_use_id, id);
        assert!(result.is_error);
        let payload: serde_json::Value = serde_json::from_str(&result.text_content()).unwrap();
        assert_eq!(payload["error"], code);
    }
    assert_names_the_reserved_key_only(&results[0].text_content());
    assert_eq!(stored_arguments(agent.session(), "bad"), "{}");
}

#[tokio::test]
async fn a_refused_sibling_cannot_bypass_a_missing_checkpoint_receipt() {
    let client = ScriptedClient::new(refused_round());
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(RecordingCheckpointer::without_receipts()),
        true,
        None,
    )
    .await;
    assert!(agent.run("start".into()).await.is_err());
    assert!(tools.dispatched().is_empty());
}

/// A durable round with such a call commits: what it commits reads back,
/// keeps an empty argument object for the refused call and its error
/// result, and stages the refusal before the sibling runs.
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
        if index == 0 {
            let point = cursor.expect("a first commit").resume_point;
            let round = point.into_staged_round().expect("the round was staged");
            assert_eq!(
                round.refused_arguments,
                std::collections::BTreeMap::from([(
                    "call-1".to_owned(),
                    crate::ToolArgumentsRefusal::ReservedKey
                )]),
            );
        }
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

/// A legitimate empty object beside a refused call still dispatches on
/// restart, under exactly the same call identity and dedupe key.
#[tokio::test]
async fn a_refused_sibling_preserves_the_original_dedupe_key_after_restart() {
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

    // The provider reuses call-2 in round 1 beside a refused call. The run
    // is killed while the accepted sibling runs, before its process starts.
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-2", "probe", "{}")]),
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
        vec!["call-2".to_string(), "call-2".to_string()],
        "the run was killed inside the round, while the call beside the refused one ran"
    );

    let (tail, receipt) = checkpointer.tail();
    let cursor = cursor_of(&tail).expect("the mixed round wrote its cursor");
    assert_eq!(cursor.round, 1);
    // Round 0 left a custody entry. It cannot answer the sibling in round 1.
    let prior = tools.dispatched()[0].1.clone().unwrap();
    let interrupted = serde_json::from_value(serde_json::json!({
        "entry_id": uuid::Uuid::new_v4(),
        "run_id": prior.run_id,
        "tool_call_id": prior.call_id,
        "tool_round": { "round": prior.round, "call_digest": prior.call_digest },
        "spawner": { "kind": "shell_call" },
        "cessation": { "kind": "already_exited" },
        "settlement": { "settlement": "pending" }
    }))
    .unwrap();
    let original = tools.dispatched().pop().unwrap();
    assert!(original.1.is_some());
    reads_back_without_a_reserved_key(&checkpointer.commits(), "the killed run");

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
    let (tx, mut rx) = mpsc::channel(1024);
    let result = agent
        .resume_run(cursor.clone(), receipt, Some(tx), None, vec![interrupted])
        .await
        .expect("the run continues to its end");
    assert_eq!(result.text, "done");
    assert_eq!(
        client.calls(),
        1,
        "the model is asked only after the staged round"
    );
    let events = drain(&mut rx);
    assert!(
        matches!(
            events.first(),
            Some(AgentEvent::RunResumed {
                run_id,
                resume_point: meerkat_core::RunResumePointKind::ToolsPending,
                ..
            }) if *run_id == cursor.run_id
        ),
        "the run continues under its run id: {events:?}"
    );
    assert_eq!(tools.dispatched(), vec![original]);
    let results = tool_results(agent.session());
    let refused = result_of(&results, "call-1");
    assert!(refused.is_error);
    assert_names_the_reserved_key_only(&refused.text_content());
    let siblings: Vec<_> = results
        .iter()
        .filter(|r| r.tool_use_id == "call-2")
        .collect();
    assert_eq!(siblings.len(), 2);
    assert!(siblings.iter().all(|r| !r.is_error));
    reads_back_without_a_reserved_key(&checkpointer.commits(), "the continued run");
}

#[test]
fn staged_refusal_requires_a_complete_ordered_record_and_distinct_wire_tag() {
    let message = BlockAssistantMessage::new(
        vec![tool_use("a", "probe", "{}"), tool_use("b", "probe2", "{}")],
        StopReason::ToolUse,
    );
    let point = RunResumePoint::stage_tools(
        message.clone(),
        std::collections::BTreeMap::from([(
            "a".to_owned(),
            crate::ToolArgumentsRefusal::NestedTooDeep,
        )]),
    )
    .unwrap();
    let written = serde_json::to_value(&point).unwrap();
    assert_eq!(written["kind"], "tools_pending_with_refusals");
    assert_eq!(
        serde_json::from_value::<RunResumePoint>(written.clone()).unwrap(),
        point
    );
    let mut missing = written.clone();
    missing["calls"].as_array_mut().unwrap().remove(0);
    let mut swapped = written.clone();
    swapped["calls"].as_array_mut().unwrap().swap(0, 1);
    let mut unproven = written.clone();
    unproven["calls"][0][1] = serde_json::json!("accepted");
    let mut unsanitized = written;
    unsanitized["assistant_message"]["blocks"][0]["data"]["args"] = serde_json::json!({"x": 1});
    for invalid in [missing, swapped, unproven, unsanitized] {
        assert!(serde_json::from_value::<RunResumePoint>(invalid).is_err());
    }

    let legacy = serde_json::json!({"kind": "tools_pending", "assistant_message": message});
    let restored: RunResumePoint = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(&restored).unwrap(), legacy);
    assert!(
        restored
            .into_staged_round()
            .unwrap()
            .refused_arguments
            .is_empty()
    );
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

/// A run stopped inside the first round of `calls`, with the staged
/// arguments of `call-1` replaced by `staged` and its tail written and read
/// back, as a restart finds it in a store.
async fn stopped_with_staged_arguments(
    calls: Vec<(&'static str, &'static str, &'static str)>,
    tool_defs: Vec<ToolDef>,
    hang_on: &'static str,
    staged: &str,
) -> StoppedRun {
    let mut stopped = stop_inside_first_round(calls, tool_defs, hang_on).await;
    let RunResumePoint::ToolsPending { assistant_message } = &mut stopped.cursor.resume_point
    else {
        panic!("the first commit staged the round");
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
        .unwrap_or_else(|error| panic!("the cursor is recorded: {error:?}"));
    let written = serde_json::to_string(&tail).expect("the tail serializes");
    stopped.tail = serde_json::from_str(&written)
        .unwrap_or_else(|error| panic!("the tail reads back: {error}"));
    stopped.cursor = cursor_of(&stopped.tail).expect("the cursor reads back");
    stopped
}

/// Resume `stopped` over `tools`, with the process custody evidence
/// `interrupted`, to the run's end. The model is asked once, after the
/// round.
async fn resume_to_its_end(
    stopped: &StoppedRun,
    tools: &Arc<RecordingTools>,
    checkpointer: Arc<RecordingCheckpointer>,
    interrupted: Vec<crate::tool_process::InterruptedToolCall>,
) -> TestAgent {
    let client = ScriptedClient::new(vec![Step::Answer("done")]);
    let mut agent = build_agent(
        stopped.tail.clone(),
        &client,
        tools,
        Some(checkpointer),
        false,
        None,
    )
    .await;
    let result = agent
        .resume_run(
            stopped.cursor.clone(),
            stopped.receipt.clone(),
            None,
            None,
            interrupted,
        )
        .await
        .unwrap_or_else(|error| panic!("the resumed run goes on to its end: {error}"));
    assert_eq!(result.text, "done");
    assert_eq!(client.calls(), 1, "the model is asked after the round only");
    agent
}

/// What a resumed run answers for the staged call `call-1` whose staged
/// arguments hold a reserved key, whatever the call's class: an uncertain
/// outcome that names the reserved namespace and holds nothing of the
/// arguments. The run that staged the call may have dispatched it, so the
/// answer does not say that the call was not run. The call is not dispatched
/// again, no execution plan is resolved from its arguments, and the
/// transcript keeps an empty argument object for it.
fn assert_call_1_is_answered_as_uncertain(case: &str, agent: &TestAgent, tools: &RecordingTools) {
    assert!(
        !tools
            .dispatched()
            .iter()
            .any(|(call_id, _)| call_id == "call-1"),
        "{case}: the staged call is not dispatched again: {:?}",
        tools.dispatched()
    );
    let results = tool_results(agent.session());
    let answer = result_of(&results, "call-1");
    assert!(
        answer.is_error,
        "{case}: the answer is an error result: {answer:?}"
    );
    let text = answer.text_content();
    assert!(
        text.contains("outcome_uncertain"),
        "{case}: the model is told that the call may have taken effect before the restart: {text}"
    );
    assert!(
        !text.contains("the call was not run"),
        "{case}: the answer does not say that the call never ran: {text}"
    );
    assert_names_the_reserved_key_only(&text);
    assert!(
        !tools
            .plans_resolved()
            .iter()
            .any(|call_id| call_id == "call-1"),
        "{case}: no execution plan is resolved from the refused arguments: {:?}",
        tools.plans_resolved()
    );
    assert_eq!(
        stored_arguments(agent.session(), "call-1"),
        "{}",
        "{case}: the transcript keeps an empty argument object for the call"
    );
}

/// A call staged by a round's first commit is checked again when its run is
/// resumed. A staged call whose arguments hold a reserved key, in each form
/// a cursor can hold, is not dispatched again, although a resume would run
/// this call again without the key: it is answered as a call whose outcome
/// is unknown, with the reserved namespace named. The call staged beside it
/// is dispatched again under its call id; the transcript keeps an empty
/// argument object for the refused call; one warning is logged for it; and
/// every commit of the resumed run reads back without a reserved key.
#[tokio::test]
async fn a_staged_call_with_a_reserved_key_is_answered_as_uncertain_when_its_run_is_resumed() {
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
        let stopped = stopped_with_staged_arguments(
            vec![
                ("call-1", "probe", r#"{"q":1}"#),
                ("call-2", "probe2", r#"{"r":2}"#),
            ],
            RecordingTools::probes(),
            "probe2",
            staged,
        )
        .await;

        let (warnings, _installed) = RefusalWarnings::install();
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let checkpointer = RecordingCheckpointer::new();
        let agent =
            resume_to_its_end(&stopped, &tools, Arc::clone(&checkpointer), Vec::new()).await;

        assert_call_1_is_answered_as_uncertain(case, &agent, &tools);
        assert_eq!(
            tools
                .dispatched()
                .into_iter()
                .map(|(call_id, _)| call_id)
                .collect::<Vec<_>>(),
            vec!["call-2".to_string()],
            "{case}: the call staged beside it is dispatched again"
        );
        let results = tool_results(agent.session());
        assert!(!result_of(&results, "call-2").is_error, "{case}");
        assert_eq!(
            stored_arguments(agent.session(), "call-2"),
            r#"{"r":2}"#,
            "{case}: the call beside it keeps its arguments"
        );

        let commits = checkpointer.commits();
        assert!(!commits.is_empty(), "{case}: the resumed run commits");
        for (index, (session, _)) in commits.iter().enumerate() {
            let written = serde_json::to_string(session).expect("the committed session serializes");
            // The answer names the reserved namespace; the refused
            // arguments' keys and values are what must be absent.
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

/// A staged call to one of Core's comms tools that sends to another agent,
/// with a reserved key in its staged arguments: it is not sent again, and it
/// is answered as a call whose outcome is unknown, with the reserved
/// namespace named.
#[tokio::test]
async fn a_staged_send_with_a_reserved_key_is_answered_as_uncertain_with_the_reserved_key_named() {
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
    let stopped = stopped_with_staged_arguments(
        vec![("call-1", "send", r#"{"to":"peer"}"#)],
        tool_defs.clone(),
        "send",
        r#"{"!to":"private-notes.txt","$serde_json::private::RawValue":"{}"}"#,
    )
    .await;

    let tools = RecordingTools::new(tool_defs, None);
    let agent = resume_to_its_end(&stopped, &tools, RecordingCheckpointer::new(), Vec::new()).await;

    assert_call_1_is_answered_as_uncertain("a comms send", &agent, &tools);
    assert!(
        tools.dispatched().is_empty(),
        "the message is not sent again: {:?}",
        tools.dispatched()
    );
}

/// A staged call with process custody evidence and a reserved key in its
/// staged arguments is answered as a call whose outcome is unknown, with the
/// reserved namespace named, whatever the evidence says of its process: also
/// a call whose process never started, which a resume would run again
/// without the key.
#[tokio::test]
async fn a_staged_call_with_process_custody_and_a_reserved_key_is_answered_as_uncertain() {
    for (case, cessation) in [
        (
            "a process that may have run",
            crate::tool_process::ToolProcessCessation::KilledByRecovery { members: 1 },
        ),
        (
            "a process that never started",
            crate::tool_process::ToolProcessCessation::NeverStarted,
        ),
    ] {
        let stopped = stopped_with_staged_arguments(
            vec![("call-1", "probe", r#"{"q":1}"#)],
            RecordingTools::probes(),
            "probe",
            r#"{"!path":"private-notes.txt","$serde_json::private::RawValue":"{}"}"#,
        )
        .await;
        let interrupted = vec![crate::tool_process::InterruptedToolCall {
            entry_id: uuid::Uuid::new_v4(),
            run_id: stopped.cursor.run_id.clone(),
            tool_call_id: Some("call-1".to_string()),
            tool_round: None,
            spawner: crate::tool_process::ToolProcessSpawner::ShellCall,
            cessation,
            settlement: crate::tool_process::InterruptedToolSettlement::Pending,
        }];

        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let agent =
            resume_to_its_end(&stopped, &tools, RecordingCheckpointer::new(), interrupted).await;

        assert_call_1_is_answered_as_uncertain(case, &agent, &tools);
        assert!(
            tools.dispatched().is_empty(),
            "{case}: nothing is dispatched: {:?}",
            tools.dispatched()
        );
    }
}

/// A staged call whose class is told from its arguments: a call that runs
/// Detached under a runner that cannot resume when its arguments say so.
/// With a reserved key in its staged arguments it is answered as a call
/// whose outcome is unknown, with the reserved namespace named, and no
/// execution plan is resolved from its arguments. Without the key, the same
/// staged call is answered with its runner's own uncertain outcome.
#[tokio::test]
async fn a_staged_detached_call_with_a_reserved_key_is_answered_as_uncertain_without_a_plan() {
    let mut tool_defs = RecordingTools::probes();
    tool_defs.push(ToolDef::new(
        "job",
        "runs a command",
        serde_json::json!({ "type": "object" }),
    ));

    // The control: the staged arguments tell the class.
    let stopped = stopped_with_staged_arguments(
        vec![("call-1", "job", "{}")],
        tool_defs.clone(),
        "job",
        r#"{"background":true}"#,
    )
    .await;
    let tools = RecordingTools::with_background_tool(tool_defs.clone(), "job");
    let agent = resume_to_its_end(&stopped, &tools, RecordingCheckpointer::new(), Vec::new()).await;
    assert!(tools.dispatched().is_empty(), "{:?}", tools.dispatched());
    let results = tool_results(agent.session());
    let text = result_of(&results, "call-1").text_content();
    assert!(
        text.contains("outcome_uncertain") && text.contains(BACKGROUND_RUNNER),
        "without a reserved key, the call is answered as one its runner cannot resume: {text}"
    );

    for (case, staged) in [
        (
            "another key of the reserved namespace before the argument that tells the class",
            r#"{"$serde_json::private::Other":"private-notes.txt","background":true}"#,
        ),
        (
            "the reserved key deeper than the argument that tells the class",
            r#"{"background":true,"notes":[{"!path":"private-notes.txt","$serde_json::private::RawValue":"{}"}]}"#,
        ),
    ] {
        let stopped = stopped_with_staged_arguments(
            vec![("call-1", "job", "{}")],
            tool_defs.clone(),
            "job",
            staged,
        )
        .await;
        let tools = RecordingTools::with_background_tool(tool_defs.clone(), "job");
        let agent =
            resume_to_its_end(&stopped, &tools, RecordingCheckpointer::new(), Vec::new()).await;

        assert_call_1_is_answered_as_uncertain(case, &agent, &tools);
        assert!(
            tools.dispatched().is_empty(),
            "{case}: nothing is dispatched: {:?}",
            tools.dispatched()
        );
    }
}

/// The deepest nesting of arrays and objects that is taken.
const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

/// Arguments whose arrays and objects nest `depth` deep: an object that
/// holds arrays.
fn arguments_nested(depth: usize) -> String {
    format!(
        "{{\"rows\":{}1{}}}",
        "[".repeat(depth - 1),
        "]".repeat(depth - 1)
    )
}

/// One round whose first call has `arguments` and whose second is an
/// ordinary one, run durably. The run's outcome is handed back with the
/// agent, the tools and the checkpointer.
async fn run_round_with_arguments(
    arguments: &str,
) -> (
    Result<String, AgentError>,
    TestAgent,
    Arc<RecordingTools>,
    Arc<RecordingCheckpointer>,
) {
    let client = ScriptedClient::new(vec![
        Step::Response(
            vec![
                tool_use("call-1", "probe", arguments),
                tool_use("call-2", "probe2", "{}"),
            ],
            StopReason::ToolUse,
        ),
        Step::Answer("done"),
    ]);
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
    let outcome = agent.run("start".into()).await.map(|result| result.text);
    (outcome, agent, tools, checkpointer)
}

/// Every commit of `checkpointer`, written as a store writes it and read
/// back.
fn every_commit_read_back(case: &str, checkpointer: &RecordingCheckpointer) -> Vec<Session> {
    let commits = checkpointer.commits();
    assert!(!commits.is_empty(), "{case}: the round commits");
    commits
        .iter()
        .enumerate()
        .map(|(index, (session, _))| {
            let written = serde_json::to_string(session)
                .unwrap_or_else(|error| panic!("{case}: commit {index} is written: {error}"));
            serde_json::from_str::<Session>(&written)
                .unwrap_or_else(|error| panic!("{case}: commit {index} reads back: {error}"))
        })
        .collect()
}

fn dispatched_call_ids(tools: &RecordingTools) -> Vec<String> {
    tools
        .dispatched()
        .into_iter()
        .map(|(call_id, _)| call_id)
        .collect()
}

/// Arguments whose arrays and objects nest to the bound are taken: the call
/// is dispatched, the transcript keeps its arguments, and every commit of
/// the round is written and read back.
#[tokio::test]
async fn a_call_whose_arguments_nest_to_the_bound_is_dispatched_and_every_commit_reads_back() {
    let arguments = arguments_nested(NESTING_BOUND);
    let (outcome, agent, tools, checkpointer) = run_round_with_arguments(&arguments).await;
    assert_eq!(outcome.expect("the run completes"), "done");
    assert_eq!(
        dispatched_call_ids(&tools),
        vec!["call-1".to_string(), "call-2".to_string()],
        "both calls are dispatched"
    );
    assert_eq!(stored_arguments(agent.session(), "call-1"), arguments);

    let read_back = every_commit_read_back("nested to the bound", &checkpointer);
    let with_results = read_back
        .iter()
        .find(|session| !tool_results(session).is_empty())
        .expect("a commit carries the round's results");
    assert_eq!(stored_arguments(with_results, "call-1"), arguments);
    assert!(!result_of(&tool_results(with_results), "call-1").is_error);
}

/// Arguments whose arrays and objects nest deeper than the bound are
/// refused where they enter, one level past it and far past it: the call is
/// answered with a tool error that names the bound and is never dispatched,
/// its sibling runs, the turn goes on to its end, the transcript keeps an
/// empty argument object for the call, and every commit of the round is
/// written and read back. The depths are one past the bound, the three
/// around what the JSON layer reads, and one far beyond it.
#[tokio::test]
async fn a_call_whose_arguments_nest_past_the_bound_is_refused_and_every_commit_reads_back() {
    for depth in [NESTING_BOUND + 1, 126, 127, 128, 400] {
        let case = format!("arguments nested {depth} deep");
        let (outcome, agent, tools, checkpointer) =
            run_round_with_arguments(&arguments_nested(depth)).await;
        match outcome {
            Ok(text) => assert_eq!(text, "done", "{case}"),
            Err(error) => panic!("{case}: the turn goes on to its end: {error}"),
        }
        assert_eq!(
            dispatched_call_ids(&tools),
            vec!["call-2".to_string()],
            "{case}: the refused call is never dispatched, its sibling is"
        );

        let results = tool_results(agent.session());
        let refused = result_of(&results, "call-1");
        assert!(
            refused.is_error,
            "{case}: the refusal is an error result: {refused:?}"
        );
        let said = refused.text_content();
        assert!(
            said.contains(&format!(
                "nest arrays and objects more than {NESTING_BOUND} deep"
            )),
            "{case}: the result names the bound: {said}"
        );
        assert!(
            !said.contains("[["),
            "{case}: the result holds nothing of the refused arguments: {said}"
        );
        assert!(!result_of(&results, "call-2").is_error, "{case}");
        assert_eq!(
            stored_arguments(agent.session(), "call-1"),
            "{}",
            "{case}: the transcript keeps an empty argument object for the refused call"
        );

        for session in every_commit_read_back(&case, &checkpointer) {
            for row in assistant_rows(&session) {
                for call in row.tool_calls() {
                    assert!(
                        !call.args.get().contains("[["),
                        "{case}: a commit keeps nothing of the refused arguments"
                    );
                }
            }
        }
    }
}

/// A call dispatched outside a round enters through the same check:
/// arguments nested to the bound reach the tool, and arguments nested one
/// level deeper are answered with a tool error that names the bound, as an
/// outcome and not as a failure of the dispatch, and the tool does not run.
#[tokio::test]
async fn a_call_dispatched_outside_a_round_is_held_to_the_bound_of_nesting() {
    for (depth, taken) in [(NESTING_BOUND, true), (NESTING_BOUND + 1, false)] {
        let case = format!("arguments nested {depth} deep");
        let arguments: serde_json::Value =
            serde_json::from_str(&arguments_nested(depth)).expect("the arguments parse");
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
        if taken {
            assert!(!outcome.result.is_error, "{case}: {:?}", outcome.result);
            assert_eq!(dispatched_call_ids(&tools), vec!["host-1".to_string()]);
        } else {
            assert!(
                outcome.result.is_error,
                "{case}: the answer is an error result: {:?}",
                outcome.result
            );
            let said = outcome.result.text_content();
            assert!(
                said.contains(&format!(
                    "nest arrays and objects more than {NESTING_BOUND} deep"
                )),
                "{case}: {said}"
            );
            assert!(
                tools.dispatched().is_empty(),
                "{case}: the tool does not run: {:?}",
                tools.dispatched()
            );
        }
    }
}

/// A call staged by a round's first commit is checked again when its run is
/// resumed, for the nesting of its arguments as for a reserved key. A staged
/// call whose arguments nest deeper than the bound, which only a release
/// without this check stages, is not dispatched again: it is answered as a
/// call whose outcome is unknown, with the bound named and nothing of the
/// arguments, and no execution plan is resolved from them. The call staged
/// beside it is dispatched again, the transcript keeps an empty argument
/// object for the refused call, and every commit of the resumed run reads
/// back.
#[tokio::test]
async fn a_staged_call_nested_past_the_bound_is_answered_as_uncertain_when_its_run_is_resumed() {
    for depth in [NESTING_BOUND + 1, 110] {
        let case = format!("staged arguments nested {depth} deep");
        let staged = arguments_nested(depth);
        let stopped = stopped_with_staged_arguments(
            vec![
                ("call-1", "probe", r#"{"q":1}"#),
                ("call-2", "probe2", r#"{"r":2}"#),
            ],
            RecordingTools::probes(),
            "probe2",
            &staged,
        )
        .await;

        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let checkpointer = RecordingCheckpointer::new();
        let agent =
            resume_to_its_end(&stopped, &tools, Arc::clone(&checkpointer), Vec::new()).await;

        assert_eq!(
            dispatched_call_ids(&tools),
            vec!["call-2".to_string()],
            "{case}: the staged call is not dispatched again, the call beside it is"
        );
        assert!(
            !tools
                .plans_resolved()
                .iter()
                .any(|call_id| call_id == "call-1"),
            "{case}: no execution plan is resolved from the refused arguments: {:?}",
            tools.plans_resolved()
        );
        let results = tool_results(agent.session());
        let answer = result_of(&results, "call-1");
        assert!(
            answer.is_error,
            "{case}: the answer is an error result: {answer:?}"
        );
        let text = answer.text_content();
        assert!(
            text.contains("outcome_uncertain"),
            "{case}: the model is told that the call may have taken effect before the restart: \
             {text}"
        );
        assert!(
            !text.contains("the call was not run"),
            "{case}: the answer does not say that the call never ran: {text}"
        );
        assert!(
            text.contains(&format!(
                "nest arrays and objects more than {NESTING_BOUND} deep"
            )),
            "{case}: the answer names the bound: {text}"
        );
        assert!(
            !text.contains("[["),
            "{case}: the answer holds nothing of the refused arguments: {text}"
        );
        assert!(!result_of(&results, "call-2").is_error, "{case}");
        assert_eq!(
            stored_arguments(agent.session(), "call-1"),
            "{}",
            "{case}: the transcript keeps an empty argument object for the call"
        );

        for session in every_commit_read_back(&case, &checkpointer) {
            for row in assistant_rows(&session) {
                for call in row.tool_calls() {
                    assert!(
                        !call.args.get().contains("[["),
                        "{case}: a commit of the resumed run keeps nothing of the refused arguments"
                    );
                }
            }
        }
    }
}
