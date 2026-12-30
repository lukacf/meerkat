//! Wire run result type.

use serde::{Deserialize, Serialize};

use super::WireUsage;
use meerkat_core::skills::SkillKey;
use meerkat_core::{
    ExtractionError, RunResult, SchemaWarning, SessionId, SkillResolutionFailureReason,
    TurnTerminalCauseKind,
};

/// Typed tool-error classification carried on the wire.
///
/// Added in Wave B (V7). The classification is distinct from `NotFound` so
/// that policy-denied tool calls surface as `AccessDenied` end-to-end —
/// SDK clients, REST handlers, and RPC callers can map `AccessDenied` to
/// HTTP 403 and `NotFound` to HTTP 404 without sniffing message strings.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[allow(dead_code)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireToolErrorClass {
    NotFound,
    AccessDenied,
    InvalidArguments,
    Timeout,
    Internal,
}

impl WireToolErrorClass {
    /// Stable wire string used across REST/RPC error payloads.
    #[allow(dead_code)]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::AccessDenied => "access_denied",
            Self::InvalidArguments => "invalid_arguments",
            Self::Timeout => "timeout",
            Self::Internal => "internal",
        }
    }
}

impl From<&meerkat_core::error::ToolError> for WireToolErrorClass {
    fn from(value: &meerkat_core::error::ToolError) -> Self {
        use meerkat_core::error::ToolError;
        match value.primary_error() {
            ToolError::NotFound { .. } => Self::NotFound,
            ToolError::AccessDenied { .. } => Self::AccessDenied,
            ToolError::InvalidArguments { .. } => Self::InvalidArguments,
            ToolError::Timeout { .. } | ToolError::InactivityTimeout { .. } => Self::Timeout,
            _ => Self::Internal,
        }
    }
}

/// Canonical run result for wire protocol.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireRunResult {
    pub session_id: SessionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_ref: Option<String>,
    pub text: String,
    pub turns: u32,
    pub tool_calls: u32,
    /// Session-cumulative usage; see `RunResult::usage`.
    pub usage: WireUsage,
    /// Usage accrued by this run alone; see `RunResult::run_usage`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_usage: Option<WireUsage>,
    /// One row per provider request this run made, in order; see
    /// `RunResult::request_usage`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_usage: Vec<crate::wire::WireTurnUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_cause_kind: Option<TurnTerminalCauseKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extraction_error: Option<ExtractionError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_warnings: Option<Vec<SchemaWarning>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_diagnostics: Option<meerkat_core::skills::SkillRuntimeDiagnostics>,
    /// The provider-neutral `reasoning_effort` level the run's requests
    /// named and what the run sent; see `RunResult::reasoning_effort`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<meerkat_core::ReasoningEffortReport>,
}

impl From<RunResult> for WireRunResult {
    fn from(r: RunResult) -> Self {
        Self {
            session_id: r.session_id,
            session_ref: None,
            text: r.text,
            turns: r.turns,
            tool_calls: r.tool_calls,
            usage: r.usage.into(),
            run_usage: r.run_usage.map(Into::into),
            request_usage: r.request_usage.into_iter().map(Into::into).collect(),
            terminal_cause_kind: r.terminal_cause_kind,
            structured_output: r.structured_output,
            extraction_error: r.extraction_error,
            schema_warnings: r.schema_warnings,
            skill_diagnostics: r.skill_diagnostics,
            reasoning_effort: r.reasoning_effort,
        }
    }
}

/// A skill that a session's build asked for and left out: the skill and why.
///
/// These are the two members of the `skill_resolution_failed` event. A
/// caller that takes a turn's events reads the event; a caller that reads
/// only the answer reads this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireSkillResolutionFailure {
    /// The skill that was asked for, when the resolution had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_key: Option<SkillKey>,
    /// Why it did not resolve.
    pub reason: SkillResolutionFailureReason,
}

impl WireSkillResolutionFailure {
    /// The failure of `skill_key` for `reason`.
    pub fn new(skill_key: Option<SkillKey>, reason: SkillResolutionFailureReason) -> Self {
        Self { skill_key, reason }
    }
}

impl From<meerkat_core::SkillResolutionFailure> for WireSkillResolutionFailure {
    fn from(failure: meerkat_core::SkillResolutionFailure) -> Self {
        Self::new(failure.skill_key, failure.reason)
    }
}

/// What a session create or a turn answers: the run result and, beside it,
/// the skills the session's build left out.
///
/// The run result's members are this object's own members, so an answer
/// with nothing left out is the JSON of [`WireRunResult`] itself: the list
/// is written only when it holds something. It is written on the answers of
/// the first turn after a build, and only to a request that did not take
/// that turn's events, where the `skill_resolution_failed` event says the
/// same. Nothing of it is part of the run result or is stored with it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WireRunAnswer {
    /// The run result, member for member.
    #[serde(flatten)]
    pub result: WireRunResult,
    /// The skills the session's build asked for and left out. The run went
    /// on without them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_resolution_failures: Vec<WireSkillResolutionFailure>,
}

impl WireRunAnswer {
    /// The answer of `result` with the skills its session's build left out.
    pub fn new(
        result: WireRunResult,
        skill_resolution_failures: Vec<WireSkillResolutionFailure>,
    ) -> Self {
        Self {
            result,
            skill_resolution_failures,
        }
    }
}

impl From<WireRunResult> for WireRunAnswer {
    fn from(result: WireRunResult) -> Self {
        Self::new(result, Vec::new())
    }
}

/// A single external tool call the agent is blocked on while
/// [`WireCallbackPending`] is in effect.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WirePendingToolCall {
    /// Provider-issued tool-use identifier that the callback result must
    /// reference. This is a required top-level protocol field; it is never
    /// inferred from or injected into `args`.
    pub tool_use_id: String,
    /// Name of the external tool the agent is waiting on.
    pub tool_name: String,
    /// Raw arguments the agent passed to the tool.
    #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))]
    pub args: serde_json::Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settlement_failures: Vec<meerkat_core::ops::ToolDispatchSettlementFailure>,
    /// The call's dedupe key, present when an agent-loop round dispatched
    /// it. A resumed run that asks for the same call again asks with the
    /// same key, so the caller can recognize the repeat and deduplicate on
    /// all four fields. Absent for a call outside an agent-loop round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_key: Option<meerkat_core::ToolCallDedupeKey>,
}

/// Canonical typed contract for a turn that suspended on external tool
/// callbacks (`AgentError::CallbackPending`).
///
/// Pending state is a terminal-control fact, not a successful run: the agent
/// is parked awaiting tool results that the caller must supply before
/// resuming. Surfaces (CLI, MCP) serialize this contract instead of
/// hand-building a success-looking JSON envelope, so the `status` discriminant
/// and pending-tool list are schema-emitted and consistent across surfaces.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireCallbackPending {
    /// Stable discriminant for callers that route on a flat status string.
    /// Always serializes to `"pending_tool_call"`.
    pub status: WireCallbackPendingStatus,
    /// Session the pending turn belongs to.
    pub session_id: SessionId,
    /// Resolved external session reference, when the surface assigns one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_ref: Option<String>,
    /// Whether the session was created by the request that suspended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub session_created: bool,
    /// Whether the session can be resumed once tool results are supplied.
    pub resumable: bool,
    /// The external tool calls the agent is blocked on.
    pub pending_tool_calls: Vec<WirePendingToolCall>,
}

impl WireCallbackPending {
    /// Build a pending contract for the complete blocked callback set.
    pub fn many(
        session_id: SessionId,
        session_ref: Option<String>,
        session_created: bool,
        resumable: bool,
        pending_tool_calls: Vec<WirePendingToolCall>,
    ) -> Self {
        Self {
            status: WireCallbackPendingStatus::PendingToolCall,
            session_id,
            session_ref,
            session_created,
            resumable,
            pending_tool_calls,
        }
    }

    /// Build a pending contract for a single blocked tool call.
    #[allow(clippy::too_many_arguments)]
    pub fn single(
        session_id: SessionId,
        session_ref: Option<String>,
        session_created: bool,
        resumable: bool,
        tool_use_id: String,
        tool_name: String,
        args: serde_json::Value,
        dedupe_key: Option<meerkat_core::ToolCallDedupeKey>,
    ) -> Self {
        Self::many(
            session_id,
            session_ref,
            session_created,
            resumable,
            vec![WirePendingToolCall {
                tool_use_id,
                tool_name,
                args,
                settlement_failures: Vec::new(),
                dedupe_key,
            }],
        )
    }
}

/// Discriminant for [`WireCallbackPending`]. A dedicated enum so the wire
/// `status` field is a typed closed value rather than a free-form string.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireCallbackPendingStatus {
    PendingToolCall,
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::skills::{SkillRuntimeDiagnostics, SourceHealthSnapshot, SourceHealthState};

    #[test]
    fn wire_run_result_preserves_unhealthy_skill_diagnostics()
    -> Result<(), Box<dyn std::error::Error>> {
        let run = RunResult {
            reasoning_effort: None,
            text: "ok".to_string(),
            session_id: SessionId::new(),
            usage: Default::default(),
            turns: 1,
            tool_calls: 0,
            terminal_cause_kind: None,
            structured_output: None,
            extraction_error: None,
            schema_warnings: None,
            skill_diagnostics: Some(SkillRuntimeDiagnostics {
                source_health: SourceHealthSnapshot {
                    state: SourceHealthState::Unhealthy,
                    invalid_ratio: 0.8,
                    invalid_count: 8,
                    total_count: 10,
                    failure_streak: 10,
                    handshake_failed: true,
                },
                quarantined: vec![],
                collection_fault: None,
            }),
            run_usage: None,
            request_usage: Vec::new(),
        };

        let wire: WireRunResult = run.into();
        let state = wire
            .skill_diagnostics
            .as_ref()
            .map(|value| value.source_health.state);
        assert_eq!(state, Some(SourceHealthState::Unhealthy));

        let json = serde_json::to_value(&wire)?;
        assert_eq!(
            json["skill_diagnostics"]["source_health"]["state"],
            "unhealthy"
        );
        Ok(())
    }

    #[test]
    fn wire_pending_tool_call_requires_top_level_tool_use_id() -> Result<(), serde_json::Error> {
        let call = WirePendingToolCall {
            tool_use_id: "call-1".to_string(),
            tool_name: "external".to_string(),
            args: serde_json::json!({"question": "approve?"}),
            settlement_failures: Vec::new(),
            dedupe_key: None,
        };
        let json = serde_json::to_value(&call)?;
        assert_eq!(json["tool_use_id"], "call-1");
        assert!(json["args"].get("tool_use_id").is_none());

        let missing = serde_json::json!({
            "tool_name": "external",
            "args": {"question": "approve?"}
        });
        assert!(
            serde_json::from_value::<WirePendingToolCall>(missing).is_err(),
            "tool_use_id is a required wire field"
        );
        Ok(())
    }

    /// The wire pending call writes the call's dedupe key beside it when it
    /// has one and omits the field otherwise; a reader of a call without the
    /// field reads no key. (Unrun until the candidate's validation.)
    #[test]
    fn wire_pending_tool_call_carries_an_optional_dedupe_key() -> Result<(), serde_json::Error> {
        let arguments =
            serde_json::value::RawValue::from_string(r#"{"question":"approve?"}"#.to_string())?;
        let key = meerkat_core::ToolCallDedupeKey::new(
            meerkat_core::RunId::new(),
            1,
            "call-1",
            "external",
            &arguments,
        )?;
        let pending = |dedupe_key| {
            WireCallbackPending::single(
                SessionId::new(),
                None,
                false,
                true,
                "call-1".to_string(),
                "external".to_string(),
                serde_json::json!({"question": "approve?"}),
                dedupe_key,
            )
        };

        let keyed = serde_json::to_value(pending(Some(key.clone())))?;
        assert_eq!(
            keyed["pending_tool_calls"][0]["dedupe_key"],
            serde_json::to_value(&key)?
        );
        let unkeyed = serde_json::to_value(pending(None))?;
        assert!(unkeyed["pending_tool_calls"][0].get("dedupe_key").is_none());

        let read: WirePendingToolCall = serde_json::from_value(serde_json::json!({
            "tool_use_id": "call-1",
            "tool_name": "external",
            "args": {}
        }))?;
        assert_eq!(read.dedupe_key, None);
        let read: WirePendingToolCall = serde_json::from_value(serde_json::json!({
            "tool_use_id": "call-1",
            "tool_name": "external",
            "args": {},
            "dedupe_key": serde_json::to_value(&key)?
        }))?;
        assert_eq!(read.dedupe_key, Some(key));
        Ok(())
    }

    #[cfg(feature = "schema")]
    #[test]
    fn wire_pending_tool_call_schema_requires_tool_use_id() -> Result<(), serde_json::Error> {
        let schema = serde_json::to_value(schemars::schema_for!(WirePendingToolCall))?;
        assert!(
            schema["required"]
                .as_array()
                .is_some_and(|required| required.iter().any(|field| field == "tool_use_id"))
        );
        Ok(())
    }

    #[test]
    fn wire_classification_preserves_decorated_primary_error() {
        let error = meerkat_core::ToolError::access_denied("tool").with_settlement_failures(vec![
            meerkat_core::ToolDispatchSettlementFailure {
                admission_source: meerkat_core::ToolDispatchAdmissionSource::ConfiguredGate,
                effect_kind: meerkat_core::LiveBridgeEffectKind::ToolDispatch,
                physical_outcome: meerkat_core::LiveBridgeEffectOutcome::Failed,
                failure_kind: meerkat_core::ToolDispatchTerminalErrorKind::Unavailable,
            },
        ]);
        assert_eq!(
            WireToolErrorClass::from(&error),
            WireToolErrorClass::AccessDenied
        );
    }

    /// A run result with the optional members a run can report.
    fn run_result(detailed: bool) -> RunResult {
        RunResult {
            reasoning_effort: None,
            text: "ok".to_string(),
            session_id: SessionId::new(),
            usage: Default::default(),
            turns: 1,
            tool_calls: 0,
            terminal_cause_kind: None,
            structured_output: detailed.then(|| serde_json::json!({ "answer": 42 })),
            extraction_error: None,
            schema_warnings: None,
            skill_diagnostics: detailed.then(|| SkillRuntimeDiagnostics {
                source_health: SourceHealthSnapshot {
                    state: SourceHealthState::Healthy,
                    invalid_ratio: 0.0,
                    invalid_count: 0,
                    total_count: 2,
                    failure_streak: 0,
                    handshake_failed: false,
                },
                quarantined: vec![],
                collection_fault: None,
            }),
            run_usage: detailed.then(Default::default),
            request_usage: Vec::new(),
        }
    }

    #[allow(clippy::expect_used)]
    fn skill(name: &str) -> SkillKey {
        SkillKey::builtin(meerkat_core::skills::SkillName::parse(name).expect("a skill name"))
    }

    /// An answer with no skill left out is the JSON of the run result, byte
    /// for byte: a caller that decodes a run result decodes every answer it
    /// was sent before, and reads the same members.
    #[test]
    fn a_run_answer_with_nothing_left_out_is_the_run_results_own_json()
    -> Result<(), serde_json::Error> {
        for detailed in [false, true] {
            let mut result: WireRunResult = run_result(detailed).into();
            result.session_ref = detailed.then(|| "realm:session".to_string());
            let answer = WireRunAnswer::from(result.clone());
            assert_eq!(
                serde_json::to_string(&answer)?,
                serde_json::to_string(&result)?,
                "detailed: {detailed}"
            );
            assert!(
                serde_json::to_value(&answer)?
                    .get("skill_resolution_failures")
                    .is_none()
            );
        }
        Ok(())
    }

    /// An answer names each skill its session's build left out in one
    /// member beside the run result's own, with the key and the reason of
    /// the `skill_resolution_failed` event, and reads back what it wrote.
    #[test]
    fn a_run_answer_names_each_skill_left_out_beside_the_run_result()
    -> Result<(), serde_json::Error> {
        let result: WireRunResult = run_result(true).into();
        let missing = skill("field-notes");
        let failure = meerkat_core::SkillResolutionFailure::new(
            Some(missing.clone()),
            SkillResolutionFailureReason::NotFound {
                key: missing.clone(),
            },
        );
        let answer = WireRunAnswer::new(result.clone(), vec![failure.into()]);

        let json = serde_json::to_value(&answer)?;
        let mut expected = serde_json::to_value(&result)?;
        expected["skill_resolution_failures"] = serde_json::json!([{
            "skill_key": missing,
            "reason": { "reason_type": "not_found", "key": missing },
        }]);
        assert_eq!(json, expected, "one member is added and none is changed");

        let read: WireRunAnswer = serde_json::from_value(json)?;
        assert_eq!(
            read.skill_resolution_failures,
            answer.skill_resolution_failures
        );
        assert_eq!(
            serde_json::to_value(&read.result)?,
            serde_json::to_value(&result)?
        );
        Ok(())
    }

    /// An answer without the member, as every answer before the member
    /// existed, reads as an answer with no skill left out.
    #[test]
    fn a_run_answer_reads_an_answer_that_has_no_such_member() -> Result<(), serde_json::Error> {
        let result: WireRunResult = run_result(true).into();
        let read: WireRunAnswer = serde_json::from_value(serde_json::to_value(&result)?)?;
        assert!(read.skill_resolution_failures.is_empty());
        assert_eq!(
            serde_json::to_value(&read.result)?,
            serde_json::to_value(&result)?
        );
        Ok(())
    }
}
