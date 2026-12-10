//! A hook's denial with a payload, through the real agent loop.
//!
//! A hook that denies hands over a payload of its own: an in-process hook
//! as a value, a command hook and an HTTP hook as what their answer was
//! read into. The payload travels in the event of the denial, which a store
//! keeps, and, for a denial in front of a tool call, in the feedback the
//! model is given for the call. A payload that uses a key the JSON layer
//! reserves for itself is not read back as it was written, and one nested
//! near the depth the JSON layer reads is written into an event row that
//! cannot be read back.
//!
//! Such a payload is not carried: the event and the error of a run the
//! denial ends hold none, and the model's feedback holds one fixed sentence
//! in its place. The denial itself stands, and everything the run leaves is
//! written and read back.

use super::*;
use crate::hooks::{
    HookDecision, HookEngine, HookEngineError, HookExecutionReport, HookId, HookInvocation,
    HookMandatoryTopology, HookPoint, HookReasonCode,
};

const BOUND: usize = meerkat_core::MAX_JSON_NESTING;

/// A hook that denies at one point with a payload of its own.
struct DenyingHook {
    point: HookPoint,
    payload: serde_json::Value,
}

#[async_trait]
impl HookEngine for DenyingHook {
    fn mandatory_topology(
        &self,
        _overrides: Option<&crate::config::HookRunOverrides>,
    ) -> Result<HookMandatoryTopology, HookEngineError> {
        Ok(HookMandatoryTopology::none())
    }

    async fn execute(
        &self,
        invocation: HookInvocation,
        _overrides: Option<&crate::config::HookRunOverrides>,
    ) -> Result<HookExecutionReport, HookEngineError> {
        if invocation.point != self.point {
            return Ok(HookExecutionReport::empty());
        }
        Ok(HookExecutionReport {
            decision: Some(HookDecision::Deny {
                hook_id: HookId::new("review-deny"),
                reason_code: HookReasonCode::PolicyViolation,
                message: "denied".to_string(),
                payload: Some(self.payload.clone()),
            }),
            ..HookExecutionReport::empty()
        })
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

/// What of a run's leavings is not written and read back: each commit and
/// the session at the end, by the functions a store writes and reads a
/// session document with; every message alone; and every event, alone and
/// inside one more object, as a stored row holds it.
pub(super) fn unreadable_leavings(
    commits: &[(Session, RunCheckpointReceipt)],
    session: &Session,
    events: &[AgentEvent],
) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Row {
        #[allow(dead_code)]
        event: AgentEvent,
    }
    fn stored(what: String, session: &Session, faults: &mut Vec<String>) {
        match session.to_persisted_bytes() {
            Err(error) => faults.push(format!("{what} is not written: {error}")),
            Ok(bytes) => {
                if let Err(error) = Session::from_persisted_bytes(&bytes) {
                    faults.push(format!("{what} is written and does not read back: {error}"));
                }
            }
        }
    }

    let mut faults = Vec::new();
    for (index, (commit, _receipt)) in commits.iter().enumerate() {
        stored(format!("commit {index}"), commit, &mut faults);
    }
    stored("the session at the end".to_string(), session, &mut faults);
    for (index, message) in session.messages().iter().enumerate() {
        match serde_json::to_string(message) {
            Err(error) => faults.push(format!("message {index} is not written: {error}")),
            Ok(text) => {
                if let Err(error) = serde_json::from_str::<Message>(&text) {
                    faults.push(format!(
                        "message {index} is written and does not read back: {error}"
                    ));
                }
            }
        }
    }
    for event in events {
        let kind: String = format!("{event:?}").chars().take(28).collect();
        match serde_json::to_string(event) {
            Err(error) => faults.push(format!("event {kind} is not written: {error}")),
            Ok(text) => {
                if let Err(error) = serde_json::from_str::<AgentEvent>(&text) {
                    faults.push(format!(
                        "event {kind} is written and does not read back: {error}"
                    ));
                } else if let Err(error) =
                    serde_json::from_str::<Row>(&format!("{{\"event\":{text}}}"))
                {
                    faults.push(format!(
                        "event {kind} reads back alone and not inside a row: {error}"
                    ));
                }
            }
        }
    }
    faults
}

/// What a run leaves whose hook denied at `point` with `payload`: a round
/// of one call, then the model's answer.
struct Denied {
    outcome: Result<String, AgentError>,
    events: Vec<AgentEvent>,
    results: Vec<ToolResult>,
    faults: Vec<String>,
}

async fn run_denied_at(point: HookPoint, payload: serde_json::Value) -> Denied {
    let client = ScriptedClient::new(vec![
        Step::Tools(vec![("call-1", "probe", "{}")]),
        Step::Answer("done"),
    ]);
    let tools = RecordingTools::new(RecordingTools::probes(), None);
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
        .with_hook_engine(Arc::new(DenyingHook { point, payload }))
        .build_standalone(Arc::clone(&client), Arc::clone(&tools), Arc::new(NoopStore))
        .await;
    let (tx, mut rx) = mpsc::channel(1024);
    let outcome = agent
        .run_with_events("start".into(), tx)
        .await
        .map(|result| result.text);
    let events = drain(&mut rx);
    let faults = unreadable_leavings(&checkpointer.commits(), agent.session(), &events);
    Denied {
        outcome,
        events,
        results: tool_results(agent.session()),
        faults,
    }
}

/// The payload of every denied event of a run.
fn denied_event_payloads(events: &[AgentEvent]) -> Vec<Option<serde_json::Value>> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::HookDenied { payload, .. } => Some(payload.clone()),
            _ => None,
        })
        .collect()
}

/// What the fixed sentence in a payload's place says of a reserved key.
const NAMES_THE_KEY: &str = "a key that begins with `$serde_json::private::`";

/// What the fixed sentence in a payload's place says of the nesting.
fn names_the_bound() -> String {
    format!("arrays and objects nested more than {BOUND} deep")
}

/// A hook's denial in front of a tool call, whatever its payload holds:
/// everything the run leaves is written and read back (every commit, the
/// session at the end, every message, and every event, alone and inside one
/// more object as a stored row holds it), the call is refused and the run
/// goes on to its end. A payload within the bound is carried as it was
/// handed over, in the event and in the model's feedback. A payload with a
/// reserved key, or nested deeper than the bound, is carried in neither:
/// the event holds none, and the feedback holds a fixed sentence in its
/// place that names the fault and nothing of the payload.
#[tokio::test]
async fn a_pre_tool_denial_with_a_payload_leaves_nothing_a_store_cannot_read_back() {
    // Each case with what the sentence in the payload's place names: `None`
    // for a payload that is carried.
    let mut cases: Vec<(String, serde_json::Value, Option<String>)> = Vec::new();
    for depth in [BOUND, BOUND + 1, 120, 124, 125, 126, 200] {
        cases.push((
            format!("a payload nested {depth} deep"),
            arrays_nested(depth),
            (depth > BOUND).then(names_the_bound),
        ));
    }
    cases.push((
        "a payload with the key beside another key".to_string(),
        serde_json::json!({ "$serde_json::private::RawValue": 1, "zz": "private-notes" }),
        Some(NAMES_THE_KEY.to_string()),
    ));
    cases.push((
        "a payload with the key alone over JSON text".to_string(),
        serde_json::json!({ "$serde_json::private::RawValue": "{\"approved\":\"private-notes\"}" }),
        Some(NAMES_THE_KEY.to_string()),
    ));
    cases.push((
        "a payload whose keys only resemble the namespace".to_string(),
        serde_json::json!({
            "$serde_json": 1,
            "$SERDE_JSON::PRIVATE::RawValue": 2,
            "text": "$serde_json::private::RawValue"
        }),
        None,
    ));

    // First, of every case: is everything the run leaves written and read
    // back.
    let mut unreadable = Vec::new();
    for (case, payload, _) in &cases {
        let denied = run_denied_at(HookPoint::PreToolExecution, payload.clone()).await;
        if !denied.faults.is_empty() {
            unreadable.push(format!("{case}: {}", denied.faults.join(" ;; ")));
        }
    }
    assert!(
        unreadable.is_empty(),
        "everything a run leaves is written and read back, whatever the payload holds:\n{}",
        unreadable.join("\n")
    );

    for (case, payload, names) in cases {
        let denied = run_denied_at(HookPoint::PreToolExecution, payload.clone()).await;
        match &denied.outcome {
            Ok(text) => assert_eq!(text, "done", "{case}"),
            Err(error) => panic!("{case}: the denial refuses the call only: {error}"),
        }

        assert_eq!(denied.results.len(), 1, "{case}: {:?}", denied.results);
        let result = &denied.results[0];
        assert!(result.is_error, "{case}: the call is refused: {result:?}");
        let feedback: serde_json::Value =
            serde_json::from_str(&meerkat_core::types::text_content(&result.content))
                .unwrap_or_else(|error| panic!("{case}: the feedback is JSON: {error}"));
        assert_eq!(feedback["error"], "hook_denied", "{case}");
        assert_eq!(feedback["data"]["hook_id"], "review-deny", "{case}");
        assert_eq!(feedback["data"]["point"], "pre_tool_execution", "{case}");
        assert_eq!(
            feedback["data"]["reason_code"], "policy_violation",
            "{case}"
        );

        let Some(names) = names else {
            assert_eq!(
                denied_event_payloads(&denied.events),
                vec![Some(payload.clone())],
                "{case}: the event of the denial carries the payload"
            );
            assert_eq!(
                feedback["data"]["payload"], payload,
                "{case}: the model's feedback carries the payload"
            );
            continue;
        };
        assert_eq!(
            denied_event_payloads(&denied.events),
            vec![None],
            "{case}: the event of the denial carries no payload"
        );
        let in_its_place = feedback["data"]["payload"].as_str().unwrap_or_else(|| {
            panic!("{case}: a sentence stands in the payload's place: {feedback}")
        });
        assert!(
            in_its_place.contains("was not carried") && in_its_place.contains(&names),
            "{case}: the sentence says the payload was not carried and names the fault: \
             {in_its_place}"
        );
        assert!(
            !in_its_place.contains("private-notes") && !in_its_place.contains("RawValue"),
            "{case}: the sentence holds nothing of the payload: {in_its_place}"
        );
        for event in &denied.events {
            let written = serde_json::to_string(event)
                .unwrap_or_else(|error| panic!("{case}: an event is written: {error}"));
            assert!(
                !written.contains("private-notes") && !written.contains("RawValue"),
                "{case}: no event holds anything of the payload: {written}"
            );
        }
    }
}

/// A hook's denial of the model's response, whatever its payload holds:
/// everything the run leaves is written and read back, and no event of the
/// denial carries a payload a store could not read back. Where the denial
/// ends the run, the run's error carries none either.
#[tokio::test]
async fn a_denial_of_the_models_response_with_a_payload_leaves_nothing_a_store_cannot_read_back() {
    let mut cases: Vec<(String, serde_json::Value, bool)> = Vec::new();
    for depth in [BOUND, 120, 123, 124, 125, 200] {
        cases.push((
            format!("a payload nested {depth} deep"),
            arrays_nested(depth),
            depth <= BOUND,
        ));
    }
    cases.push((
        "a payload with the key beside another key".to_string(),
        serde_json::json!({ "$serde_json::private::RawValue": 1, "zz": "private-notes" }),
        false,
    ));

    // First, of every case: is everything the run leaves written and read
    // back.
    let mut unreadable = Vec::new();
    for (case, payload, _) in &cases {
        let denied = run_denied_at(HookPoint::PostLlmResponse, payload.clone()).await;
        if !denied.faults.is_empty() {
            unreadable.push(format!("{case}: {}", denied.faults.join(" ;; ")));
        }
    }
    assert!(
        unreadable.is_empty(),
        "everything a run leaves is written and read back, whatever the payload holds:\n{}",
        unreadable.join("\n")
    );

    for (case, payload, carried) in cases {
        let denied = run_denied_at(HookPoint::PostLlmResponse, payload.clone()).await;
        let payloads = denied_event_payloads(&denied.events);
        assert!(!payloads.is_empty(), "{case}: the denial has its event");
        for in_the_event in payloads {
            assert_eq!(
                in_the_event,
                carried.then(|| payload.clone()),
                "{case}: the event of the denial"
            );
        }
        if let Err(AgentError::HookDenied {
            payload: in_the_error,
            ..
        }) = &denied.outcome
        {
            assert_eq!(
                in_the_error,
                &carried.then(|| payload.clone()),
                "{case}: the error of the run the denial ends"
            );
        }
    }
}
