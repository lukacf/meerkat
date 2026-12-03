//! Rows for the `acknowledge_arrival` comms tool: an agent acknowledges an
//! arrival by the id its notice shows (the `Delivery ID` line), without the
//! arrival's content and without a reply.

use super::*;

use parking_lot::Mutex;
use tokio::sync::Notify;

const TOOL: &str = "acknowledge_arrival";
const ID_FIELD: &str = "delivery_id";

/// A comms runtime that only counts what the tool asks it to send.
struct CountingRuntime {
    sends: Mutex<usize>,
    notify: Arc<Notify>,
}

impl CountingRuntime {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            sends: Mutex::new(0),
            notify: Arc::new(Notify::new()),
        })
    }

    fn sends(&self) -> usize {
        *self.sends.lock()
    }
}

#[async_trait::async_trait]
impl CoreCommsRuntime for CountingRuntime {
    async fn send(
        &self,
        _cmd: meerkat_core::comms::CommsCommand,
    ) -> Result<meerkat_core::comms::SendReceipt, meerkat_core::comms::SendError> {
        *self.sends.lock() += 1;
        Err(meerkat_core::comms::SendError::Unsupported(
            "an acknowledgement sends nothing".to_string(),
        ))
    }

    fn inbox_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.notify)
    }
}

/// The session's acknowledgement authority as a host would attach it: it
/// answers each id with the answer the row scripted for it and records the
/// ids it was asked about, exactly as written.
struct ScriptedAcknowledger {
    answers: Vec<(
        &'static str,
        Result<ArrivalAcknowledgement, ArrivalAcknowledgeFailure>,
    )>,
    asked: Mutex<Vec<String>>,
}

impl ScriptedAcknowledger {
    fn new(
        answers: Vec<(
            &'static str,
            Result<ArrivalAcknowledgement, ArrivalAcknowledgeFailure>,
        )>,
    ) -> Arc<Self> {
        Arc::new(Self {
            answers,
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().clone()
    }
}

#[async_trait::async_trait]
impl ArrivalAcknowledger for ScriptedAcknowledger {
    async fn acknowledge(
        &self,
        shown_id: &str,
    ) -> Result<ArrivalAcknowledgement, ArrivalAcknowledgeFailure> {
        self.asked.lock().push(shown_id.to_string());
        self.answers
            .iter()
            .find(|(id, _)| *id == shown_id)
            .map_or(Ok(ArrivalAcknowledgement::NoSuchArrival), |(_, answer)| {
                answer.clone()
            })
    }
}

fn runtime_less_context() -> ToolContext {
    let (_inbox, inbox_sender) = crate::inbox::Inbox::new_transport_only();
    let router = Arc::new(Router::new(
        Keypair::generate(),
        CommsConfig::default(),
        inbox_sender,
        false,
    ));
    let trusted_peers = router.trusted_peers_view();
    ToolContext {
        router,
        trusted_peers,
        runtime: None,
    }
}

fn context_with(
    runtime: &Arc<CountingRuntime>,
    acknowledger: Option<&Arc<ScriptedAcknowledger>>,
) -> ToolContext {
    let mut ctx = runtime_less_context();
    let runtime: Arc<dyn CoreCommsRuntime> = runtime.clone();
    let mut handle = RuntimeCommsCommandHandle::new(runtime);
    if let Some(acknowledger) = acknowledger {
        let acknowledger: Arc<dyn ArrivalAcknowledger> = acknowledger.clone();
        handle = handle.with_arrival_acknowledger(acknowledger);
    }
    ctx.runtime = Some(handle);
    ctx
}

async fn acknowledge(ctx: &ToolContext, id: &str) -> Result<Value, String> {
    handle_tools_call(ctx, TOOL, &json!({ ID_FIELD: id })).await
}

fn keys(answer: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = answer
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default();
    keys.sort_unstable();
    keys
}

/// The tool is listed beside the other comms tools, and its only input is
/// the arrival's id: no peer, no body, no blocks, and no unknown field. Its
/// description says what it does not do.
#[test]
fn comms_tools_list_an_acknowledge_tool_that_takes_only_the_arrival_id() {
    let tools = tools_list();
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let tool = tools
        .iter()
        .find(|tool| tool["name"].as_str() == Some(TOOL))
        .unwrap_or_else(|| panic!("{TOOL} is not a listed comms tool; listed: {names:?}"));

    let schema = &tool["inputSchema"];
    let properties: Vec<&str> = schema["properties"]
        .as_object()
        .map(|properties| properties.keys().map(String::as_str).collect())
        .unwrap_or_default();
    assert_eq!(
        properties,
        vec![ID_FIELD],
        "{TOOL} takes the arrival's id and nothing else"
    );
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|required| required.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert_eq!(required, vec![ID_FIELD], "{TOOL} requires the arrival's id");
    assert_eq!(
        schema["additionalProperties"],
        json!(false),
        "{TOOL} refuses a field it does not name"
    );

    let description = tool["description"].as_str().unwrap_or_default();
    for said in ["Delivery ID", "send_response", "sends nothing"] {
        assert!(
            description.contains(said),
            "{TOOL}'s description must say {said:?}: {description}"
        );
    }
}

/// The acknowledgement is a fact of the receiving session, so the tool needs
/// the session's runtime: without one it is reported unavailable, and a call
/// is refused with the same typed refusal as the other runtime-bound comms
/// tools, never as an unknown tool.
#[tokio::test]
async fn acknowledge_arrival_without_a_runtime_is_unavailable_and_refused_typed() {
    let ctx = runtime_less_context();

    assert!(
        requires_runtime_command_authority(TOOL),
        "{TOOL} must be a runtime-bound comms tool"
    );
    assert_eq!(
        comms_tool_unavailable_reason(&ctx, TOOL),
        Some(ToolUnavailableReason::RuntimeCommandAuthorityUnavailable),
    );

    let refusal = acknowledge(&ctx, "0d1b2f4e-0000-4000-8000-00000000c401")
        .await
        .expect_err("a session without a runtime cannot acknowledge an arrival");
    assert_eq!(refusal, runtime_command_authority_unavailable_message());
}

/// A session whose host attached no acknowledgement authority answers the
/// tool as unavailable, typed, and asks nothing of anyone. It never answers
/// that the id names no arrival: that would be a statement about the id.
#[tokio::test]
async fn acknowledge_arrival_without_an_attached_authority_is_unavailable_not_an_answer() {
    let runtime = CountingRuntime::new();
    let ctx = context_with(&runtime, None);

    assert_eq!(
        comms_tool_unavailable_reason(&ctx, TOOL),
        Some(ToolUnavailableReason::RuntimeCommandAuthorityUnavailable),
    );
    // The runtime-bound send tools stay available on the same context.
    assert_eq!(comms_tool_unavailable_reason(&ctx, "send_request"), None);

    let refusal = acknowledge(&ctx, "0d1b2f4e-0000-4000-8000-00000000c402")
        .await
        .expect_err("no authority attached: the tool is unavailable");
    assert_eq!(refusal, runtime_command_authority_unavailable_message());
    assert_eq!(runtime.sends(), 0);
}

/// Each answer of the session is reported typed, with the id as the agent
/// wrote it and, where the session recorded one, the time. No answer carries
/// the arrival's content or its sender; a second acknowledgement reports the
/// first time; nothing is sent to anyone.
#[tokio::test]
async fn acknowledge_arrival_reports_each_answer_typed_without_content_and_sends_nothing() {
    const TOLD: &str = "0d1b2f4e-0000-4000-8000-00000000c403";
    const TOLD_BEFORE: &str = "0d1b2f4e-0000-4000-8000-00000000c404";
    const QUEUED: &str = "0d1b2f4e-0000-4000-8000-00000000c405";
    // An operator's notice is shown with its input id, which is not a
    // delivery's UUID: the tool passes any id on as written.
    const NOTICE: &str = "input:operator-notice-7";
    let first_time = AcknowledgedAt::new("2026-11-30T15:04:05Z");
    let acknowledger = ScriptedAcknowledger::new(vec![
        (
            TOLD,
            Ok(ArrivalAcknowledgement::Acknowledged {
                at: AcknowledgedAt::new("2026-11-30T15:10:00Z"),
            }),
        ),
        (
            TOLD_BEFORE,
            Ok(ArrivalAcknowledgement::AlreadyAcknowledged {
                at: first_time.clone(),
            }),
        ),
        (QUEUED, Ok(ArrivalAcknowledgement::NotTold)),
        (
            NOTICE,
            Ok(ArrivalAcknowledgement::Acknowledged {
                at: AcknowledgedAt::new("2026-11-30T15:11:00Z"),
            }),
        ),
    ]);
    let runtime = CountingRuntime::new();
    let ctx = context_with(&runtime, Some(&acknowledger));

    assert_eq!(comms_tool_unavailable_reason(&ctx, TOOL), None);

    assert_eq!(
        acknowledge(&ctx, TOLD).await,
        Ok(json!({
            "kind": "arrival_acknowledged",
            "delivery_id": TOLD,
            "acknowledged_at": "2026-11-30T15:10:00Z",
        }))
    );
    assert_eq!(
        acknowledge(&ctx, TOLD_BEFORE).await,
        Ok(json!({
            "kind": "arrival_already_acknowledged",
            "delivery_id": TOLD_BEFORE,
            "acknowledged_at": first_time.as_str(),
        }))
    );
    assert_eq!(
        acknowledge(&ctx, QUEUED).await,
        Ok(json!({ "kind": "arrival_not_told", "delivery_id": QUEUED }))
    );
    assert_eq!(
        acknowledge(&ctx, NOTICE).await,
        Ok(json!({
            "kind": "arrival_acknowledged",
            "delivery_id": NOTICE,
            "acknowledged_at": "2026-11-30T15:11:00Z",
        }))
    );

    assert_eq!(
        acknowledger.asked(),
        vec![TOLD, TOLD_BEFORE, QUEUED, NOTICE],
        "the session is asked once per call, with the id as written"
    );
    assert_eq!(runtime.sends(), 0, "an acknowledgement sends nothing");
}

/// When the session answers that an id names no arrival it can acknowledge,
/// the tool reports that as an answer, not a refusal, made of the id alone:
/// the kind and the id as written, and nothing else. Why the id names
/// nothing is the session's knowledge and the tool is never told, so it has
/// nothing to add. That the session gives this one answer for an id nobody
/// holds, another session's id and a request's id is the session's own to
/// show, on real sessions; this row shows only the tool's rendering.
#[tokio::test]
async fn acknowledge_arrival_reports_the_sessions_no_such_arrival_answer_with_the_id_and_nothing_else()
 {
    const ID: &str = "0d1b2f4e-0000-4000-8000-00000000c406";
    let acknowledger =
        ScriptedAcknowledger::new(vec![(ID, Ok(ArrivalAcknowledgement::NoSuchArrival))]);
    let runtime = CountingRuntime::new();
    let ctx = context_with(&runtime, Some(&acknowledger));

    let answer = acknowledge(&ctx, ID)
        .await
        .expect("an id that names no arrival is an answer, not a refusal");
    assert_eq!(keys(&answer), vec!["delivery_id", "kind"]);
    assert_eq!(
        answer,
        json!({ "kind": "no_acknowledgeable_arrival", "delivery_id": ID })
    );
    assert_eq!(acknowledger.asked(), vec![ID]);
    assert_eq!(runtime.sends(), 0);
}

/// An arrival whose record has left the session's live state without an
/// acknowledgement can no longer be acknowledged: the session says so, and
/// the tool reports it typed, as an answer and not a refusal, with nothing
/// but the id.
#[tokio::test]
async fn acknowledge_arrival_reports_a_closed_arrival_typed_and_sends_nothing() {
    const ENDED: &str = "0d1b2f4e-0000-4000-8000-00000000c408";
    let acknowledger = ScriptedAcknowledger::new(vec![(ENDED, Ok(ArrivalAcknowledgement::Closed))]);
    let runtime = CountingRuntime::new();
    let ctx = context_with(&runtime, Some(&acknowledger));

    assert_eq!(
        acknowledge(&ctx, ENDED).await,
        Ok(json!({ "kind": "arrival_closed", "delivery_id": ENDED }))
    );
    assert_eq!(runtime.sends(), 0);

    let description = tools_list()
        .iter()
        .find(|tool| tool["name"].as_str() == Some(TOOL))
        .and_then(|tool| tool["description"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(
        description.contains("arrival_closed"),
        "{TOOL}'s description must name every answer: {description}"
    );
}

/// An id that names more than one arrival of the session (two senders chose
/// the same envelope id) is answered typed as ambiguous, with the id alone:
/// an answer, not a refusal, and distinct from the answer for an id that
/// names no arrival. The session is asked once and nothing is sent.
#[tokio::test]
async fn acknowledge_arrival_reports_an_id_shown_for_two_arrivals_as_ambiguous() {
    const SHARED: &str = "0d1b2f4e-0000-4000-8000-00000000c40b";
    const UNKNOWN: &str = "0d1b2f4e-0000-4000-8000-00000000c40c";
    let acknowledger =
        ScriptedAcknowledger::new(vec![(SHARED, Ok(ArrivalAcknowledgement::Ambiguous))]);
    let runtime = CountingRuntime::new();
    let ctx = context_with(&runtime, Some(&acknowledger));

    let ambiguous = acknowledge(&ctx, SHARED)
        .await
        .expect("an ambiguous id is an answer, not a refusal");
    assert_eq!(
        ambiguous,
        json!({ "kind": "arrival_ambiguous", "delivery_id": SHARED })
    );
    assert_eq!(keys(&ambiguous), vec!["delivery_id", "kind"]);

    let unknown = acknowledge(&ctx, UNKNOWN)
        .await
        .expect("an id that names no arrival is an answer");
    assert_eq!(unknown["kind"], "no_acknowledgeable_arrival");

    assert_eq!(acknowledger.asked(), vec![SHARED, UNKNOWN]);
    assert_eq!(runtime.sends(), 0);

    let description = tools_list()
        .iter()
        .find(|tool| tool["name"].as_str() == Some(TOOL))
        .and_then(|tool| tool["description"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(
        description.contains("arrival_ambiguous"),
        "{TOOL}'s description must name every answer: {description}"
    );
}

/// The call states the acknowledgement's own operation target, whatever id
/// it names: it is no delivery to a peer and no read of the peer directory.
/// Arguments that are not the tool's input name no target.
#[test]
fn acknowledge_arrival_states_its_own_operation_target() {
    let context = ToolDispatchContext::default();
    for id in ["0d1b2f4e-0000-4000-8000-00000000c409", "input:notice-9"] {
        assert_eq!(
            comms_tool_operation_target(TOOL, &json!({ ID_FIELD: id }), &context),
            Ok(ToolOperationTarget::PeerArrivalAcknowledge)
        );
    }
    for arguments in [json!({}), json!({ ID_FIELD: "x", "peer_id": "y" })] {
        assert!(
            comms_tool_operation_target(TOOL, &arguments, &context).is_err(),
            "{arguments} names no acknowledgement"
        );
    }
}

/// The id is required and is not empty, and a session that could not answer
/// at all is a typed failure of the call, never an acknowledgement: the
/// agent reads the failure's code, one of a closed set, and no free text.
#[tokio::test]
async fn acknowledge_arrival_refuses_a_missing_id_and_reports_a_session_that_cannot_answer() {
    const NOT_READY: &str = "0d1b2f4e-0000-4000-8000-00000000c407";
    const NOT_WRITTEN: &str = "0d1b2f4e-0000-4000-8000-00000000c40a";
    let acknowledger = ScriptedAcknowledger::new(vec![
        (NOT_READY, Err(ArrivalAcknowledgeFailure::SessionNotReady)),
        (NOT_WRITTEN, Err(ArrivalAcknowledgeFailure::RecordFailed)),
    ]);
    let runtime = CountingRuntime::new();
    let ctx = context_with(&runtime, Some(&acknowledger));

    for arguments in [
        json!({}),
        json!({ ID_FIELD: "" }),
        json!({ ID_FIELD: "  " }),
        json!({ ID_FIELD: NOT_READY, "body": "not an acknowledgement's business" }),
    ] {
        let refusal = handle_tools_call(&ctx, TOOL, &arguments)
            .await
            .expect_err("malformed arguments are refused");
        assert!(
            refusal.starts_with("Invalid arguments"),
            "{arguments}: {refusal}"
        );
    }
    assert!(
        acknowledger.asked().is_empty(),
        "malformed arguments ask nothing"
    );

    for (id, expected) in [
        (NOT_READY, "acknowledgement_failed: session_not_ready"),
        (NOT_WRITTEN, "acknowledgement_failed: record_failed"),
    ] {
        let failure = acknowledge(&ctx, id)
            .await
            .expect_err("a session that cannot answer fails the call");
        assert_eq!(failure, expected);
    }
    assert_eq!(runtime.sends(), 0);
}
