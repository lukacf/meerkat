//! Rows of the `alert_user` tool: its bounds, what it hands its host, what
//! it answers, the forms of an alert's result, and what its description
//! tells the agent.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::RunId;
use crate::agent::{AgentToolDispatcher, ToolDispatchContext};
use crate::error::ToolError;
use crate::types::ToolCallView;

const TEXT: &str = "The nightly export wrote no rows.";

/// One alert the host was asked to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Raised {
    text: String,
    timeout: Duration,
    run_id: RunId,
    call_id: String,
}

/// A host that takes every alert and records it.
#[derive(Default)]
struct RecordingHost {
    raised: Mutex<Vec<Raised>>,
}

impl RecordingHost {
    fn raised(&self) -> Vec<Raised> {
        self.raised.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl AlertUserHost for RecordingHost {
    async fn raise(
        &self,
        request: AlertUserRequest<'_>,
    ) -> Result<AlertUserResult, AlertUserRefusal> {
        self.raised.lock().unwrap().push(Raised {
            text: request.text.to_owned(),
            timeout: request.timeout,
            run_id: request.run_id.clone(),
            call_id: request.call_id.to_owned(),
        });
        Ok(AlertUserResult::raised(
            format!("alert-of-{}", request.call_id),
            1_800_000_000_000,
        ))
    }
}

/// A host that refuses every alert with `refusal`.
struct RefusingHost(AlertUserRefusal);

#[async_trait::async_trait]
impl AlertUserHost for RefusingHost {
    async fn raise(
        &self,
        _request: AlertUserRequest<'_>,
    ) -> Result<AlertUserResult, AlertUserRefusal> {
        Err(self.0.clone())
    }
}

fn in_run(run_id: &RunId) -> ToolDispatchContext {
    let mut context = ToolDispatchContext::default();
    context.bind_run_id(run_id.clone());
    context
}

async fn call_named(
    dispatcher: &AlertUserDispatcher,
    context: &ToolDispatchContext,
    name: &str,
    call_id: &str,
    args: &Value,
) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
    let args = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
    dispatcher
        .dispatch_with_context(
            ToolCallView {
                id: call_id,
                name,
                args: &args,
            },
            context,
        )
        .await
}

async fn call(
    dispatcher: &AlertUserDispatcher,
    context: &ToolDispatchContext,
    call_id: &str,
    args: &Value,
) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
    call_named(dispatcher, context, ALERT_USER_TOOL, call_id, args).await
}

/// The result a successful call answered.
fn result_of(outcome: &crate::ops::ToolDispatchOutcome) -> Value {
    assert!(!outcome.result.is_error, "a success");
    serde_json::from_str(&outcome.result.text_content()).expect("a JSON result")
}

fn valid_args() -> Value {
    json!({"text": TEXT, "timeout_seconds": 600})
}

/// The members of a JSON object, in the order it lists them.
fn members(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect()
}

#[tokio::test]
async fn each_bound_broken_alone_is_refused_as_invalid_arguments_and_reaches_no_host() {
    let host = Arc::new(RecordingHost::default());
    let dispatcher = AlertUserDispatcher::new(Arc::clone(&host) as Arc<dyn AlertUserHost>);
    let context = in_run(&RunId::new());
    let too_long = "x".repeat(ALERT_USER_TEXT_MAX_BYTES + 1);
    for (what, args, names) in [
        ("no text", json!({}), "text"),
        ("an empty text", json!({"text": ""}), "`text` is empty"),
        (
            "a text of white space",
            json!({"text": " \n\t "}),
            "`text` is empty",
        ),
        (
            "a text one byte over the bound",
            json!({"text": too_long}),
            "is 1025 bytes, which must be at most 1024",
        ),
        ("a text that is no string", json!({"text": 7}), "string"),
        (
            "a timeout one second under the range",
            json!({"text": TEXT, "timeout_seconds": 59}),
            "`timeout_seconds` is 59, which must be at least 60 and at most 604800",
        ),
        (
            "a timeout one second over the range",
            json!({"text": TEXT, "timeout_seconds": 604_801}),
            "`timeout_seconds` is 604801, which must be at least 60 and at most 604800",
        ),
        (
            "a reader the agent names",
            json!({"text": TEXT, "recipient": "root@example.com"}),
            "recipient",
        ),
        ("a title", json!({"text": TEXT, "title": "Export"}), "title"),
    ] {
        let error = call(&dispatcher, &context, "call-1", &args)
            .await
            .expect_err(what);
        let ToolError::InvalidArguments { name, reason } = &error else {
            panic!("{what}: {error:?}");
        };
        assert_eq!(name, ALERT_USER_TOOL, "{what}");
        assert!(reason.contains(names), "{what}: {reason}");
    }
    assert_eq!(
        host.raised(),
        Vec::new(),
        "no refused call reaches the host"
    );
}

#[tokio::test]
async fn a_call_at_each_bound_is_taken() {
    let host = Arc::new(RecordingHost::default());
    let dispatcher = AlertUserDispatcher::new(Arc::clone(&host) as Arc<dyn AlertUserHost>);
    let context = in_run(&RunId::new());
    let longest = "x".repeat(ALERT_USER_TEXT_MAX_BYTES);
    for (call_id, args) in [
        ("longest", json!({"text": longest})),
        ("shortest", json!({"text": "x"})),
        ("briefest", json!({"text": TEXT, "timeout_seconds": 60})),
        (
            "longest-wait",
            json!({"text": TEXT, "timeout_seconds": 604_800}),
        ),
    ] {
        let outcome = call(&dispatcher, &context, call_id, &args)
            .await
            .unwrap_or_else(|error| panic!("{call_id}: {error:?}"));
        assert_eq!(result_of(&outcome)["outcome"], "raised", "{call_id}");
    }
    let raised = host.raised();
    assert_eq!(raised.len(), 4);
    assert_eq!(raised[0].text.len(), 1024);
    assert_eq!(raised[2].timeout, Duration::from_mins(1));
    assert_eq!(raised[3].timeout, Duration::from_hours(168));
}

#[tokio::test]
async fn a_valid_call_hands_the_host_the_text_the_timeout_the_run_and_the_call() {
    let host = Arc::new(RecordingHost::default());
    let dispatcher = AlertUserDispatcher::new(Arc::clone(&host) as Arc<dyn AlertUserHost>);
    let run_id = RunId::new();
    let context = in_run(&run_id);

    let outcome = call(&dispatcher, &context, "call-7", &valid_args())
        .await
        .expect("the call is taken");
    assert_eq!(result_of(&outcome)["alert_id"], "alert-of-call-7");
    assert_eq!(
        host.raised(),
        vec![Raised {
            text: TEXT.to_owned(),
            timeout: Duration::from_mins(10),
            run_id: run_id.clone(),
            call_id: "call-7".to_owned(),
        }]
    );

    // A call that names no timeout waits the default hour, and the text is
    // handed on as it was written, its outer white space with it.
    let padded = format!("  {TEXT}\n");
    call(&dispatcher, &context, "call-8", &json!({"text": padded}))
        .await
        .expect("the call is taken");
    let raised = host.raised();
    assert_eq!(raised[1].timeout, Duration::from_hours(1));
    assert_eq!(raised[1].call_id, "call-8");
    assert_eq!(raised[1].text, padded);
}

#[tokio::test]
async fn a_call_outside_a_run_is_refused_and_not_as_invalid_arguments() {
    let host = Arc::new(RecordingHost::default());
    let dispatcher = AlertUserDispatcher::new(Arc::clone(&host) as Arc<dyn AlertUserHost>);
    let error = call(
        &dispatcher,
        &ToolDispatchContext::default(),
        "call-1",
        &valid_args(),
    )
    .await
    .expect_err("a person is alerted from a run");
    assert!(
        matches!(error, ToolError::ExecutionFailed { .. }),
        "{error:?}"
    );
    // The plain dispatch has no run either.
    let args = serde_json::value::RawValue::from_string(valid_args().to_string()).unwrap();
    let error = dispatcher
        .dispatch(ToolCallView {
            id: "call-2",
            name: ALERT_USER_TOOL,
            args: &args,
        })
        .await
        .expect_err("a person is alerted from a run");
    assert!(
        matches!(error, ToolError::ExecutionFailed { .. }),
        "{error:?}"
    );
    assert_eq!(host.raised(), Vec::new());
}

#[tokio::test]
async fn a_call_of_another_name_is_not_found_and_reaches_no_host() {
    let host = Arc::new(RecordingHost::default());
    let dispatcher = AlertUserDispatcher::new(Arc::clone(&host) as Arc<dyn AlertUserHost>);
    let error = call_named(
        &dispatcher,
        &in_run(&RunId::new()),
        "ask_user",
        "call-1",
        &valid_args(),
    )
    .await
    .expect_err("not this dispatcher's tool");
    assert!(matches!(error, ToolError::NotFound { .. }), "{error:?}");
    assert_eq!(host.raised(), Vec::new());
}

#[tokio::test]
async fn a_host_refusal_is_a_tool_error_of_its_kind() {
    let context = in_run(&RunId::new());
    let invalid = AlertUserDispatcher::new(Arc::new(RefusingHost(AlertUserRefusal::Invalid(
        "this call raised another alert before".to_owned(),
    ))));
    let error = call(&invalid, &context, "call-1", &valid_args())
        .await
        .expect_err("refused");
    let ToolError::InvalidArguments { reason, .. } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(reason, "this call raised another alert before");

    let failed = AlertUserDispatcher::new(Arc::new(RefusingHost(AlertUserRefusal::Failed(
        "the alert store is unavailable".to_owned(),
    ))));
    let error = call(&failed, &context, "call-1", &valid_args())
        .await
        .expect_err("refused");
    let ToolError::ExecutionFailed { message } = &error else {
        panic!("{error:?}");
    };
    assert_eq!(message, "the alert store is unavailable");
}

#[tokio::test]
async fn a_host_with_no_surface_answers_no_human_surface_as_a_success_at_once() {
    let dispatcher = AlertUserDispatcher::new(Arc::new(NoAlertUserSurface));
    let outcome = call(&dispatcher, &in_run(&RunId::new()), "call-1", &valid_args())
        .await
        .expect("a success, not a tool error");
    let result = result_of(&outcome);
    assert_eq!(members(&result), vec!["note", "outcome"], "{result}");
    assert_eq!(result["outcome"], "no_human_surface", "{result}");
    let note = result["note"].as_str().expect("a note");
    assert!(note.contains("Nothing was raised"), "{note}");
    assert!(note.contains("nothing will arrive"), "{note}");
}

#[tokio::test]
async fn the_raised_result_has_its_documented_shape() {
    let host = Arc::new(RecordingHost::default());
    let dispatcher = AlertUserDispatcher::new(Arc::clone(&host) as Arc<dyn AlertUserHost>);
    let outcome = call(&dispatcher, &in_run(&RunId::new()), "call-1", &valid_args())
        .await
        .expect("the call is taken");
    let result = result_of(&outcome);
    let note = result["note"].as_str().expect("a note").to_owned();
    assert_eq!(
        result,
        json!({
            "outcome": "raised",
            "alert_id": "alert-of-call-1",
            "acknowledge_by": "2027-01-15T08:00:00.000Z",
            "note": note,
        })
    );
    for names in [
        "does not wait",
        "told once",
        "`alert_user_result` input",
        "`alert_id`",
        "`acknowledge_by`",
        "Do not raise it again",
    ] {
        assert!(note.contains(names), "{names}: {note}");
    }
    let typed: AlertUserResult = serde_json::from_value(result).expect("the typed result");
    assert_eq!(
        typed,
        AlertUserResult::raised("alert-of-call-1", 1_800_000_000_000)
    );
    assert_eq!(typed.outcome(), AlertUserOutcome::Raised);
    assert_eq!(typed.alert_id(), Some("alert-of-call-1"));
    assert_eq!(typed.acknowledge_by(), Some("2027-01-15T08:00:00.000Z"));
    assert_eq!(typed.acknowledged_at(), None);
    assert_eq!(typed.note(), note);
}

#[test]
fn an_ended_result_says_how_the_alert_ended_and_nothing_of_who() {
    // The deadline was one hour after the acknowledgement.
    let acknowledged =
        AlertUserResult::acknowledged("alert-1", 1_800_003_600_000, 1_800_000_000_000);
    let note = acknowledged.note().to_owned();
    let written = serde_json::to_value(&acknowledged).unwrap();
    assert_eq!(
        written,
        json!({
            "outcome": "acknowledged",
            "alert_id": "alert-1",
            "acknowledge_by": "2027-01-15T09:00:00.000Z",
            "acknowledged_at": "2027-01-15T08:00:00.000Z",
            "note": note,
        })
    );
    assert_eq!(
        members(&written),
        vec![
            "acknowledge_by",
            "acknowledged_at",
            "alert_id",
            "note",
            "outcome"
        ],
        "exactly these members"
    );
    assert!(note.contains("they saw it"), "{note}");
    assert!(
        note.contains("not an answer, an approval or an instruction"),
        "{note}"
    );

    for (result, token, says) in [
        (
            AlertUserResult::timed_out("alert-2", 1_800_000_000_000),
            "timed_out",
            "raise it again if a person must still see it",
        ),
        (
            AlertUserResult::withdrawn("alert-2", 1_800_000_000_000),
            "withdrawn",
            "Nothing more will arrive",
        ),
    ] {
        let note = result.note().to_owned();
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({
                "outcome": token,
                "alert_id": "alert-2",
                "acknowledge_by": "2027-01-15T08:00:00.000Z",
                "note": note,
            }),
        );
        assert!(note.contains(says), "{token}: {note}");
        assert_eq!(result.acknowledged_at(), None);
        assert_eq!(result.acknowledge_by(), Some("2027-01-15T08:00:00.000Z"));
    }

    // The result has no member that could say who: its whole vocabulary is
    // these five, and it decodes nothing beside them.
    let with_a_person = json!({
        "outcome": "acknowledged",
        "alert_id": "alert-1",
        "acknowledge_by": "2027-01-15T09:00:00.000Z",
        "acknowledged_at": "2027-01-15T08:00:00.000Z",
        "note": "n",
        "acknowledged_by": "root@example.com",
    });
    let refused = serde_json::from_value::<AlertUserResult>(with_a_person)
        .expect_err("a result names nobody");
    assert!(refused.to_string().contains("acknowledged_by"), "{refused}");
}

#[test]
fn a_result_decodes_only_in_the_form_of_its_outcome() {
    let at = "2027-01-15T08:00:00.000Z";
    // Each outcome's own form decodes, and encodes back to itself.
    for form in [
        json!({"outcome": "raised", "alert_id": "a", "acknowledge_by": at, "note": "n"}),
        json!({
            "outcome": "acknowledged", "alert_id": "a", "acknowledge_by": at,
            "acknowledged_at": at, "note": "n",
        }),
        json!({"outcome": "timed_out", "alert_id": "a", "acknowledge_by": at, "note": "n"}),
        json!({"outcome": "withdrawn", "alert_id": "a", "acknowledge_by": at, "note": "n"}),
        json!({"outcome": "no_human_surface", "note": "n"}),
    ] {
        let typed: AlertUserResult =
            serde_json::from_value(form.clone()).unwrap_or_else(|error| panic!("{form}: {error}"));
        assert_eq!(serde_json::to_value(&typed).unwrap(), form);
    }
    // A member that belongs to another outcome, or a missing one, does not.
    for (what, form) in [
        (
            "a pending alert without its deadline",
            json!({"outcome": "raised", "alert_id": "a", "note": "n"}),
        ),
        (
            "a pending alert without its id",
            json!({"outcome": "raised", "acknowledge_by": at, "note": "n"}),
        ),
        (
            "a pending alert that was acknowledged",
            json!({
                "outcome": "raised", "alert_id": "a", "acknowledge_by": at,
                "acknowledged_at": at, "note": "n",
            }),
        ),
        (
            "an acknowledgement without its time",
            json!({"outcome": "acknowledged", "alert_id": "a", "acknowledge_by": at, "note": "n"}),
        ),
        (
            "an acknowledgement without the deadline",
            json!({"outcome": "acknowledged", "alert_id": "a", "acknowledged_at": at, "note": "n"}),
        ),
        (
            "a timed out alert with a time of acknowledgement",
            json!({
                "outcome": "timed_out", "alert_id": "a", "acknowledge_by": at,
                "acknowledged_at": at, "note": "n",
            }),
        ),
        (
            "a timed out alert without the deadline",
            json!({"outcome": "timed_out", "alert_id": "a", "note": "n"}),
        ),
        (
            "a withdrawn alert without its id",
            json!({"outcome": "withdrawn", "acknowledge_by": at, "note": "n"}),
        ),
        (
            "nothing raised, with an id",
            json!({"outcome": "no_human_surface", "alert_id": "a", "note": "n"}),
        ),
        (
            "nothing raised, with a deadline",
            json!({"outcome": "no_human_surface", "acknowledge_by": at, "note": "n"}),
        ),
        (
            "an outcome the vocabulary does not have",
            json!({"outcome": "dismissed", "alert_id": "a", "acknowledge_by": at, "note": "n"}),
        ),
        (
            "no note",
            json!({"outcome": "timed_out", "alert_id": "a", "acknowledge_by": at}),
        ),
    ] {
        assert!(
            serde_json::from_value::<AlertUserResult>(form.clone()).is_err(),
            "{what} decodes: {form}"
        );
    }
}

#[test]
fn the_description_names_use_the_difference_from_ask_user_and_every_outcome() {
    let dispatcher = AlertUserDispatcher::new(Arc::new(NoAlertUserSurface));
    let tools = dispatcher.tools();
    assert_eq!(tools.len(), 1, "exactly one tool");
    let tool = &tools[0];
    assert_eq!(tool.name.as_str(), ALERT_USER_TOOL);
    assert_eq!(ALERT_USER_TOOL, "alert_user");
    assert!(dispatcher.tool_catalog_capabilities().exact_catalog);

    let description = tool.description.as_str();
    for (what, names) in [
        ("what it does", "Alert a person"),
        ("when to use it", "a fact a person has to know about"),
        ("that it asks nothing", "It asks nothing"),
        ("the tool for a choice", "use `ask_user`"),
        (
            "that the agent names no reader",
            "You do not choose who sees the alert",
        ),
        ("that it does not wait", "returns at once"),
        ("how its end arrives", "`alert_user_result` input"),
        ("that the end comes once", "told once"),
        ("that nobody is named", "you are not told who"),
        (
            "that an acknowledgement is no answer",
            "not an answer or an approval",
        ),
        (
            "the timeout",
            "`timeout_seconds` is 60 to 604800 (default 3600)",
        ),
        ("the text's bound", "at most 1024 bytes and not empty"),
        (
            "that a pending alert is not repeated",
            "do not repeat an alert that is still pending",
        ),
    ] {
        assert!(description.contains(names), "{what}: {description}");
    }
    for outcome in [
        AlertUserOutcome::Raised,
        AlertUserOutcome::Acknowledged,
        AlertUserOutcome::TimedOut,
        AlertUserOutcome::Withdrawn,
        AlertUserOutcome::NoHumanSurface,
    ] {
        let token = format!("`{}` (", outcome.as_str());
        assert!(
            description.contains(&token),
            "the outcome {} and its meaning: {description}",
            outcome.as_str()
        );
        assert_eq!(
            serde_json::to_value(outcome).unwrap(),
            json!(outcome.as_str()),
            "the token is the wire form"
        );
    }
    assert_eq!(ALERT_USER_RESULT_INPUT, "alert_user_result");
}

#[test]
fn the_schema_is_closed_and_carries_the_bounds() {
    let dispatcher = AlertUserDispatcher::new(Arc::new(NoAlertUserSurface));
    let schema = dispatcher.tools()[0].input_schema.clone();
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(schema["required"], json!(["text"]));
    assert_eq!(
        members(&schema["properties"]),
        vec!["text", "timeout_seconds"]
    );
    let text = &schema["properties"]["text"];
    assert_eq!(text["minLength"], json!(1));
    assert_eq!(text["maxLength"], json!(1024));
    let timeout = &schema["properties"]["timeout_seconds"];
    assert_eq!(timeout["minimum"], json!(60));
    assert_eq!(timeout["maximum"], json!(604_800));
    for (name, property) in schema["properties"].as_object().expect("an object schema") {
        assert!(
            property["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "{name} says what it is for"
        );
    }
}

#[test]
fn a_hosts_own_note_replaces_the_stock_words_and_nothing_else() {
    let stock = AlertUserResult::raised("alert-1", 1_800_000_000_000);
    let noted = stock
        .clone()
        .with_note("The host holds this alert. Nobody can see it here as configured.");
    assert_eq!(
        noted.note(),
        "The host holds this alert. Nobody can see it here as configured."
    );
    assert_ne!(noted, stock);
    assert_eq!(noted.outcome(), stock.outcome());
    assert_eq!(noted.alert_id(), stock.alert_id());
    assert_eq!(noted.acknowledge_by(), stock.acknowledge_by());
    assert_eq!(noted.acknowledged_at(), None);
    // It is still in the form of its outcome: it writes the same members
    // and reads back as itself.
    let written = serde_json::to_value(&noted).unwrap();
    assert_eq!(
        members(&written),
        vec!["acknowledge_by", "alert_id", "note", "outcome"]
    );
    let read: AlertUserResult = serde_json::from_value(written).expect("the typed result");
    assert_eq!(read, noted);
}

#[test]
fn the_timeout_is_ask_users_range_and_default() {
    assert_eq!(
        (
            ALERT_USER_TIMEOUT_MIN_SECONDS,
            ALERT_USER_TIMEOUT_MAX_SECONDS,
            ALERT_USER_TIMEOUT_DEFAULT_SECONDS,
        ),
        (
            crate::ask_user::ASK_USER_TIMEOUT_MIN_SECONDS,
            crate::ask_user::ASK_USER_TIMEOUT_MAX_SECONDS,
            crate::ask_user::ASK_USER_TIMEOUT_DEFAULT_SECONDS,
        )
    );
    assert_eq!(alert_user_timeout(None), Ok(Duration::from_hours(1)));
    assert_eq!(
        alert_user_timeout(Some(59)),
        Err(AlertUserInvalid::TimeoutOutOfRange { seconds: 59 })
    );
    assert_eq!(alert_user_text(" x "), Ok(" x "));
    assert_eq!(alert_user_text("\n"), Err(AlertUserInvalid::EmptyText));
}
