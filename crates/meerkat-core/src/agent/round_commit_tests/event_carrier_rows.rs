//! What a host's event stream and a suspended turn carry of a tool call
//! whose arguments were refused for a key the JSON layer reserves for
//! itself: nothing. Each event of such a round is written and read back as
//! it is, and a call that waits for an external callback is never the
//! refused one.

use super::*;

/// Arguments with a reserved key beside an ordinary one.
const RESERVED_ARGUMENTS: &str =
    r#"{"path":"private-notes.txt","$serde_json::private::RawValue":"{}"}"#;

/// Every event as it is written holds nothing of the refused arguments and
/// reads back as the event it is.
fn assert_written_and_read_back(events: &[AgentEvent]) {
    assert!(!events.is_empty(), "the run published events");
    for event in events {
        let written = serde_json::to_string(event)
            .unwrap_or_else(|error| panic!("an event is written: {error}: {event:?}"));
        assert!(
            !written.contains("private-notes") && !written.contains("RawValue"),
            "an event holds nothing of the refused arguments: {written}"
        );
        let _: AgentEvent = serde_json::from_str(&written)
            .unwrap_or_else(|error| panic!("an event reads back: {error}: {written}"));
    }
}

/// The events of a round with a refused call. The request event for that
/// call carries an empty argument object, as the transcript does, so a
/// host that records the stream writes nothing it cannot read back.
#[tokio::test]
async fn the_events_of_a_round_with_a_refused_call_carry_an_empty_argument_object() {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![
            ("call-1", "probe", RESERVED_ARGUMENTS),
            ("call-2", "probe2", r#"{"path":"kept.txt"}"#),
        ]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;

    let (tx, mut rx) = mpsc::channel(1024);
    let result = agent
        .run_with_events("start".into(), tx)
        .await
        .expect("the run completes");
    assert_eq!(result.text, "done");
    let events = drain(&mut rx);

    let requested: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolCallRequested { id, args, .. } => Some((
                id.clone(),
                serde_json::to_string(args).expect("the arguments are written"),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        requested,
        vec![
            ("call-1".to_string(), "{}".to_string()),
            ("call-2".to_string(), r#"{"path":"kept.txt"}"#.to_string()),
        ],
        "the refused call is announced with an empty argument object, its sibling as it was"
    );
    assert_written_and_read_back(&events);
}

/// A call that waits for an external callback suspends its turn with the
/// call's arguments in the pending terminal. A callback call whose
/// arguments were refused is not dispatched, so it suspends nothing: the
/// model is answered with the tool error and goes on. In a round with a
/// refused callback call and a clean one, the clean one alone is pending.
#[tokio::test]
async fn a_refused_callback_call_is_not_pending_and_its_arguments_reach_no_terminal() {
    let ask = no_action_rows::ASK;
    let ask_tools = || {
        vec![ToolDef::new(
            ask,
            "asks",
            serde_json::json!({ "type": "object" }),
        )]
    };

    // Alone: the turn is not suspended.
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", ask, RESERVED_ARGUMENTS)]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(ask_tools(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
    let (tx, mut rx) = mpsc::channel(1024);
    let result = agent
        .run_with_events("start".into(), tx)
        .await
        .expect("a refused callback call suspends nothing");
    assert_eq!(result.text, "done");
    assert!(
        tools.dispatched().is_empty(),
        "the refused call is not dispatched"
    );
    assert_written_and_read_back(&drain(&mut rx));

    // Beside a clean callback call: that one alone is pending.
    let client = ScriptedClient::new(vec![Step::Tools(vec![
        ("call-1", ask, RESERVED_ARGUMENTS),
        ("call-2", ask, "{}"),
    ])]);
    let tools = RecordingTools::new(ask_tools(), None);
    let mut agent = build_agent(fresh_session(), &client, &tools, None, true, None).await;
    let (tx, mut rx) = mpsc::channel(1024);
    let error = agent
        .run_with_events("start".into(), tx)
        .await
        .expect_err("the clean callback call suspends the turn");
    assert!(
        matches!(error, AgentError::CallbackPending { .. }),
        "{error:?}"
    );
    assert_eq!(
        tools
            .dispatched()
            .into_iter()
            .map(|(call_id, _)| call_id)
            .collect::<Vec<_>>(),
        vec!["call-2".to_string()],
        "only the clean call is dispatched"
    );
    let said = format!("{error:?}");
    assert!(
        !said.contains("private-notes") && !said.contains("RawValue"),
        "the pending terminal holds nothing of the refused arguments: {said}"
    );
    assert_written_and_read_back(&drain(&mut rx));
}
