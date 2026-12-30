//! Provider-executed tool content with a key the JSON layer reserves for
//! itself, through the real agent loop. Such content is written by a
//! provider, or by the model for a server tool's input, and is kept with
//! the session as a free value. With such a key it would not be read back
//! as it was written, so the loop keeps it as its JSON text in a string:
//! the turn goes on, every commit reads back, earlier history stays
//! readable, and one warning names the kind of tool.

use super::*;
use crate::agent::refusal_warning_capture::RefusalWarnings;

/// The module whose warning says that such content was kept as text.
const KEPT_AS_TEXT_WARNINGS: &str = "meerkat_core::reserved_json_key";

/// Provider tool content with a reserved key, each as a provider's response
/// can hold it once it is read as a value.
fn contents_with_a_reserved_key() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        (
            "the key behind another key",
            serde_json::json!({ "query": "private-notes", "$serde_json::private::RawValue": "{}" }),
        ),
        (
            "the key behind a key that sorts before it",
            serde_json::json!({ "!query": "private-notes", "$serde_json::private::RawValue": "{}" }),
        ),
        (
            "the key nested in a list",
            serde_json::json!({
                "results": [{ "title": "private-notes", "$serde_json::private::RawValue": "[1]" }]
            }),
        ),
        (
            "another key of the namespace",
            serde_json::json!({ "type": "web_search_call", "$serde_json::private::Other": 1 }),
        ),
    ]
}

fn server_tool_content(content: serde_json::Value) -> AssistantBlock {
    AssistantBlock::ServerToolContent {
        id: Some("srv_1".to_string()),
        kind: meerkat_core::ServerToolKind::WebSearch,
        content,
        meta: None,
    }
}

/// The content of every provider tool block the transcript holds.
fn stored_contents(session: &Session) -> Vec<serde_json::Value> {
    assistant_rows(session)
        .into_iter()
        .flat_map(|row| row.blocks.iter())
        .filter_map(|block| match block {
            AssistantBlock::ServerToolContent { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect()
}

/// `session` as a store writes it, read back.
fn read_back(case: &str, what: &str, session: &Session) -> Session {
    let written = serde_json::to_string(session)
        .unwrap_or_else(|error| panic!("{case}: {what} is written: {error}"));
    serde_json::from_str(&written)
        .unwrap_or_else(|error| panic!("{case}: {what} reads back: {error}"))
}

/// A session with one finished turn in it: the history a later turn adds to.
async fn session_with_an_earlier_turn() -> Session {
    let client = ScriptedClient::new(vec![Step::Answer("an earlier answer")]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(
        fresh_session(),
        &client,
        &tools,
        Some(RecordingCheckpointer::new()),
        true,
        None,
    )
    .await;
    agent
        .run("an earlier question".into())
        .await
        .expect("the earlier turn completes");
    agent.session().clone()
}

/// A tool round whose response holds such content beside a tool call. The
/// turn goes on: the tool runs and the model answers. The transcript keeps
/// the content as its JSON text in a string, the same text the value is
/// written as, so nothing of it is lost. Every commit of the run and the
/// session at its end read back, with the earlier turn as it was. One
/// warning is logged, with the kind of tool and the size of the content, and
/// nothing that the provider wrote: neither the content nor the block's id.
#[tokio::test]
async fn provider_tool_content_with_a_reserved_key_is_kept_as_text_and_every_commit_reads_back() {
    for (case, content) in contents_with_a_reserved_key() {
        let earlier = session_with_an_earlier_turn().await;
        let earlier_rows = earlier.messages().len();
        let as_text = serde_json::to_string(&content).expect("a value is written as text");

        let (warnings, _installed) = RefusalWarnings::install_for(KEPT_AS_TEXT_WARNINGS);
        let client = ScriptedClient::new(vec![
            Step::Response(
                vec![
                    server_tool_content(content.clone()),
                    tool_use("call-1", "probe", "{}"),
                ],
                StopReason::ToolUse,
            ),
            Step::Answer("done"),
        ]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let checkpointer = RecordingCheckpointer::new();
        let mut agent = build_agent(
            earlier.clone(),
            &client,
            &tools,
            Some(Arc::clone(&checkpointer)),
            true,
            None,
        )
        .await;
        let result = agent
            .run("search".into())
            .await
            .unwrap_or_else(|error| panic!("{case}: the turn goes on to its end: {error}"));
        assert_eq!(result.text, "done", "{case}");
        assert_eq!(
            tools
                .dispatched()
                .into_iter()
                .map(|(call_id, _)| call_id)
                .collect::<Vec<_>>(),
            vec!["call-1".to_string()],
            "{case}: the tool call beside the content runs"
        );

        let commits = checkpointer.commits();
        assert!(!commits.is_empty(), "{case}: the run commits");
        for (index, (session, _)) in commits.iter().enumerate() {
            let read = read_back(case, &format!("commit {index}"), session);
            read.try_run_cursor()
                .unwrap_or_else(|error| panic!("{case}: the cursor of commit {index}: {error:?}"));
        }
        let read = read_back(case, "the session at the end of the run", agent.session());
        assert_eq!(
            &read.messages()[..earlier_rows],
            earlier.messages(),
            "{case}: the earlier turn reads back as it was"
        );
        assert_eq!(
            stored_contents(&read),
            vec![serde_json::Value::String(as_text.clone())],
            "{case}: the content is kept as its JSON text"
        );

        let logged = warnings.logged();
        let [warning] = logged.as_slice() else {
            panic!("{case}: one warning for the one block: {logged:?}");
        };
        assert!(
            warning.contains("tool=\"web_search\" "),
            "{case}: the warning names the kind of tool: {warning}"
        );
        assert!(
            warning.contains(&format!("content_bytes={} ", as_text.len())),
            "{case}: the warning carries the size of the content: {warning}"
        );
        assert!(
            !warning.contains("private-notes") && !warning.contains("srv_1"),
            "{case}: the warning holds nothing that the provider wrote: {warning}"
        );
    }
}

/// The same for a final answer without a tool call, where the content sits
/// in the run's last message.
#[tokio::test]
async fn provider_tool_content_with_a_reserved_key_in_a_final_answer_is_kept_as_text() {
    for (case, content) in contents_with_a_reserved_key() {
        let as_text = serde_json::to_string(&content).expect("a value is written as text");
        let client = ScriptedClient::new(vec![Step::Response(
            vec![
                server_tool_content(content.clone()),
                AssistantBlock::Text {
                    text: "done".to_string(),
                    meta: None,
                },
            ],
            StopReason::EndTurn,
        )]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let mut agent = build_agent(
            fresh_session(),
            &client,
            &tools,
            Some(RecordingCheckpointer::new()),
            true,
            None,
        )
        .await;
        let result = agent
            .run("search".into())
            .await
            .unwrap_or_else(|error| panic!("{case}: the turn completes: {error}"));
        assert_eq!(result.text, "done", "{case}");

        let read = read_back(case, "the session at the end of the run", agent.session());
        assert_eq!(
            stored_contents(&read),
            vec![serde_json::Value::String(as_text)],
            "{case}: the content is kept as its JSON text"
        );
    }
}

/// Content that only resembles such a key is kept as the value it is, and
/// nothing is logged: shorter prefixes of the namespace, another case, and
/// the key's text inside a string value.
#[tokio::test]
async fn provider_tool_content_that_only_resembles_a_reserved_key_is_kept_as_a_value() {
    for content in [
        serde_json::json!({ "$serde_json": 1, "$serde_json::private": 2, "$serde_json::private:": 3 }),
        serde_json::json!({ "$SERDE_JSON::PRIVATE::RawValue": 4 }),
        serde_json::json!({ "text": "$serde_json::private::RawValue", "list": ["$serde_json::private::"] }),
    ] {
        let (warnings, _installed) = RefusalWarnings::install_for(KEPT_AS_TEXT_WARNINGS);
        let client = ScriptedClient::new(vec![
            Step::Response(
                vec![
                    server_tool_content(content.clone()),
                    tool_use("call-1", "probe", "{}"),
                ],
                StopReason::ToolUse,
            ),
            Step::Answer("done"),
        ]);
        let tools = RecordingTools::new(RecordingTools::probes(), None);
        let mut agent = build_agent(
            fresh_session(),
            &client,
            &tools,
            Some(RecordingCheckpointer::new()),
            true,
            None,
        )
        .await;
        agent
            .run("search".into())
            .await
            .unwrap_or_else(|error| panic!("{content}: the turn completes: {error}"));
        let read = read_back(
            &content.to_string(),
            "the session at the end of the run",
            agent.session(),
        );
        assert_eq!(stored_contents(&read), vec![content.clone()], "{content}");
        assert_eq!(warnings.logged(), Vec::<String>::new(), "{content}");
    }
}

/// A round staged by a first commit is settled again when its run is
/// resumed: provider tool content with such a key in the staged message, in
/// each form a stored cursor can hold and read back, is kept as its JSON
/// text, and every commit of the resumed run reads back.
#[tokio::test]
async fn staged_provider_tool_content_with_a_reserved_key_is_kept_as_text_at_a_resume() {
    for (case, content) in [
        (
            "the key behind a key that sorts before it",
            serde_json::json!({ "!query": "private-notes", "$serde_json::private::RawValue": "{}" }),
        ),
        (
            "another key of the namespace",
            serde_json::json!({ "type": "web_search_call", "$serde_json::private::Other": 1 }),
        ),
    ] {
        let as_text = serde_json::to_string(&content).expect("a value is written as text");
        let mut stopped = stop_inside_first_round(
            vec![("call-1", "probe", r#"{"q":1}"#)],
            RecordingTools::probes(),
            "probe",
        )
        .await;
        let RunResumePoint::ToolsPending { assistant_message } = &mut stopped.cursor.resume_point
        else {
            panic!("{case}: the first commit staged the round");
        };
        assistant_message
            .blocks
            .insert(0, server_tool_content(content.clone()));
        let mut tail = stopped.tail.clone();
        tail.set_run_cursor(&stopped.cursor)
            .unwrap_or_else(|error| panic!("{case}: the cursor is recorded: {error:?}"));
        let tail = read_back(case, "the stored tail", &tail);
        let cursor = cursor_of(&tail).expect("the cursor reads back");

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
        agent
            .resume_run(cursor, stopped.receipt.clone(), None, None, Vec::new())
            .await
            .unwrap_or_else(|error| panic!("{case}: the resumed run goes on to its end: {error}"));

        let commits = checkpointer.commits();
        assert!(!commits.is_empty(), "{case}: the resumed run commits");
        for (index, (session, _)) in commits.iter().enumerate() {
            read_back(case, &format!("commit {index} of the resumed run"), session);
        }
        let read = read_back(case, "the session at the end of the run", agent.session());
        assert_eq!(
            stored_contents(&read),
            vec![serde_json::Value::String(as_text)],
            "{case}: the staged content is kept as its JSON text"
        );
    }
}

/// The deepest nesting of arrays and objects that is taken.
const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

/// Provider tool content whose arrays and objects nest `depth` deep.
fn content_nested(depth: usize) -> serde_json::Value {
    let mut value = serde_json::json!("private-notes");
    for _ in 1..depth {
        value = serde_json::Value::Array(vec![value]);
    }
    serde_json::json!({ "results": value })
}

/// A tool round whose response holds provider tool content nested `depth`
/// deep beside a tool call, run durably to the model's answer. Every commit
/// of the run and the session at its end are written and read back. Hands
/// back the provider tool contents the transcript keeps and the warnings
/// that were logged.
async fn round_with_provider_content_nested(depth: usize) -> (Vec<serde_json::Value>, Vec<String>) {
    let case = format!("provider tool content nested {depth} deep");
    let (warnings, _installed) = RefusalWarnings::install_for(KEPT_AS_TEXT_WARNINGS);
    let client = ScriptedClient::new(vec![
        Step::Response(
            vec![
                server_tool_content(content_nested(depth)),
                tool_use("call-1", "probe", "{}"),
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
    let result = agent
        .run("search".into())
        .await
        .unwrap_or_else(|error| panic!("{case}: the turn goes on to its end: {error}"));
    assert_eq!(result.text, "done", "{case}");

    let commits = checkpointer.commits();
    assert!(!commits.is_empty(), "{case}: the run commits");
    for (index, (session, _)) in commits.iter().enumerate() {
        read_back(&case, &format!("commit {index}"), session);
    }
    let read = read_back(&case, "the session at the end of the run", agent.session());
    (stored_contents(&read), warnings.logged())
}

/// Provider tool content nested to the bound is kept as the value it is,
/// without a warning. Nested one level deeper, and at depths around and
/// beyond what the JSON layer reads, it is kept as its JSON text in a
/// string, which nests nothing, with one warning that carries the kind of
/// tool and the size of the content and nothing that the provider wrote.
/// Every commit of each run is written and read back.
#[tokio::test]
async fn provider_tool_content_nested_past_the_bound_is_kept_as_text_and_every_commit_reads_back() {
    let (kept, logged) = round_with_provider_content_nested(NESTING_BOUND).await;
    assert_eq!(
        kept,
        vec![content_nested(NESTING_BOUND)],
        "nested to the bound: the content is kept as the value it is"
    );
    assert!(
        logged.is_empty(),
        "nested to the bound: no warning is logged: {logged:?}"
    );

    for depth in [NESTING_BOUND + 1, 120, 127, 200] {
        let case = format!("provider tool content nested {depth} deep");
        let as_text =
            serde_json::to_string(&content_nested(depth)).expect("a value is written as text");
        let (kept, logged) = round_with_provider_content_nested(depth).await;
        assert_eq!(
            kept,
            vec![serde_json::Value::String(as_text.clone())],
            "{case}: the content is kept as its JSON text"
        );
        let [warning] = logged.as_slice() else {
            panic!("{case}: one warning for the one block: {logged:?}");
        };
        assert!(
            warning.contains("tool=\"web_search\" "),
            "{case}: the warning names the kind of tool: {warning}"
        );
        assert!(
            warning.contains(&format!("content_bytes={} ", as_text.len())),
            "{case}: the warning carries the size of the content: {warning}"
        );
        assert!(
            !warning.contains("private-notes") && !warning.contains("srv_1"),
            "{case}: the warning holds nothing that the provider wrote: {warning}"
        );
    }
}
