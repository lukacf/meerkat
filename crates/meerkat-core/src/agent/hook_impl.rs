//! Hook integration helpers for agent lifecycle and loop points.

use crate::agent::{Agent, AgentLlmClient, AgentSessionStore, AgentToolDispatcher};
use crate::error::AgentError;
use crate::event::AgentEvent;
use crate::hooks::{
    HookBackgroundObservation, HookBackgroundResult, HookBackgroundSkip, HookDecision,
    HookEngineError, HookExecutionReport, HookFailureReason, HookInvocation,
    background_feedback_reason,
};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use tokio::sync::mpsc;

/// A mandatory model-request prerequisite that did not pass: an entered
/// Guardrail denial or a mandatory launch refused by confinement. Every other
/// hook failure is infrastructure and keeps its existing path.
pub(super) struct MandatoryPrerequisiteFailure {
    pub(super) hook_id: crate::hooks::HookId,
    pub(super) cause: crate::authorization::MandatoryHookCause,
    /// The existing fail-closed error, used when no same-run feedback exists.
    pub(super) fatal: AgentError,
}

/// Split a model-request hook result into success, a mandatory prerequisite
/// failure, or an infrastructure error.
pub(super) fn classify_model_request_hooks(
    result: Result<HookExecutionReport, AgentError>,
    point: crate::hooks::HookPoint,
) -> Result<Option<MandatoryPrerequisiteFailure>, AgentError> {
    match result {
        Ok(report) => Ok(report.denial(point).map(|denial| {
            let fatal = AgentError::HookDenied {
                hook_id: denial.hook_id.clone(),
                point: denial.point,
                reason_code: denial.reason_code,
                message: denial.message,
                payload: denial.payload,
            };
            MandatoryPrerequisiteFailure {
                hook_id: denial.hook_id,
                cause: crate::authorization::MandatoryHookCause::Denied {
                    reason_code: denial.reason_code,
                },
                fatal,
            }
        })),
        Err(AgentError::HookLaunchRefused {
            hook_id,
            reason: HookFailureReason::ConfinementRefused { refusal },
        }) => Ok(Some(MandatoryPrerequisiteFailure {
            hook_id: hook_id.clone(),
            cause: crate::authorization::MandatoryHookCause::LaunchRefused { refusal },
            fatal: AgentError::HookLaunchRefused {
                hook_id,
                reason: HookFailureReason::ConfinementRefused { refusal },
            },
        })),
        Err(error) => Err(error),
    }
}

/// PostLlm effect facts: the response exists, so only its later local tool
/// dispatch and its conversation commit are withheld.
pub(super) fn withheld_after_response(
    local_tool_calls: usize,
    text_output_produced: bool,
    provider_native_tools: &[crate::types::ServerToolKind],
) -> crate::authorization::MandatoryHookWithheldEffect {
    let (listed, omitted) =
        crate::authorization::MandatoryHookProviderTool::bounded(provider_native_tools);
    crate::authorization::MandatoryHookWithheldEffect::LocalDispatchAndCommitWithheld {
        local_tool_calls: u64::try_from(local_tool_calls).unwrap_or(u64::MAX),
        text_output_produced,
        provider_native_tools: listed,
        provider_native_tools_total: u64::try_from(provider_native_tools.len()).unwrap_or(u64::MAX),
        provider_native_tools_omitted: omitted,
    }
}

/// The typed, bounded withholding facts shared by the protected audit record
/// and the audience notice.
pub(super) fn mandatory_hook_withholding(
    sequence: u64,
    point: crate::hooks::HookPoint,
    failure: &MandatoryPrerequisiteFailure,
    effect: crate::authorization::MandatoryHookWithheldEffect,
) -> crate::authorization::MandatoryHookWithholding {
    let fits = failure.hook_id.0.len() <= crate::authorization::MANDATORY_HOOK_ID_BYTES;
    crate::authorization::MandatoryHookWithholding {
        sequence,
        hook_id: fits.then(|| failure.hook_id.clone()),
        hook_id_omitted: !fits,
        point,
        cause: failure.cause,
        effect,
    }
}

/// Whether the withholding was staged in protected custody. `Unavailable`
/// is local to the withheld operation and never claims an audit record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProtectedRecord {
    Staged,
    Unavailable,
}

/// Bounded typed feedback for the retained controller, projected from the
/// same facts the protected record holds. It names the failed mandatory
/// prerequisite and exactly which effects were withheld; it never carries the
/// hook's free text, its payload or the rejected response body.
pub(super) fn mandatory_prerequisite_notice(
    invocation: &HookInvocation,
    withholding: &crate::authorization::MandatoryHookWithholding,
    record: ProtectedRecord,
) -> crate::types::Message {
    use crate::authorization::{MandatoryHookCause, MandatoryHookWithheldEffect};
    let (disposition, reason) = match withholding.cause {
        MandatoryHookCause::Denied { reason_code } => {
            ("denied", serde_json::json!({ "reason_code": reason_code }))
        }
        MandatoryHookCause::LaunchRefused { refusal } => (
            "launch_refused",
            serde_json::json!(HookFailureReason::ConfinementRefused { refusal }),
        ),
    };
    let (withheld, already_occurred, body) = match &withholding.effect {
        MandatoryHookWithheldEffect::RequestNotSent => (
            serde_json::json!({ "model_request": true }),
            serde_json::Value::Null,
            "A mandatory hook prerequisite for the next model request did not pass, so that request was not sent. Continue with permitted work; this notice grants no permission. Any oversized attribution fields were omitted.",
        ),
        MandatoryHookWithheldEffect::LocalDispatchAndCommitWithheld {
            local_tool_calls,
            text_output_produced,
            provider_native_tools,
            provider_native_tools_total,
            provider_native_tools_omitted,
        } => (
            serde_json::json!({ "local_tool_calls": local_tool_calls, "commit": true }),
            serde_json::json!({
                "model_response": true,
                "text_output": text_output_produced,
                "provider_native_tools": provider_native_tools
                    .iter()
                    .map(|entry| match &entry.tool {
                        Some(kind) => serde_json::to_value(kind).unwrap_or(serde_json::Value::Null),
                        None => serde_json::json!({
                            "kind": "provider_native",
                            "name": null,
                            "name_omitted": true,
                        }),
                    })
                    .collect::<Vec<_>>(),
                "provider_native_tools_total": provider_native_tools_total,
                "provider_native_tools_omitted": provider_native_tools_omitted,
            }),
            "A mandatory hook rejected the previous model response after it was produced. Its local tool calls were not dispatched and it was not committed to the conversation; output that already streamed and provider-native tools that already ran are not undone. Continue with permitted work; this notice grants no permission. Any oversized attribution fields were omitted.",
        ),
    };
    let payload = serde_json::json!({
        "attribution": {
            "session_id": invocation.session_id, "run_id": invocation.run_id,
            "turn_number": invocation.turn_number, "hook_id": withholding.hook_id,
            "point": withholding.point,
        },
        "requirement": "mandatory",
        "disposition": disposition,
        "reason": reason,
        "operation_sequence": withholding.sequence,
        "withheld": withheld,
        "already_occurred": already_occurred,
        "attribution_truncated": withholding.hook_id_omitted,
        "protected_record": match record {
            ProtectedRecord::Staged => "staged",
            ProtectedRecord::Unavailable => "unavailable",
        },
    });
    let body = match record {
        ProtectedRecord::Staged => body.to_owned(),
        ProtectedRecord::Unavailable => {
            format!("{body} The protected audit record for this withholding could not be staged.")
        }
    };
    crate::types::Message::SystemNotice(crate::types::SystemNoticeMessage::with_block(
        crate::types::SystemNoticeKind::Generic,
        Some(body),
        crate::types::SystemNoticeBlock::RuntimeNotice {
            category: "mandatory_hook_prerequisite_failed".to_owned(),
            detail: Some(payload.to_string()),
            payload: Some(payload),
            content: Vec::new(),
        },
    ))
}

/// Call-local projections only. Concurrent pre-tool hooks return these to the
/// mutable caller; no event await can strand an already-returned notice.
pub(super) struct CollectedHookExecution {
    pub(super) result: Result<HookExecutionReport, AgentError>,
    pub(super) notices: Vec<crate::types::Message>,
    pub(super) events: Vec<AgentEvent>,
    /// The fault of a denial payload that was not carried
    /// ([`HookExecutionReport::withhold_unkept_denial_payload`]); `None`
    /// when the report's denial carries what its hook handed over.
    pub(super) denial_payload_not_carried: Option<crate::JsonEntryFault>,
}

impl CollectedHookExecution {
    pub(super) fn into_result(self) -> Result<HookExecutionReport, AgentError> {
        debug_assert!(self.notices.is_empty() && self.events.is_empty());
        self.result
    }
}

impl<C, T, S> Agent<C, T, S>
where
    C: AgentLlmClient + ?Sized + 'static,
    T: AgentToolDispatcher + ?Sized + 'static,
    S: AgentSessionStore + ?Sized + 'static,
{
    /// Transfer ready facts for this exact active scope. All model notices are
    /// appended before the first event await, so cancellation of event delivery
    /// cannot strand a destructively transferred completion between notices.
    /// This does not start a model call or claim durable/late delivery.
    pub(super) async fn transfer_background_hook_completions(
        &mut self,
        run_id: &crate::RunId,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        let Some(engine) = &self.hook_engine else {
            return;
        };
        let completions = self
            .post_commit_hooks
            .take_active_background_completions(engine, run_id, 32);
        let mut events = Vec::with_capacity(completions.len());
        for registered in completions {
            let completion = &registered.completion;
            let attribution = &completion.attribution;
            let event = match &completion.result {
                HookBackgroundResult::Completed(outcome) => match &outcome.failure_reason {
                    None => AgentEvent::HookCompleted {
                        hook_id: attribution.hook_id.clone(),
                        point: attribution.point,
                        duration_ms: outcome.duration_ms.unwrap_or(0),
                    },
                    Some(reason) => AgentEvent::HookFailed {
                        hook_id: attribution.hook_id.clone(),
                        point: attribution.point,
                        reason: background_feedback_reason(reason),
                    },
                },
                HookBackgroundResult::LaunchRefused(reason) => AgentEvent::HookLaunchRefused {
                    hook_id: attribution.hook_id.clone(),
                    point: attribution.point,
                    reason: background_feedback_reason(reason),
                    tool_use_id: attribution.tool_use_id.clone(),
                },
                HookBackgroundResult::Failed(reason) => AgentEvent::HookFailed {
                    hook_id: attribution.hook_id.clone(),
                    point: attribution.point,
                    reason: background_feedback_reason(reason),
                },
            };
            self.session.push(crate::types::Message::SystemNotice(
                registered.system_notice_record().notice,
            ));
            events.push(event);
        }
        for event in events {
            crate::event_tap::tap_emit(&self.event_tap, event_tx, event).await;
        }
    }

    pub(super) async fn execute_hooks(
        &mut self,
        invocation: HookInvocation,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) -> Result<HookExecutionReport, AgentError> {
        let mut collected = self.collect_hook_execution(invocation).await;
        self.append_collected_hook_notices(&mut collected);
        self.emit_collected_hook_events(&mut collected, event_tx)
            .await;
        collected.into_result()
    }

    /// Immutable execution preserves existing concurrent pre-tool dispatch.
    /// Projection is call-local and does not await event delivery.
    pub(super) async fn collect_hook_execution(
        &self,
        mut invocation: HookInvocation,
    ) -> CollectedHookExecution {
        if invocation.run_id.is_none() {
            invocation.run_id = self.tool_dispatch_context.run_id().cloned();
        }
        self.collect_hook_execution_with_overrides(invocation, Some(&self.hook_run_overrides))
            .await
    }

    async fn collect_hook_execution_with_overrides(
        &self,
        invocation: HookInvocation,
        overrides: Option<&crate::config::HookRunOverrides>,
    ) -> CollectedHookExecution {
        collect_hook_execution_with_engine(self.hook_engine.as_ref(), invocation, overrides).await
    }

    pub(super) fn append_collected_hook_notices(&mut self, collected: &mut CollectedHookExecution) {
        for notice in collected.notices.drain(..) {
            self.session.push(notice);
        }
    }

    pub(super) async fn emit_collected_hook_events(
        &self,
        collected: &mut CollectedHookExecution,
        event_tx: Option<&mpsc::Sender<AgentEvent>>,
    ) {
        debug_assert!(
            collected.notices.is_empty(),
            "transfer notices before awaiting events"
        );
        for event in collected.events.drain(..) {
            crate::event_tap::tap_emit(&self.event_tap, event_tx, event).await;
        }
    }
}

pub(super) async fn collect_hook_execution_with_engine(
    hook_engine: Option<&std::sync::Arc<dyn crate::hooks::HookEngine>>,
    invocation: HookInvocation,
    overrides: Option<&crate::config::HookRunOverrides>,
) -> CollectedHookExecution {
    let mut collected = CollectedHookExecution {
        result: Ok(HookExecutionReport::empty()),
        notices: Vec::new(),
        events: Vec::new(),
        denial_payload_not_carried: None,
    };
    let Some(hook_engine) = hook_engine else {
        return collected;
    };
    // This is the one place that takes a hook engine's report, for every
    // engine and every point. A denial's payload that a store could not
    // read back is dropped from the report here, in front of the events
    // projected from it and of every caller that acts on it.
    collected.result = match hook_engine.execute(invocation.clone(), overrides).await {
        Ok(mut report) => {
            collected.denial_payload_not_carried =
                withhold_unkept_denial_payload(&invocation, &mut report);
            project_hook_report(
                &invocation,
                &report,
                &mut collected.notices,
                &mut collected.events,
            );
            Ok(report)
        }
        Err(mut error) => loop {
            match error {
                HookEngineError::WithReport {
                    mut report,
                    error: next,
                } => {
                    withhold_unkept_denial_payload(&invocation, &mut report);
                    project_hook_report(
                        &invocation,
                        &report,
                        &mut collected.notices,
                        &mut collected.events,
                    );
                    error = *next;
                }
                error => {
                    project_hook_engine_error(&invocation, &error, &mut collected.events);
                    break Err(error.into_agent_error());
                }
            }
        },
    };
    collected
}

/// Take a hook engine's report as a store can keep it: a denial's payload
/// that a store could not read back is not carried
/// ([`HookExecutionReport::withhold_unkept_denial_payload`]). One warning
/// says so, with the hook, the point and the kind of fault, and with nothing
/// of the payload, not even its size: nothing of a refused value is written
/// out to be counted. Returns the fault of a payload that was not carried.
fn withhold_unkept_denial_payload(
    invocation: &HookInvocation,
    report: &mut HookExecutionReport,
) -> Option<crate::JsonEntryFault> {
    let fault = report.withhold_unkept_denial_payload()?;
    let hook_id = match &report.decision {
        Some(HookDecision::Deny { hook_id, .. }) => Some(hook_id.0.as_str()),
        Some(HookDecision::Allow) | None => None,
    };
    tracing::warn!(
        hook_id,
        point = ?invocation.point,
        reason = %fault,
        "a hook's denial handed over a payload that cannot be kept; the denial stands and \
         its payload is not carried"
    );
    Some(fault)
}

/// What stands in the place of a denial's payload in the feedback a model is
/// given for the refused call, when the payload was not carried: one fixed
/// sentence that says so and names the fault, and nothing of the payload.
pub(super) fn denial_payload_not_carried(fault: crate::JsonEntryFault) -> serde_json::Value {
    serde_json::Value::String(format!(
        "The hook's payload was not carried: it uses {fault}."
    ))
}

fn project_hook_report(
    invocation: &HookInvocation,
    report: &HookExecutionReport,
    notices: &mut Vec<crate::types::Message>,
    events: &mut Vec<AgentEvent>,
) {
    for skipped in &report.background_skips {
        notices.push(background_scheduling_notice(invocation, skipped));
    }
    // Background scheduling is absent from `started`. Its completion may
    // later establish entry, but scheduling pressure never does.
    for hook_id in &report.started {
        events.push(AgentEvent::HookStarted {
            hook_id: hook_id.clone(),
            point: invocation.point,
        });
    }
    for outcome in &report.outcomes {
        events.push(match &outcome.failure_reason {
            Some(reason) => AgentEvent::HookFailed {
                hook_id: outcome.hook_id.clone(),
                point: outcome.point,
                reason: reason.clone(),
            },
            None => AgentEvent::HookCompleted {
                hook_id: outcome.hook_id.clone(),
                point: outcome.point,
                duration_ms: outcome.duration_ms.unwrap_or(0),
            },
        });
    }
    for refusal in &report.launch_refusals {
        notices.push(foreground_observe_refusal_notice(invocation, refusal));
        events.push(AgentEvent::HookLaunchRefused {
            hook_id: refusal.hook_id.clone(),
            point: refusal.point,
            reason: HookFailureReason::ConfinementRefused {
                refusal: refusal.refusal,
            },
            tool_use_id: invocation
                .tool_call
                .as_ref()
                .map(|call| call.tool_use_id.clone())
                .or_else(|| {
                    invocation
                        .tool_result
                        .as_ref()
                        .map(|result| result.tool_use_id.clone())
                }),
        });
    }
    if let Some(HookDecision::Deny {
        hook_id,
        reason_code,
        message,
        payload,
    }) = &report.decision
    {
        events.push(AgentEvent::HookDenied {
            hook_id: hook_id.clone(),
            point: invocation.point,
            reason_code: *reason_code,
            message: message.clone(),
            payload: payload.clone(),
        });
    }
}

/// Project only the optional observer's typed no-entry fact. The command, its
/// arguments/environment, and hook decision payloads are not audience material.
/// Oversized variable identities are omitted rather than presented as prefixes.
fn foreground_observe_refusal_notice(
    invocation: &HookInvocation,
    refusal: &crate::hooks::HookLaunchRefusal,
) -> crate::types::Message {
    const ID_BYTES: usize = 1024;
    let hook_id = (refusal.hook_id.0.len() <= ID_BYTES).then_some(refusal.hook_id.0.as_str());
    let original_call = invocation
        .tool_call
        .as_ref()
        .map(|call| call.tool_use_id.as_str())
        .or_else(|| {
            invocation
                .tool_result
                .as_ref()
                .map(|result| result.tool_use_id.as_str())
        });
    let tool_use_id = original_call.filter(|id| id.len() <= ID_BYTES);
    let payload = serde_json::json!({
        "attribution": {
            "session_id": invocation.session_id, "run_id": invocation.run_id,
            "turn_number": invocation.turn_number, "hook_id": hook_id,
            "point": refusal.point, "tool_use_id": tool_use_id,
        },
        "disposition": "launch_refused",
        "reason": HookFailureReason::ConfinementRefused { refusal: refusal.refusal },
        "attribution_truncated": hook_id.is_none() || original_call != tool_use_id,
    });
    crate::types::Message::SystemNotice(crate::types::SystemNoticeMessage::with_block(
        crate::types::SystemNoticeKind::Generic,
        Some("An optional observation hook was refused before entry. Continue with permitted work; this notice grants no permission. Any oversized attribution fields were omitted.".to_owned()),
        crate::types::SystemNoticeBlock::RuntimeNotice {
            category: "foreground_hook_launch_refused".to_owned(),
            detail: Some(payload.to_string()),
            payload: Some(payload),
            content: Vec::new(),
        },
    ))
}

fn project_hook_engine_error(
    invocation: &HookInvocation,
    error: &HookEngineError,
    events: &mut Vec<AgentEvent>,
) {
    if let HookEngineError::LaunchRefused { hook_id, reason } = error {
        events.push(AgentEvent::HookLaunchRefused {
            hook_id: hook_id.clone(),
            point: invocation.point,
            reason: reason.clone(),
            tool_use_id: invocation
                .tool_call
                .as_ref()
                .map(|call| call.tool_use_id.clone())
                .or_else(|| {
                    invocation
                        .tool_result
                        .as_ref()
                        .map(|result| result.tool_use_id.clone())
                }),
        });
        return;
    }
    if let Some(hook_id) = error.hook_id() {
        // Preserve the existing foreground error classification/observations.
        events.push(AgentEvent::HookStarted {
            hook_id: hook_id.clone(),
            point: invocation.point,
        });
        events.push(AgentEvent::HookFailed {
            hook_id: hook_id.clone(),
            point: invocation.point,
            reason: HookFailureReason::from_engine_error(error),
        });
    }
}

/// Each variable identity is bounded independently for audience projection. An
/// oversized identity is omitted explicitly, never replaced with an exact-looking
/// prefix. This does not change the engine's original typed scheduling report.
fn background_scheduling_notice(
    invocation: &HookInvocation,
    skipped: &HookBackgroundSkip,
) -> crate::types::Message {
    const ID_BYTES: usize = 1024;
    let hook_id = (skipped.hook_id.0.len() <= ID_BYTES).then_some(skipped.hook_id.0.as_str());
    let original_call = invocation
        .tool_call
        .as_ref()
        .map(|call| call.tool_use_id.as_str())
        .or_else(|| {
            invocation
                .tool_result
                .as_ref()
                .map(|result| result.tool_use_id.as_str())
        });
    let tool_use_id = original_call.filter(|id| id.len() <= ID_BYTES);
    let oversized_observation = matches!(invocation.observation.as_ref(),
        Some(crate::hooks::HookObservation::PeerIngressCommitted(value))
            if value.request_id.as_ref().is_some_and(|id| id.len() > ID_BYTES));
    let observation = if oversized_observation {
        None
    } else {
        invocation
            .observation
            .as_ref()
            .map(HookBackgroundObservation::from_observation)
    };
    let attribution_truncated =
        hook_id.is_none() || original_call != tool_use_id || oversized_observation;
    let payload = serde_json::json!({
        "attribution": {
            "session_id": invocation.session_id, "run_id": invocation.run_id,
            "turn_number": invocation.turn_number, "hook_id": hook_id,
            "point": skipped.point, "tool_use_id": tool_use_id, "observation": observation,
        },
        "disposition": "not_scheduled", "reason": skipped.reason,
        "attribution_truncated": attribution_truncated,
    });
    crate::types::Message::SystemNotice(crate::types::SystemNoticeMessage::with_block(
        crate::types::SystemNoticeKind::Generic,
        Some("A background observation hook was not scheduled. No hook target entry is claimed. Continue with permitted work; any oversized attribution fields were explicitly omitted.".to_owned()),
        crate::types::SystemNoticeBlock::RuntimeNotice {
            category: "background_hook_not_scheduled".to_owned(),
            detail: Some(payload.to_string()), payload: Some(payload),
            content: Vec::new(),
        },
    ))
}

#[cfg(test)]
mod background_notice_tests {
    use super::*;

    #[test]
    fn foreground_refusal_notice_omits_oversized_ids_and_preserves_typed_reason()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut invocation =
            HookInvocation::new(crate::HookPoint::PreToolExecution, crate::SessionId::new());
        invocation.run_id = Some(crate::RunId::new());
        invocation.turn_number = Some(7);
        invocation.tool_call = Some(crate::HookToolCall {
            tool_use_id: "private-long-call".repeat(1024),
            name: "private-tool-name".to_owned(),
            args: crate::event::ToolCallArguments::empty(),
            provenance: None,
        });
        let refusal = crate::hooks::HookLaunchRefusal {
            hook_id: crate::HookId::new("private-long-hook".repeat(1024)),
            point: invocation.point,
            refusal: crate::confinement::ConfinementRefusal::BackendUnavailable,
        };
        let crate::types::Message::SystemNotice(notice) =
            foreground_observe_refusal_notice(&invocation, &refusal)
        else {
            return Err("expected runtime notice".into());
        };
        let crate::types::SystemNoticeBlock::RuntimeNotice {
            category,
            payload: Some(payload),
            ..
        } = &notice.blocks[0]
        else {
            return Err("expected bounded structured metadata".into());
        };
        assert_eq!(category, "foreground_hook_launch_refused");
        assert_eq!(
            payload,
            &serde_json::json!({
                "attribution": {
                    "session_id": invocation.session_id, "run_id": invocation.run_id,
                    "turn_number": 7, "hook_id": null,
                    "point": invocation.point, "tool_use_id": null,
                },
                "disposition": "launch_refused",
                "reason": HookFailureReason::ConfinementRefused { refusal: refusal.refusal },
                "attribution_truncated": true,
            })
        );
        let detail = notice.blocks[0].model_projection_text();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&detail)?,
            *payload
        );
        let text = notice.model_projection_text();
        assert!(text.contains(&detail));
        assert!(text.len() < 4096);
        assert!(!text.contains("private-long-call"));
        assert!(!text.contains("private-long-hook"));
        assert!(!text.contains("private-tool-name"));
        Ok(())
    }

    #[test]
    fn scheduling_notice_bounds_oversized_identity_without_losing_original_run()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut invocation =
            HookInvocation::new(crate::HookPoint::PreToolExecution, crate::SessionId::new());
        invocation.run_id = Some(crate::RunId::new());
        invocation.tool_call = Some(crate::HookToolCall {
            tool_use_id: "exact-call".to_owned(),
            name: "private-tool-name".to_owned(),
            args: crate::event::ToolCallArguments::empty(),
            provenance: None,
        });
        let skipped = HookBackgroundSkip {
            hook_id: crate::HookId::new("private-oversized-canary".repeat(1024)),
            point: invocation.point,
            reason: crate::hooks::HookBackgroundSkipReason::AttributionTooLarge,
        };
        let crate::types::Message::SystemNotice(notice) =
            background_scheduling_notice(&invocation, &skipped)
        else {
            return Err("expected runtime notice".into());
        };
        let crate::types::SystemNoticeBlock::RuntimeNotice {
            payload: Some(payload),
            ..
        } = &notice.blocks[0]
        else {
            return Err("expected bounded structured metadata".into());
        };
        assert_eq!(
            payload["attribution"]["run_id"],
            serde_json::to_value(&invocation.run_id)?
        );
        assert_eq!(payload["attribution"]["tool_use_id"], "exact-call");
        assert!(payload["attribution"]["hook_id"].is_null());
        assert_eq!(payload["attribution_truncated"], true);
        assert_eq!(payload["disposition"], "not_scheduled");
        assert_eq!(payload["reason"], "attribution_too_large");
        let projection = notice.blocks[0].model_projection_text();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&projection)?,
            *payload
        );
        assert!(projection.len() < 4096);
        assert!(!projection.contains("private-oversized-canary"));
        assert!(!projection.contains("private-tool-name"));
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod denial_payload_tests {
    use super::*;
    use crate::hooks::{HookEngine, HookId, HookOutcome, HookPoint, HookReasonCode};
    use serde_json::{Value, json};

    /// The JSON layer's own key for raw values.
    const TOKEN: &str = "$serde_json::private::RawValue";

    /// An engine whose one hook denies with the payload it was built with.
    /// With `behind_an_error` its report travels with the error of a later
    /// hook, as an engine hands over the facts it had when one failed.
    struct DenyingEngine {
        payload: Option<Value>,
        behind_an_error: bool,
    }

    #[async_trait::async_trait]
    impl HookEngine for DenyingEngine {
        fn mandatory_topology(
            &self,
            _overrides: Option<&crate::config::HookRunOverrides>,
        ) -> Result<crate::hooks::HookMandatoryTopology, HookEngineError> {
            Ok(crate::hooks::HookMandatoryTopology::none())
        }

        async fn execute(
            &self,
            invocation: HookInvocation,
            _overrides: Option<&crate::config::HookRunOverrides>,
        ) -> Result<HookExecutionReport, HookEngineError> {
            let decision = Some(HookDecision::deny(
                HookId::new("guard"),
                HookReasonCode::PolicyViolation,
                "blocked by the guard",
                self.payload.clone(),
            ));
            let report = HookExecutionReport {
                started: vec![HookId::new("guard")],
                outcomes: vec![HookOutcome {
                    hook_id: HookId::new("guard"),
                    point: invocation.point,
                    priority: 1,
                    registration_index: 0,
                    decision: decision.clone(),
                    failure_reason: None,
                    duration_ms: Some(0),
                }],
                launch_refusals: Vec::new(),
                background_skips: Vec::new(),
                decision,
            };
            if self.behind_an_error {
                Err(HookEngineError::WithReport {
                    report: Box::new(report),
                    error: Box::new(HookEngineError::ExecutionFailed {
                        hook_id: HookId::new("later"),
                        reason: "a later hook failed".to_owned(),
                    }),
                })
            } else {
                Ok(report)
            }
        }
    }

    /// A value whose arrays nest `depth` deep.
    fn nested(depth: usize) -> Value {
        let mut value = json!("private-notes");
        for _ in 0..depth {
            value = Value::Array(vec![value]);
        }
        value
    }

    /// What core takes from the engine for one denial in front of a tool
    /// call.
    async fn collect(payload: Option<Value>, behind_an_error: bool) -> CollectedHookExecution {
        let engine: std::sync::Arc<dyn HookEngine> = std::sync::Arc::new(DenyingEngine {
            payload,
            behind_an_error,
        });
        let invocation = HookInvocation::new(HookPoint::PreToolExecution, crate::SessionId::new());
        collect_hook_execution_with_engine(Some(&engine), invocation, None).await
    }

    /// The payload of every denied event a collection holds.
    fn denied_event_payloads(collected: &CollectedHookExecution) -> Vec<Option<Value>> {
        collected
            .events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::HookDenied { payload, .. } => Some(payload.clone()),
                _ => None,
            })
            .collect()
    }

    /// A denial's payload is a free value a hook hands over: an in-process
    /// hook as a value, a command hook and an HTTP hook as what their answer
    /// was read into. It travels in the event of the denial, which a store
    /// keeps. A payload a store could not read back (it uses a key the JSON
    /// layer reserves for itself, or nests deeper than a value is kept) is
    /// not carried: not in the denial the caller acts on, not in the event,
    /// not in the single outcomes of the report. The denial stands with its
    /// hook, its code and its message.
    #[tokio::test]
    async fn a_denial_payload_a_store_could_not_read_back_is_not_carried() {
        for (case, payload) in [
            (
                "the key beside another key",
                json!({ "path": "private-notes", TOKEN: "{}" }),
            ),
            (
                "the key alone over a string of JSON text",
                json!({ TOKEN: "{\"approved\":\"private-notes\"}" }),
            ),
            (
                "the key at depth",
                json!([{ "rows": [{ "path": "private-notes", TOKEN: 1 }] }]),
            ),
            (
                "another key of the namespace",
                json!({ "path": "private-notes", "$serde_json::private::Other": 1 }),
            ),
            (
                "nested one level past the bound",
                nested(crate::MAX_JSON_NESTING + 1),
            ),
            ("nested 122 deep", nested(122)),
            ("nested 200 deep", nested(200)),
        ] {
            let collected = collect(Some(payload), false).await;
            let report = collected
                .result
                .as_ref()
                .unwrap_or_else(|error| panic!("{case}: the hooks ran: {error}"));
            let denial = report
                .denial(HookPoint::PreToolExecution)
                .unwrap_or_else(|| panic!("{case}: the denial stands"));
            assert_eq!(denial.hook_id, HookId::new("guard"), "{case}");
            assert_eq!(
                denial.reason_code,
                HookReasonCode::PolicyViolation,
                "{case}"
            );
            assert_eq!(denial.message, "blocked by the guard", "{case}");
            assert_eq!(
                denial.payload, None,
                "{case}: the denial carries no payload"
            );
            assert_eq!(
                denied_event_payloads(&collected),
                vec![None],
                "{case}: the one denied event carries no payload"
            );
            for outcome in &report.outcomes {
                assert!(
                    matches!(
                        &outcome.decision,
                        Some(HookDecision::Deny { payload: None, .. })
                    ),
                    "{case}: the single outcome carries no payload"
                );
            }
            for event in &collected.events {
                let written = serde_json::to_string(event)
                    .unwrap_or_else(|error| panic!("{case}: an event is written: {error}"));
                assert!(
                    !written.contains("private-notes") && !written.contains("$serde_json"),
                    "{case}: no event holds anything of the payload: {written}"
                );
                let _: AgentEvent = serde_json::from_str(&written)
                    .unwrap_or_else(|error| panic!("{case}: an event reads back: {error}"));
            }
        }
    }

    /// A payload a store reads back is carried as the hook handed it over:
    /// any JSON value nested no deeper than the bound, keys that only
    /// resemble the reserved namespace included. No payload stays none.
    #[tokio::test]
    async fn a_denial_payload_within_the_bound_is_carried_as_it_was_handed_over() {
        for (case, payload) in [
            (
                "an object",
                json!({ "reason": "quota", "limits": [1, 2, { "unit": "day" }] }),
            ),
            (
                "keys that only resemble the namespace",
                json!({
                    "$serde_json": 1,
                    "$SERDE_JSON::PRIVATE::RawValue": 2,
                    "text": "$serde_json::private::RawValue"
                }),
            ),
            ("nested to the bound", nested(crate::MAX_JSON_NESTING)),
            ("a null", Value::Null),
        ] {
            let collected = collect(Some(payload.clone()), false).await;
            let report = collected
                .result
                .as_ref()
                .unwrap_or_else(|error| panic!("{case}: the hooks ran: {error}"));
            let denial = report
                .denial(HookPoint::PreToolExecution)
                .unwrap_or_else(|| panic!("{case}: the denial stands"));
            assert_eq!(denial.payload.as_ref(), Some(&payload), "{case}");
            assert_eq!(
                denied_event_payloads(&collected),
                vec![Some(payload)],
                "{case}"
            );
        }

        let collected = collect(None, false).await;
        assert_eq!(denied_event_payloads(&collected), vec![None], "no payload");
    }

    /// A report that travels with a later hook's error is taken at the same
    /// place and held to the same rule: the event of its denial carries no
    /// payload a store could not read back, and carries one that it can.
    #[tokio::test]
    async fn a_denial_payload_is_held_to_the_rule_in_a_report_that_travels_with_an_error() {
        let collected = collect(Some(json!({ "path": "private-notes", TOKEN: "{}" })), true).await;
        assert!(
            matches!(
                &collected.result,
                Err(AgentError::HookExecutionFailed { .. })
            ),
            "the later hook's error is the result"
        );
        assert_eq!(denied_event_payloads(&collected), vec![None]);

        let kept = json!({ "reason": "quota" });
        let collected = collect(Some(kept.clone()), true).await;
        assert_eq!(denied_event_payloads(&collected), vec![Some(kept)]);
    }
}
