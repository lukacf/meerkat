#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Regression tests that pin wire type field names and shapes.
//!
//! Pattern: construct -> serde_json::to_value() -> assert field presence by string key
//! -> deserialize back -> assert roundtrip.
//!
//! These catch silent renames and accidental field removals.

#[cfg(feature = "schema")]
use meerkat_contracts::emit::emit_all_schemas;
use meerkat_contracts::{
    BridgeInterruptPayload, ContractVersion, CoreCreateParams, ErrorCode, KNOWN_AGENT_EVENT_TYPES,
    RealtimeImageChunk, RealtimeInputChunk, WireError, WireEvent, WireRunResult,
    WireSessionHistory, WireSessionInfo, WireSessionMessage, WireSessionSummary, WireUsage,
};
use meerkat_core::event::BackgroundJobTerminalStatus;
use meerkat_core::{
    AgentErrorClass, AgentEvent, AssistantImageEvent, AssistantImageId, BlobId, BlobRef,
    BudgetType, ContentBlock, ContentInput, HookFailureReason, HookId, HookPoint, HookReasonCode,
    InteractionFailureReason, MediaType, Message, ProviderImageMetadata, RevisedPromptDisposition,
    RunResult, SessionId, SkillResolutionFailureReason, StopReason, ToolCallArguments,
    ToolConfigChangeOperation, ToolConfigChangeStatus, ToolConfigChangedPayload,
    TranscriptRevisionBody, TranscriptRewriteCommit, TranscriptRewriteReason,
    TranscriptRewriteRecord, TranscriptRewriteSelection, Usage, UserMessage,
    transcript_messages_digest,
};

fn tool_args(value: serde_json::Value) -> ToolCallArguments {
    ToolCallArguments::from_value(value).expect("test tool args must be an object")
}

fn rewrite_record_fixture() -> TranscriptRewriteRecord {
    let parent_messages = vec![Message::User(UserMessage::with_blocks(vec![
        ContentBlock::Text {
            text: "before rewrite".to_string(),
        },
    ]))];
    let revision_messages = vec![Message::User(UserMessage::with_blocks(vec![
        ContentBlock::Text {
            text: "after rewrite".to_string(),
        },
    ]))];
    let parent_revision = transcript_messages_digest(&parent_messages).expect("parent digest");
    let revision = transcript_messages_digest(&revision_messages).expect("revision digest");
    TranscriptRewriteRecord::new(
        TranscriptRewriteCommit {
            rewrite_generation: 1,
            parent_revision: parent_revision.clone(),
            revision: revision.clone(),
            selection: TranscriptRewriteSelection::MessageRange { start: 0, end: 1 },
            original_span_digest: transcript_messages_digest(&parent_messages)
                .expect("original digest"),
            replacement_digest: transcript_messages_digest(&revision_messages)
                .expect("replacement digest"),
            messages_before: 1,
            messages_after: 1,
            reason: TranscriptRewriteReason::new("compaction"),
            actor: Some("test".to_string()),
            committed_at: meerkat_core::time_compat::SystemTime::now(),
        },
        TranscriptRevisionBody {
            revision: parent_revision,
            parent_revision: None,
            messages: parent_messages,
            created_at: meerkat_core::time_compat::SystemTime::now(),
        },
        TranscriptRevisionBody {
            revision,
            parent_revision: None,
            messages: revision_messages,
            created_at: meerkat_core::time_compat::SystemTime::now(),
        },
    )
    .expect("valid rewrite record")
}

// ---------------------------------------------------------------------------
// 1. WireRunResult required fields
// ---------------------------------------------------------------------------

#[test]
fn wire_run_result_required_fields() {
    let wire = WireRunResult {
        reasoning_effort: None,
        session_id: SessionId::new(),
        session_ref: None,
        text: "hello".to_string(),
        turns: 3,
        tool_calls: 2,
        usage: WireUsage::default(),
        run_usage: None,
        request_usage: Vec::new(),
        terminal_cause_kind: None,
        structured_output: None,
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
    };
    let value = serde_json::to_value(&wire).unwrap();

    assert!(value.get("session_id").is_some(), "missing session_id");
    assert!(value.get("text").is_some(), "missing text");
    assert!(value.get("turns").is_some(), "missing turns");
    assert!(value.get("tool_calls").is_some(), "missing tool_calls");
    assert!(value.get("usage").is_some(), "missing usage");
}

// ---------------------------------------------------------------------------
// 2. WireRunResult optional fields omitted when None
// ---------------------------------------------------------------------------

#[test]
fn wire_run_result_optional_omitted() {
    let wire = WireRunResult {
        reasoning_effort: None,
        session_id: SessionId::new(),
        session_ref: None,
        text: "ok".to_string(),
        turns: 1,
        tool_calls: 0,
        usage: WireUsage::default(),
        run_usage: None,
        request_usage: Vec::new(),
        terminal_cause_kind: None,
        structured_output: None,
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
    };
    let value = serde_json::to_value(&wire).unwrap();

    assert!(
        value.get("terminal_cause_kind").is_none(),
        "terminal_cause_kind should be absent when None"
    );
    assert!(
        value.get("structured_output").is_none(),
        "structured_output should be absent when None"
    );
    assert!(
        value.get("schema_warnings").is_none(),
        "schema_warnings should be absent when None"
    );
    assert!(
        value.get("skill_diagnostics").is_none(),
        "skill_diagnostics should be absent when None"
    );
}

// ---------------------------------------------------------------------------
// 3. WireRunResult roundtrip
// ---------------------------------------------------------------------------

#[test]
fn wire_run_result_roundtrip() {
    let wire = WireRunResult {
        reasoning_effort: None,
        session_id: SessionId::new(),
        session_ref: Some("ref-1".to_string()),
        text: "result text".to_string(),
        turns: 5,
        tool_calls: 3,
        usage: WireUsage {
            input_tokens: 100,
            output_tokens: 50,
            total_tokens: 150,
            cache_creation_tokens: Some(10),
            cache_read_tokens: Some(20),
            reasoning_tokens: None,
        },
        run_usage: None,
        request_usage: Vec::new(),
        terminal_cause_kind: None,
        structured_output: Some(serde_json::json!({"key": "value"})),
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
    };

    let json = serde_json::to_value(&wire).unwrap();
    let roundtrip: WireRunResult = serde_json::from_value(json).unwrap();

    assert_eq!(wire.session_id, roundtrip.session_id);
    assert_eq!(wire.session_ref, roundtrip.session_ref);
    assert_eq!(wire.text, roundtrip.text);
    assert_eq!(wire.turns, roundtrip.turns);
    assert_eq!(wire.tool_calls, roundtrip.tool_calls);
    assert_eq!(wire.usage.input_tokens, roundtrip.usage.input_tokens);
    assert_eq!(wire.usage.output_tokens, roundtrip.usage.output_tokens);
    assert_eq!(wire.usage.total_tokens, roundtrip.usage.total_tokens);
    assert_eq!(
        wire.usage.cache_creation_tokens,
        roundtrip.usage.cache_creation_tokens
    );
    assert_eq!(
        wire.usage.cache_read_tokens,
        roundtrip.usage.cache_read_tokens
    );
    assert_eq!(wire.structured_output, roundtrip.structured_output);
}

// ---------------------------------------------------------------------------
// 4. WireSessionInfo required fields
// ---------------------------------------------------------------------------

#[test]
fn wire_session_info_required_fields() {
    let wire = WireSessionInfo {
        session_id: SessionId::new(),
        session_ref: None,
        created_at: 1000,
        updated_at: 2000,
        message_count: 5,
        is_active: true,
        model: "claude-sonnet-4-5".to_string(),
        provider: "anthropic".to_string(),
        last_assistant_text: None,
        resolved_capabilities: None,
        labels: Default::default(),
    };
    let value = serde_json::to_value(&wire).unwrap();

    assert!(value.get("session_id").is_some(), "missing session_id");
    assert!(value.get("created_at").is_some(), "missing created_at");
    assert!(value.get("updated_at").is_some(), "missing updated_at");
    assert!(
        value.get("message_count").is_some(),
        "missing message_count"
    );
    assert!(value.get("is_active").is_some(), "missing is_active");
    assert!(value.get("model").is_some(), "missing model");
    assert!(value.get("provider").is_some(), "missing provider");
}

// ---------------------------------------------------------------------------
// 5. WireSessionSummary required fields
// ---------------------------------------------------------------------------

#[test]
fn wire_session_summary_required_fields() {
    let wire = WireSessionSummary {
        session_id: SessionId::new(),
        session_ref: None,
        created_at: 1000,
        updated_at: 2000,
        message_count: 10,
        total_tokens: 500,
        is_active: true,
        labels: Default::default(),
    };
    let value = serde_json::to_value(&wire).unwrap();

    assert!(value.get("session_id").is_some(), "missing session_id");
    assert!(value.get("created_at").is_some(), "missing created_at");
    assert!(value.get("updated_at").is_some(), "missing updated_at");
    assert!(
        value.get("message_count").is_some(),
        "missing message_count"
    );
    assert!(value.get("total_tokens").is_some(), "missing total_tokens");
    assert!(value.get("is_active").is_some(), "missing is_active");
}

// ---------------------------------------------------------------------------
// 6. WireSessionHistory required fields
// ---------------------------------------------------------------------------

#[test]
fn wire_session_history_required_fields() {
    let wire = WireSessionHistory {
        session_id: SessionId::new(),
        session_ref: Some("session-ref".to_string()),
        message_count: 3,
        offset: 1,
        limit: Some(2),
        has_more: false,
        messages: vec![
            WireSessionMessage::System {
                content: "system".to_string(),
                created_at: "2026-04-27T00:00:00Z".to_string(),
                identity: None,
                prompt_version: None,
                instruction_activation: None,
                instruction_entry: None,
                retired_instruction_body: None,
            },
            WireSessionMessage::User {
                content: meerkat_contracts::WireContentInput::Text("user".to_string()),
                transcript_role: meerkat_core::types::TranscriptUserRole::Conversational,
                interaction_id: None,
                run_id: None,
                created_at: "2026-04-27T00:00:01Z".to_string(),
            },
        ],
    };
    let value = serde_json::to_value(&wire).unwrap();

    assert!(value.get("session_id").is_some(), "missing session_id");
    assert!(
        value.get("message_count").is_some(),
        "missing message_count"
    );
    assert!(value.get("offset").is_some(), "missing offset");
    assert!(value.get("has_more").is_some(), "missing has_more");
    assert!(value.get("messages").is_some(), "missing messages");
}

// ---------------------------------------------------------------------------
// 7. WireSessionHistory roundtrip
// ---------------------------------------------------------------------------

#[test]
fn wire_session_history_roundtrip() {
    let wire = WireSessionHistory {
        session_id: SessionId::new(),
        session_ref: Some("history-ref".to_string()),
        message_count: 4,
        offset: 2,
        limit: Some(2),
        has_more: true,
        messages: vec![
            WireSessionMessage::BlockAssistant {
                blocks: vec![],
                stop_reason: Some(meerkat_contracts::WireStopReason::EndTurn),
                interaction_id: None,
                run_id: None,
                created_at: "2026-04-27T00:00:02Z".to_string(),
                assistant_message_id: None,
                realtime_origin: None,
            },
            WireSessionMessage::ToolResults {
                results: vec![meerkat_contracts::WireToolResult {
                    tool_use_id: "tool-1".to_string(),
                    content: meerkat_contracts::WireToolResultContent::Text("ok".to_string()),
                    is_error: false,
                    settlement_failures: Vec::new(),
                }],
                created_at: "2026-04-27T00:00:03Z".to_string(),
            },
        ],
    };

    let json = serde_json::to_value(&wire).unwrap();
    let roundtrip: WireSessionHistory = serde_json::from_value(json).unwrap();

    assert_eq!(wire.session_id, roundtrip.session_id);
    assert_eq!(wire.session_ref, roundtrip.session_ref);
    assert_eq!(wire.message_count, roundtrip.message_count);
    assert_eq!(wire.offset, roundtrip.offset);
    assert_eq!(wire.limit, roundtrip.limit);
    assert_eq!(wire.has_more, roundtrip.has_more);
    assert_eq!(
        serde_json::to_value(&wire.messages).unwrap(),
        serde_json::to_value(&roundtrip.messages).unwrap()
    );
}

// ---------------------------------------------------------------------------
// 8. WireEvent envelope shape
// ---------------------------------------------------------------------------

#[test]
fn wire_event_envelope_shape() {
    let wire = WireEvent {
        session_id: SessionId::new(),
        sequence: 42,
        event: AgentEvent::TurnStarted {
            turn_number: 1,
            assistant_message_id: None,
        },
        contract_version: ContractVersion::CURRENT,
    };
    let value = serde_json::to_value(&wire).unwrap();

    assert!(value.get("session_id").is_some(), "missing session_id");
    assert!(value.get("sequence").is_some(), "missing sequence");
    assert!(value.get("event").is_some(), "missing event");
    assert!(
        value.get("contract_version").is_some(),
        "missing contract_version"
    );
}

// ---------------------------------------------------------------------------
// 9. WireUsage fields
// ---------------------------------------------------------------------------

#[test]
fn wire_usage_fields() {
    let wire = WireUsage {
        input_tokens: 100,
        output_tokens: 50,
        total_tokens: 150,
        cache_creation_tokens: None,
        cache_read_tokens: None,
        reasoning_tokens: None,
    };
    let value = serde_json::to_value(&wire).unwrap();

    assert!(value.get("input_tokens").is_some(), "missing input_tokens");
    assert!(
        value.get("output_tokens").is_some(),
        "missing output_tokens"
    );
    assert!(value.get("total_tokens").is_some(), "missing total_tokens");
}

// ---------------------------------------------------------------------------
// 10. WireError shape
// ---------------------------------------------------------------------------

#[test]
fn wire_error_shape() {
    let wire = WireError::new(ErrorCode::SessionNotFound, "not found");
    let value = serde_json::to_value(&wire).unwrap();

    assert!(value.get("code").is_some(), "missing code");
    assert!(value.get("category").is_some(), "missing category");
    assert!(value.get("message").is_some(), "missing message");
}

// ---------------------------------------------------------------------------
// 9. AgentEvent all variants roundtrip
// ---------------------------------------------------------------------------

#[test]
fn agent_event_all_variants_roundtrip() {
    let session_id = SessionId::new();
    let failed_skill_key = meerkat_core::skills::SkillKey::builtin(
        meerkat_core::skills::SkillName::parse("bad-skill").expect("valid name"),
    );

    // Variants that can be constructed without chrono or uuid (direct construction).
    let direct_variants: Vec<AgentEvent> = vec![
        AgentEvent::RunStarted {
            reasoning_effort: None,
            request_reasoning: None,
            identity: Default::default(),
            session_id: session_id.clone(),
            input: meerkat_core::types::RunInput::Content {
                content: ContentInput::Text("hello".to_string()),
            },
        },
        AgentEvent::RunCompleted {
            identity: Default::default(),
            session_id: session_id.clone(),
            result: "done".to_string(),
            structured_output: Some(serde_json::json!({"ok": true})),
            extraction_required: false,
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_tokens: None,
                cache_read_tokens: None,
                reasoning_tokens: None,
                provider_accounting: None,
            }
            .into(),
            terminal_cause_kind: None,
            assistant_message_id: None,
        },
        AgentEvent::RunFailed {
            identity: Default::default(),
            session_id,
            error_report: meerkat_core::event::AgentErrorReport {
                class: AgentErrorClass::Internal,
                reason: None,
                message: "boom".to_string(),
            },
            terminal_cause_kind: None,
        },
        AgentEvent::HookStarted {
            hook_id: HookId::new("h1"),
            point: HookPoint::PreLlmRequest,
        },
        AgentEvent::HookCompleted {
            hook_id: HookId::new("h1"),
            point: HookPoint::PostLlmResponse,
            duration_ms: 42,
        },
        AgentEvent::HookFailed {
            hook_id: HookId::new("h1"),
            point: HookPoint::RunStarted,
            reason: HookFailureReason::execution_failed("hook error"),
        },
        AgentEvent::HookLaunchRefused {
            hook_id: HookId::new("refused-hook"),
            point: HookPoint::PreToolExecution,
            reason: HookFailureReason::ConfinementRefused {
                refusal: meerkat_core::confinement::ConfinementRefusal::UnsupportedRequirement,
            },
            tool_use_id: Some("call-refused".to_string()),
        },
        AgentEvent::HookDenied {
            hook_id: HookId::new("h1"),
            point: HookPoint::PreToolExecution,
            reason_code: HookReasonCode::PolicyViolation,
            message: "denied".to_string(),
            payload: None,
        },
        AgentEvent::TurnStarted {
            turn_number: 1,
            assistant_message_id: None,
        },
        AgentEvent::ReasoningDelta {
            delta: "thinking...".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::ReasoningComplete {
            content: "I think therefore I am".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::TextDelta {
            delta: "chunk".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::TextComplete {
            content: "full text".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::ToolCallRequested {
            id: "tc1".to_string(),
            name: "read_file".to_string(),
            args: tool_args(serde_json::json!({"path": "/tmp"})),
        },
        AgentEvent::ToolResultReceived {
            id: "tc1".to_string(),
            name: "read_file".to_string(),
            content: ContentBlock::text_vec("ok".to_string()),
            is_error: false,
        },
        AgentEvent::TurnCompleted {
            stop_reason: StopReason::EndTurn,
            usage: Some(meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::Other,
                "wire-test",
                Usage::default(),
            )),
            assistant_message_id: None,
        },
        AgentEvent::ToolExecutionStarted {
            id: "tc2".to_string(),
            name: "shell".to_string(),
        },
        AgentEvent::ToolExecutionCompleted {
            id: "tc2".to_string(),
            name: "shell".to_string(),
            is_error: false,
            duration_ms: 100,
        },
        AgentEvent::ToolExecutionTimedOut {
            id: "tc3".to_string(),
            name: "slow_tool".to_string(),
            timeout_ms: 5000,
        },
        AgentEvent::CompactionStarted {
            input_tokens: 120_000,
            estimated_history_tokens: 150_000,
            message_count: 42,
        },
        AgentEvent::CompactionCompleted {
            summary_tokens: 2048,
            messages_before: 42,
            messages_after: 8,
            summary_source: Some(meerkat_core::CompactionSummarySource::ProviderCall {
                source_bound: meerkat_core::SummarizationSourceBound::Trimmed {
                    through: meerkat_core::SummarizationTrimStage::ToolResults,
                },
            }),
            estimated_history_tokens_after: Some(30_000),
        },
        AgentEvent::CompactionFailed {
            reason: meerkat_core::CompactionFailureReason::LlmFailed {
                error_class: meerkat_core::AgentErrorClass::Llm,
                message: "LLM failed".to_string(),
            },
        },
        AgentEvent::OperationObservationFailed {
            operation_id: meerkat_core::OperationId::new(),
            phase: meerkat_core::authorization::OperationObservationPhase::Outcome,
        },
        AgentEvent::BudgetWarning {
            budget_type: BudgetType::Tokens,
            used: 8000,
            limit: 10000,
            percent: 0.8,
        },
        AgentEvent::Retrying {
            retry: meerkat_core::LlmRetrySchedule {
                failure: meerkat_core::LlmRetryFailure {
                    provider: "anthropic".to_string(),
                    kind: meerkat_core::LlmRetryFailureKind::RateLimited,
                    retry_after_ms: Some(1000),
                    duration_ms: None,
                    message: "rate limited".to_string(),
                },
                plan: meerkat_core::LlmRetryPlan {
                    attempt: 1,
                    max_retries: 3,
                    computed_delay_ms: 1000,
                    selected_delay_ms: 1000,
                    retry_after_hint_ms: Some(1000),
                    rate_limit_floor_applied: false,
                    budget_capped: false,
                },
            },
            assistant_message_id: None,
        },
        AgentEvent::SkillsResolved {
            skills: vec![meerkat_core::skills::SkillKey::builtin(
                meerkat_core::skills::SkillName::parse("test-skill").expect("valid name"),
            )],
            injection_bytes: 256,
        },
        AgentEvent::SkillResolutionFailed {
            skill_key: Some(failed_skill_key.clone()),
            reason: SkillResolutionFailureReason::NotFound {
                key: failed_skill_key,
            },
        },
        // InteractionComplete and InteractionFailed are constructed via JSON
        // below to avoid a direct uuid crate dependency.
        AgentEvent::StreamTruncated {
            reason: meerkat_core::event::StreamTruncationReason::ChannelFull,
        },
        AgentEvent::ToolConfigChanged {
            payload: ToolConfigChangedPayload::new(
                ToolConfigChangeOperation::Add,
                "filesystem",
                ToolConfigChangeStatus::external_tool_delta(
                    meerkat_core::ExternalToolDeltaPhase::Applied,
                    None,
                ),
            )
            .with_applied_at_turn(Some(5)),
        },
        AgentEvent::background_job_completed(
            "j_123",
            "sleep 2",
            BackgroundJobTerminalStatus::Completed,
            "exit_code: 0",
        ),
        AgentEvent::TranscriptRewriteCommitted {
            session_id: SessionId::new(),
            record: rewrite_record_fixture(),
        },
        AgentEvent::ToolResultsBoundedForRequest {
            run_id: meerkat_core::lifecycle::RunId::new(),
            results: vec![meerkat_core::BoundedToolResult {
                tool_use_id: "tool-1".to_string(),
                tool_name: "search".to_string(),
                kept_bytes: 4_096,
                total_bytes: 600_000,
            }],
            axis: meerkat_core::ToolResultBoundAxis::RequestBytes,
        },
        AgentEvent::RequestedCompactionSkipped {
            run_id: meerkat_core::lifecycle::RunId::new(),
            reason: meerkat_core::RequestedCompactionSkipReason::FirstModelRequest,
        },
        AgentEvent::OperatorInstructionsApplied {
            session_id: SessionId::new(),
            entry_sequence: 2,
            kind: meerkat_core::InstructionEntryKind::Delta,
            run_id: Some(meerkat_core::lifecycle::RunId::new()),
            active: vec![meerkat_core::InstructionActiveRef {
                namespace: meerkat_core::InstructionNamespace::new("host").expect("namespace"),
                key: meerkat_core::InstructionKey::new("tone").expect("key"),
                revision: meerkat_core::InstructionRevision::new(2).expect("revision"),
                content_sha256: meerkat_core::InstructionContentDigest::for_body("Be brief."),
                body_bytes: 9,
            }],
            changes: vec![meerkat_core::InstructionChange::Activate {
                namespace: meerkat_core::InstructionNamespace::new("host").expect("namespace"),
                key: meerkat_core::InstructionKey::new("tone").expect("key"),
                revision: meerkat_core::InstructionRevision::new(2).expect("revision"),
                supersedes: Some(meerkat_core::InstructionRevision::new(1).expect("revision")),
                content_sha256: meerkat_core::InstructionContentDigest::for_body("Be brief."),
                body_bytes: 9,
            }],
        },
    ];

    for event in &direct_variants {
        let json = serde_json::to_value(event).unwrap();

        // Every variant must have a "type" discriminator tag
        assert!(
            json.get("type").is_some(),
            "missing type tag on event: {event:?}"
        );
        if json["type"] == "skill_resolution_failed" {
            assert!(json.get("skill_key").is_some(), "missing typed skill_key");
            assert!(json.get("reason").is_some(), "missing typed failure reason");
            assert_eq!(json["reason"]["reason_type"], "not_found");
            assert!(
                json.get("reference").is_none(),
                "legacy display mirror `reference` must not be serialized"
            );
            assert!(
                json.get("error").is_none(),
                "legacy display mirror `error` must not be serialized"
            );
        }

        // Roundtrip
        let roundtrip: AgentEvent = serde_json::from_value(json.clone()).unwrap();
        let json2 = serde_json::to_value(&roundtrip).unwrap();
        assert_eq!(json, json2, "roundtrip mismatch for event: {event:?}");
    }

    // Variants constructed via JSON to avoid direct chrono/uuid crate dependencies.
    let json_constructed_variants: Vec<serde_json::Value> = vec![
        // InteractionComplete requires uuid::Uuid for InteractionId
        serde_json::json!({
            "type": "interaction_complete",
            "interaction_id": "550e8400-e29b-41d4-a716-446655440000",
            "result": "response"
        }),
        // InteractionFailed requires uuid::Uuid for InteractionId and the
        // typed `reason` cause (the `error` string is the fused display mirror).
        serde_json::json!({
            "type": "interaction_failed",
            "interaction_id": "550e8400-e29b-41d4-a716-446655440001",
            "reason": { "kind": "abandoned", "detail": "timeout" },
            "error": "timeout"
        }),
    ];

    for json_val in &json_constructed_variants {
        let event: AgentEvent = serde_json::from_value(json_val.clone()).unwrap();
        let re_serialized = serde_json::to_value(&event).unwrap();

        assert!(
            re_serialized.get("type").is_some(),
            "missing type tag on JSON-constructed event"
        );

        // Roundtrip the re-serialized form
        let roundtrip: AgentEvent = serde_json::from_value(re_serialized.clone()).unwrap();
        let json2 = serde_json::to_value(&roundtrip).unwrap();
        assert_eq!(
            re_serialized,
            json2,
            "roundtrip mismatch for JSON-constructed event: {}",
            json_val.get("type").unwrap()
        );
    }

    // AgentEvent variants are covered: direct variants plus JSON-only UUID cases.
    // If a new variant is added and not covered here, the exhaustive
    // agent_event_type() match in meerkat-core will fail to compile,
    // prompting addition here too.
}

// ---------------------------------------------------------------------------
// 10. RunResult -> WireRunResult conversion
// ---------------------------------------------------------------------------

#[test]
fn documented_event_catalog_covers_core_agent_event_discriminators() {
    let events = vec![
        AgentEvent::RunStarted {
            reasoning_effort: None,
            request_reasoning: None,
            identity: Default::default(),
            session_id: SessionId::new(),
            input: meerkat_core::types::RunInput::Content {
                content: ContentInput::Text("hello".to_string()),
            },
        },
        AgentEvent::RunCompleted {
            identity: Default::default(),
            session_id: SessionId::new(),
            result: "done".to_string(),
            structured_output: None,
            extraction_required: false,
            usage: Usage::default().into(),
            terminal_cause_kind: None,
            assistant_message_id: None,
        },
        AgentEvent::RunFailed {
            identity: Default::default(),
            session_id: SessionId::new(),
            error_report: meerkat_core::event::AgentErrorReport {
                class: AgentErrorClass::Internal,
                reason: None,
                message: "nope".to_string(),
            },
            terminal_cause_kind: None,
        },
        AgentEvent::HookStarted {
            hook_id: HookId::new("hook-1"),
            point: HookPoint::RunStarted,
        },
        AgentEvent::HookCompleted {
            hook_id: HookId::new("hook-1"),
            point: HookPoint::RunStarted,
            duration_ms: 1,
        },
        AgentEvent::HookFailed {
            hook_id: HookId::new("hook-1"),
            point: HookPoint::RunStarted,
            reason: HookFailureReason::execution_failed("boom"),
        },
        AgentEvent::HookLaunchRefused {
            hook_id: HookId::new("refused-hook"),
            point: HookPoint::PreToolExecution,
            reason: HookFailureReason::ConfinementRefused {
                refusal: meerkat_core::confinement::ConfinementRefusal::UnsupportedRequirement,
            },
            tool_use_id: Some("call-refused".to_string()),
        },
        AgentEvent::HookDenied {
            hook_id: HookId::new("hook-1"),
            point: HookPoint::RunStarted,
            reason_code: HookReasonCode::RuntimeError,
            message: "denied".to_string(),
            payload: None,
        },
        AgentEvent::TurnStarted {
            turn_number: 1,
            assistant_message_id: None,
        },
        AgentEvent::ReasoningDelta {
            delta: "think".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::ReasoningComplete {
            content: "done".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::TextDelta {
            delta: "chunk".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::TextComplete {
            content: "done".to_string(),
            assistant_message_id: None,
        },
        AgentEvent::ToolCallRequested {
            id: "tool-1".to_string(),
            name: "search".to_string(),
            args: tool_args(serde_json::json!({})),
        },
        AgentEvent::ToolResultReceived {
            id: "tool-1".to_string(),
            name: "search".to_string(),
            content: ContentBlock::text_vec("ok".to_string()),
            is_error: false,
        },
        AgentEvent::TurnCompleted {
            stop_reason: StopReason::EndTurn,
            usage: Some(meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::Other,
                "wire-test",
                Usage::default(),
            )),
            assistant_message_id: None,
        },
        AgentEvent::ToolExecutionStarted {
            id: "tool-1".to_string(),
            name: "search".to_string(),
        },
        AgentEvent::ToolExecutionCompleted {
            id: "tool-1".to_string(),
            name: "search".to_string(),
            is_error: false,
            duration_ms: 1,
        },
        AgentEvent::ToolExecutionTimedOut {
            id: "tool-1".to_string(),
            name: "search".to_string(),
            timeout_ms: 1000,
        },
        AgentEvent::CompactionStarted {
            input_tokens: 1,
            estimated_history_tokens: 2,
            message_count: 3,
        },
        AgentEvent::CompactionCompleted {
            summary_tokens: 1,
            messages_before: 3,
            messages_after: 1,
            summary_source: Some(meerkat_core::CompactionSummarySource::HostCurator),
            estimated_history_tokens_after: None,
        },
        AgentEvent::CompactionFailed {
            reason: meerkat_core::CompactionFailureReason::LlmFailed {
                error_class: meerkat_core::AgentErrorClass::Llm,
                message: "failed".to_string(),
            },
        },
        AgentEvent::OperationObservationFailed {
            operation_id: meerkat_core::OperationId::new(),
            phase: meerkat_core::authorization::OperationObservationPhase::Outcome,
        },
        AgentEvent::BudgetWarning {
            budget_type: BudgetType::Time,
            used: 1,
            limit: 2,
            percent: 50.0,
        },
        AgentEvent::Retrying {
            retry: meerkat_core::LlmRetrySchedule {
                failure: meerkat_core::LlmRetryFailure {
                    provider: "openai".to_string(),
                    kind: meerkat_core::LlmRetryFailureKind::RetryableProviderError,
                    retry_after_ms: None,
                    duration_ms: None,
                    message: "retry".to_string(),
                },
                plan: meerkat_core::LlmRetryPlan {
                    attempt: 1,
                    max_retries: 2,
                    computed_delay_ms: 100,
                    selected_delay_ms: 100,
                    retry_after_hint_ms: None,
                    rate_limit_floor_applied: false,
                    budget_capped: false,
                },
            },
            assistant_message_id: None,
        },
        AgentEvent::SkillsResolved {
            skills: vec![],
            injection_bytes: 0,
        },
        AgentEvent::SkillResolutionFailed {
            skill_key: None,
            reason: SkillResolutionFailureReason::Unknown {
                message: "missing".to_string(),
            },
        },
        AgentEvent::InteractionComplete {
            interaction_id: serde_json::from_value(serde_json::json!(
                "550e8400-e29b-41d4-a716-446655440000"
            ))
            .unwrap(),
            result: "ok".to_string(),
            structured_output: Some(serde_json::json!({"answer": 42})),
        },
        AgentEvent::InteractionFailed {
            interaction_id: serde_json::from_value(serde_json::json!(
                "550e8400-e29b-41d4-a716-446655440001"
            ))
            .unwrap(),
            reason: InteractionFailureReason::abandoned("failed"),
        },
        AgentEvent::StreamTruncated {
            reason: meerkat_core::event::StreamTruncationReason::StreamLagged { dropped: 3 },
        },
        AgentEvent::ToolConfigChanged {
            payload: ToolConfigChangedPayload::new(
                ToolConfigChangeOperation::Reload,
                "external",
                ToolConfigChangeStatus::external_tool_delta(
                    meerkat_core::ExternalToolDeltaPhase::Applied,
                    None,
                ),
            )
            .with_applied_at_turn(Some(1)),
        },
        AgentEvent::AssistantImageAppended {
            image: AssistantImageEvent {
                image_id: AssistantImageId::new(uuid::Uuid::new_v4()),
                blob_ref: BlobRef {
                    blob_id: BlobId::new("image-1"),
                    media_type: "image/png".to_string(),
                },
                media_type: MediaType::new("image/png"),
                width: 1024,
                height: 1024,
                revised_prompt: RevisedPromptDisposition::NotRequested,
                meta: ProviderImageMetadata::NotEmitted,
            },
            assistant_message_id: None,
        },
        AgentEvent::background_job_completed(
            "j_123",
            "sleep 2",
            BackgroundJobTerminalStatus::Completed,
            "exit_code: 0",
        ),
        AgentEvent::TranscriptRewriteCommitted {
            session_id: SessionId::new(),
            record: rewrite_record_fixture(),
        },
        AgentEvent::BoundaryAppendApplied {
            run_id: meerkat_core::lifecycle::RunId::new(),
            input_id: meerkat_core::lifecycle::InputId::new(),
            content: ContentInput::Text("background job finished".to_string()),
            append_count: 1,
            notices: vec![],
            transcript_start: Some(3),
        },
        AgentEvent::BoundaryAppendsDiscarded(meerkat_core::event::BoundaryAppendsDiscarded {
            session_id: SessionId::new(),
            run_id: meerkat_core::lifecycle::RunId::new(),
            input_ids: vec![meerkat_core::lifecycle::InputId::new()],
        }),
        AgentEvent::RunResumed {
            reasoning_effort: None,
            session_id: SessionId::new(),
            run_id: meerkat_core::lifecycle::RunId::new(),
            round: 2,
            resume_point: meerkat_core::RunResumePointKind::ToolsPending,
        },
        AgentEvent::ToolResultsBoundedForRequest {
            run_id: meerkat_core::lifecycle::RunId::new(),
            results: vec![meerkat_core::BoundedToolResult {
                tool_use_id: "tool-1".to_string(),
                tool_name: "search".to_string(),
                kept_bytes: 4_096,
                total_bytes: 600_000,
            }],
            axis: meerkat_core::ToolResultBoundAxis::ContextWindow,
        },
        AgentEvent::RequestedCompactionSkipped {
            run_id: meerkat_core::lifecycle::RunId::new(),
            reason: meerkat_core::RequestedCompactionSkipReason::NothingToFold,
        },
        AgentEvent::OperatorInstructionsApplied {
            session_id: SessionId::new(),
            entry_sequence: 1,
            kind: meerkat_core::InstructionEntryKind::Delta,
            run_id: Some(meerkat_core::lifecycle::RunId::new()),
            active: Vec::new(),
            changes: Vec::new(),
        },
    ];

    for event in events {
        let kind = meerkat_core::agent_event_type(&event);
        let wire = serde_json::to_value(&event).unwrap();
        assert_eq!(wire["type"], kind, "core mapping must match serialization");
        assert!(
            KNOWN_AGENT_EVENT_TYPES.contains(&kind),
            "documented event catalog missing {kind}"
        );
    }

    let documented: std::collections::BTreeSet<_> =
        KNOWN_AGENT_EVENT_TYPES.iter().copied().collect();
    assert_eq!(
        documented.len(),
        KNOWN_AGENT_EVENT_TYPES.len(),
        "documented event catalog contains duplicate discriminators"
    );

    // Compare the entire core-derived union, including variants without a
    // hand-authored value above. New core variants must reach every SDK's
    // fail-closed inventory, even when the fixture list has not grown yet.
    #[cfg(feature = "schema")]
    {
        let schema = serde_json::to_value(schemars::schema_for!(AgentEvent)).unwrap();
        let variants = schema["oneOf"]
            .as_array()
            .expect("AgentEvent must have a tagged schema union");
        let core_discriminators: std::collections::BTreeSet<_> = variants
            .iter()
            .map(|variant| {
                variant["properties"]["type"]["const"]
                    .as_str()
                    .expect("every core event variant must have a wire discriminator")
            })
            .collect();
        assert_eq!(
            core_discriminators.len(),
            variants.len(),
            "core event variants must have distinct wire discriminators"
        );
        assert_eq!(
            documented, core_discriminators,
            "documented event catalog must equal the complete core event schema"
        );
    }
}

#[cfg(feature = "schema")]
#[test]
fn emitted_rpc_catalog_type_names_resolve_to_schema_artifacts() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "meerkat-contracts-schema-test-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create schema tempdir");
    emit_all_schemas(&dir).expect("emit schemas");

    // Union of every emitted flat type-map artifact. SDK codegen and JSON-RPC
    // clients resolve a catalog `params_type` / `result_type` against this whole
    // set, not just params.json + wire-types.json. A catalog type name with no
    // emitted schema anywhere is Generated-Artifact Theater (Dogma Rule 9): the
    // SDK cannot generate it and the named contract does not exist.
    let mut defined: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for file in [
        "params.json",
        "wire-types.json",
        "runtime-host.json",
        "models.json",
        "capabilities.json",
        "errors.json",
        "events.json",
    ] {
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(file)).expect(file)).expect(file);
        if let Some(object) = value.as_object() {
            for (name, schema) in object {
                if schema.is_object() {
                    defined.insert(name.clone());
                }
            }
        }
    }

    let rpc_methods: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("rpc-methods.json")).expect("rpc methods"))
            .expect("parse rpc methods");
    let methods = rpc_methods["methods"].as_array().expect("methods array");

    let resolves = |type_name: &str| -> bool {
        type_name
            .split('|')
            .map(str::trim)
            .all(|part| part == "Value" || defined.contains(part))
    };

    let mut missing: Vec<String> = Vec::new();
    let mut checked = 0usize;
    for method in methods {
        let name = method["name"].as_str().expect("method name");
        checked += 1;
        if let Some(params_type) = method.get("params_type").and_then(|value| value.as_str())
            && !resolves(params_type)
        {
            missing.push(format!("{name}: params_type `{params_type}`"));
        }
        if let Some(result_type) = method.get("result_type").and_then(|value| value.as_str())
            && !resolves(result_type)
        {
            missing.push(format!("{name}: result_type `{result_type}`"));
        }
    }

    assert!(
        checked >= 100,
        "expected to check the full RPC catalog, only saw {checked} methods"
    );
    assert!(
        missing.is_empty(),
        "rpc_catalog names types with no emitted schema artifact \
         (Generated-Artifact Theater — define the type in meerkat-contracts so \
         emit-schemas lands it, or fix the catalog name):\n  {}",
        missing.join("\n  ")
    );
    std::fs::remove_dir_all(&dir).expect("remove schema tempdir");
}

#[test]
fn wire_run_result_from_run_result_conversion() {
    let session_id = SessionId::new();
    let run = RunResult {
        reasoning_effort: None,
        text: "result".to_string(),
        session_id: session_id.clone(),
        usage: Usage {
            input_tokens: 200,
            output_tokens: 100,
            cache_creation_tokens: Some(50),
            cache_read_tokens: Some(30),
            reasoning_tokens: None,
            provider_accounting: None,
        },
        turns: 4,
        tool_calls: 7,
        terminal_cause_kind: None,
        structured_output: Some(serde_json::json!({"answer": 42})),
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
        run_usage: None,
        request_usage: Vec::new(),
    };

    let wire: WireRunResult = run.into();

    assert_eq!(wire.session_id, session_id);
    assert_eq!(wire.text, "result");
    assert_eq!(wire.turns, 4);
    assert_eq!(wire.tool_calls, 7);
    assert_eq!(wire.usage.input_tokens, 200);
    assert_eq!(wire.usage.output_tokens, 100);
    assert_eq!(wire.usage.total_tokens, 300); // 200 + 100
    assert_eq!(wire.usage.cache_creation_tokens, Some(50));
    assert_eq!(wire.usage.cache_read_tokens, Some(30));
    assert_eq!(
        wire.structured_output,
        Some(serde_json::json!({"answer": 42}))
    );
    // session_ref is always None from From<RunResult>
    assert!(wire.session_ref.is_none());
}

// ---------------------------------------------------------------------------
// 11. CoreCreateParams minimal deserialize
// ---------------------------------------------------------------------------

#[test]
fn core_create_params_minimal_deserialize() {
    let json = r#"{"prompt":"hi"}"#;
    let params: CoreCreateParams = serde_json::from_str(json).unwrap();

    assert_eq!(params.prompt, "hi");
    assert!(params.model.is_none());
    assert!(params.provider.is_none());
    assert!(params.max_tokens.is_none());
    assert!(params.system_prompt.is_inherit());
    assert!(params.labels.is_none());
    assert!(params.additional_instructions.is_none());
    assert!(params.app_context.is_none());
    assert!(params.shell_env.is_none());
}

// ---------------------------------------------------------------------------
// 12. Usage -> WireUsage conversion
// ---------------------------------------------------------------------------

#[test]
fn wire_usage_from_usage_conversion() {
    let usage = Usage {
        input_tokens: 500,
        output_tokens: 250,
        cache_creation_tokens: Some(100),
        cache_read_tokens: Some(75),
        reasoning_tokens: None,
        provider_accounting: None,
    };

    let wire: WireUsage = usage.into();

    assert_eq!(wire.input_tokens, 500);
    assert_eq!(wire.output_tokens, 250);
    assert_eq!(wire.total_tokens, 750); // 500 + 250
    assert_eq!(wire.cache_creation_tokens, Some(100));
    assert_eq!(wire.cache_read_tokens, Some(75));
}

// ---------------------------------------------------------------------------
// 13. RealtimeInputChunk audio variant pins kind tag (live-adapter shared shape)
// ---------------------------------------------------------------------------

#[test]
fn realtime_input_chunk_audio_variant_kind_tag() {
    let input_chunk = RealtimeInputChunk::AudioChunk(meerkat_contracts::RealtimeAudioChunk {
        mime_type: "audio/pcm".to_string(),
        sample_rate_hz: 24_000,
        channels: 1,
        data: "AQID".to_string(),
    });
    let input_value = serde_json::to_value(&input_chunk).unwrap();
    assert_eq!(
        input_value.get("kind").and_then(|v| v.as_str()),
        Some("audio_chunk")
    );
}

#[test]
fn realtime_image_chunk_is_a_named_public_contract() {
    let input_chunk = RealtimeInputChunk::ImageChunk(RealtimeImageChunk {
        idempotency_key: "image-request-1".to_string(),
        mime_type: "image/png".to_string(),
        data: "iVBORw0KGgo=".to_string(),
    });
    let input_value = serde_json::to_value(&input_chunk).unwrap();
    assert_eq!(
        input_value.get("kind").and_then(|value| value.as_str()),
        Some("image_chunk")
    );
    assert_eq!(input_value["mime_type"], "image/png");
}

#[test]
fn bridge_interrupt_payload_is_exported_from_the_crate_root() {
    fn assert_root_export<T>() {}
    assert_root_export::<BridgeInterruptPayload>();
}

/// `session/external_event` and `mob/member_send` carry an optional
/// top-level `idempotency_key`: present, it round-trips; absent, it stays
/// absent. Driven through JSON so the row compiles without the field.
#[test]
fn external_event_and_member_send_params_carry_an_optional_top_level_key() {
    let keyed: meerkat_contracts::SessionExternalEventParams =
        serde_json::from_value(serde_json::json!({
            "session_id": "session-1",
            "kind": "generic_json",
            "event_type": "inbox.item",
            "payload": { "body": "x" },
            "idempotency_key": "inbox:1",
        }))
        .expect("keyed external event params parse");
    let back = serde_json::to_value(&keyed).expect("serialize");
    assert_eq!(
        back["idempotency_key"], "inbox:1",
        "the key round-trips: {back}"
    );
    assert_eq!(
        back["kind"], "generic_json",
        "the envelope stays flattened: {back}"
    );

    let unkeyed: meerkat_contracts::SessionExternalEventParams =
        serde_json::from_value(serde_json::json!({
            "session_id": "session-1",
            "kind": "generic_json",
            "event_type": "inbox.item",
            "payload": { "body": "x" },
        }))
        .expect("unkeyed external event params parse");
    let back = serde_json::to_value(&unkeyed).expect("serialize");
    assert!(
        back.get("idempotency_key").is_none(),
        "absent stays absent: {back}"
    );

    let send: meerkat_contracts::MobMemberSendParams = serde_json::from_value(serde_json::json!({
        "mob_id": "mob-1",
        "agent_identity": "worker-1",
        "content": "hello",
        "idempotency_key": "item-1",
    }))
    .expect("member_send params accept the key");
    let back = serde_json::to_value(&send).expect("serialize");
    assert_eq!(
        back["idempotency_key"], "item-1",
        "the key round-trips: {back}"
    );
}

/// both emitted schemas name the optional key, and a
/// keyed member_send result names its continuation receipt and status.
#[cfg(feature = "schema")]
#[test]
fn external_event_and_member_send_schemas_name_the_optional_key() {
    let event = serde_json::to_value(schemars::schema_for!(
        meerkat_contracts::SessionExternalEventParams
    ))
    .expect("schema json");
    assert!(
        event["properties"].get("idempotency_key").is_some(),
        "session/external_event schema names idempotency_key: {event}"
    );
    let send = serde_json::to_value(schemars::schema_for!(
        meerkat_contracts::MobMemberSendParams
    ))
    .expect("schema json");
    assert!(
        send["properties"].get("idempotency_key").is_some(),
        "mob/member_send schema names idempotency_key: {send}"
    );
    let result = serde_json::to_value(schemars::schema_for!(
        meerkat_contracts::MobMemberSendResult
    ))
    .expect("schema json");
    assert!(
        result["properties"].get("continuation").is_some(),
        "mob/member_send result names its continuation receipt: {result}"
    );
    assert!(
        result["properties"].get("admission").is_some(),
        "mob/member_send result names its admission: {result}"
    );
}

/// An unkeyed member send's result names the admission its member's
/// runtime made: present, it serializes as `{session_id, input_id}` and
/// parses back; absent, it is left out, and an answer without it still
/// parses.
#[test]
fn member_send_result_carries_an_optional_admission() {
    let admitted = meerkat_contracts::MobMemberSendResult {
        mob_id: "mob-1".to_string(),
        agent_identity: "worker-1".to_string(),
        member_ref: meerkat_contracts::WireMemberRef::encode("mob-1", "worker-1"),
        handling_mode: meerkat_contracts::WireHandlingMode::Steer,
        continuation: None,
        admission: Some(meerkat_contracts::WireMemberInputAdmission {
            session_id: "session-1".to_string(),
            input_id: "input-1".to_string(),
        }),
    };
    let value = serde_json::to_value(&admitted).expect("serialize");
    assert_eq!(
        value["admission"],
        serde_json::json!({ "session_id": "session-1", "input_id": "input-1" }),
        "{value}"
    );
    let back: meerkat_contracts::MobMemberSendResult =
        serde_json::from_value(value).expect("parse");
    assert_eq!(back, admitted);

    let unadmitted = meerkat_contracts::MobMemberSendResult {
        admission: None,
        ..admitted
    };
    let value = serde_json::to_value(&unadmitted).expect("serialize");
    assert!(
        value.get("admission").is_none(),
        "absent stays absent: {value}"
    );
    let back: meerkat_contracts::MobMemberSendResult =
        serde_json::from_value(value).expect("an answer without admission parses");
    assert_eq!(back.admission, None);
}

/// Scoped tool grant results pin their field names: a family target carries
/// the names the server took, an absent end time and an empty unreadable
/// list are omitted, and an audit page names its next cursor.
#[test]
fn tool_grant_results_pin_their_field_names() {
    use meerkat_contracts::{
        ListToolGrantsResult, RevokeToolGrantResult, ToolGrantAuditResult, WireToolGrant,
        WireToolGrantAuditEvent, WireToolGrantAuditRow, WireToolGrantIssuer, WireToolGrantScope,
        WireToolGrantStatus, WireToolGrantSubject, WireToolGrantTarget,
        WireUnreadableToolGrantAuditRow,
    };
    let grant = WireToolGrant {
        grant_id: "0b6f9f5e-8f3d-4a51-9a52-3c1f6d1e2a10".to_string(),
        subject: WireToolGrantSubject::Session {
            session_id: "session-1".to_string(),
        },
        target: WireToolGrantTarget::Family {
            family: "shell".to_string(),
            names: vec!["shell".to_string()],
        },
        issuer: WireToolGrantIssuer::Operator {
            caller: None,
            decision_ref: None,
        },
        reason: None,
        status: WireToolGrantStatus::Active,
        issued_at_ms: 1_000,
        expires_at_ms: 61_000,
        ended_at_ms: None,
        scope: WireToolGrantScope::Window,
    };
    let revoked = serde_json::to_value(RevokeToolGrantResult {
        grant: grant.clone(),
        changed: true,
    })
    .expect("serialize");
    assert_eq!(
        revoked,
        serde_json::json!({
            "grant": {
                "grant_id": "0b6f9f5e-8f3d-4a51-9a52-3c1f6d1e2a10",
                "subject": {"kind": "session", "session_id": "session-1"},
                "target": {"kind": "family", "family": "shell", "names": ["shell"]},
                "issuer": {"kind": "operator"},
                "status": "active",
                "issued_at_ms": 1000,
                "expires_at_ms": 61000,
                "scope": {"kind": "window"},
            },
            "changed": true,
        })
    );

    let listed = serde_json::to_value(ListToolGrantsResult {
        grants: vec![grant],
        unreadable: Vec::new(),
        gate: None,
    })
    .expect("serialize");
    assert_eq!(listed["grants"].as_array().map(Vec::len), Some(1));
    assert!(listed.get("unreadable").is_none(), "{listed}");
    assert!(listed.get("gate").is_none(), "{listed}");

    let page = serde_json::to_value(ToolGrantAuditResult {
        rows: vec![WireToolGrantAuditRow {
            sequence: 0,
            at_ms: 2_000,
            event: WireToolGrantAuditEvent::Revoked {
                grant_id: "0b6f9f5e-8f3d-4a51-9a52-3c1f6d1e2a10".to_string(),
                observed_at_ms: 2_000,
                actor: None,
                reason: Some("done".to_string()),
            },
        }],
        unreadable: vec![WireUnreadableToolGrantAuditRow {
            sequence: 1,
            detail: "unknown variant `activated`".to_string(),
        }],
        next_sequence: Some(1),
    })
    .expect("serialize");
    assert_eq!(
        page,
        serde_json::json!({
            "rows": [{
                "sequence": 0,
                "at_ms": 2000,
                "event": {
                    "kind": "revoked",
                    "grant_id": "0b6f9f5e-8f3d-4a51-9a52-3c1f6d1e2a10",
                    "observed_at_ms": 2000,
                    "reason": "done",
                },
            }],
            "unreadable": [{"sequence": 1, "detail": "unknown variant `activated`"}],
            "next_sequence": 1,
        })
    );
    let empty = serde_json::to_value(ToolGrantAuditResult {
        rows: Vec::new(),
        unreadable: Vec::new(),
        next_sequence: None,
    })
    .expect("serialize");
    assert_eq!(
        empty,
        serde_json::json!({"rows": []}),
        "an empty unreadable list and no next page are omitted"
    );
}

/// A request's subject and target are closed: a field or a kind this
/// version does not know is refused, so a narrowing field a later client
/// adds is never dropped into a wider grant, and a family request carries
/// no names (the server takes them).
#[test]
fn tool_grant_request_subjects_and_targets_refuse_unknown_kinds_and_fields() {
    use meerkat_contracts::{
        GrantToolParams, ListToolGrantsParams, ToolGrantAuditParams, ToolGrantSubjectRequest,
        ToolGrantTargetRequest,
    };
    fn grant(target: &serde_json::Value) -> Result<GrantToolParams, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "subject": {"kind": "session", "session_id": "session-1"},
            "target": target,
            "duration_ms": 60_000,
        }))
    }
    fn subject_refused(subject: &serde_json::Value) -> bool {
        let request = serde_json::json!({"subject": subject});
        let listed = serde_json::from_value::<ListToolGrantsParams>(request.clone());
        let audited = serde_json::from_value::<ToolGrantAuditParams>(request);
        listed.is_err() && audited.is_err()
    }

    let tool = grant(&serde_json::json!({"kind": "tool", "name": "shell"}));
    assert_eq!(
        tool.expect("a tool target").target,
        ToolGrantTargetRequest::Tool {
            name: "shell".to_string()
        }
    );
    let family = grant(&serde_json::json!({"kind": "family", "family": "shell"}));
    assert_eq!(
        family.expect("a family target").target,
        ToolGrantTargetRequest::Family {
            family: "shell".to_string()
        }
    );
    for refused in [
        serde_json::json!({"kind": "tool", "name": "shell", "scope": "current_run"}),
        serde_json::json!({"kind": "family", "family": "shell", "names": ["shell"]}),
        serde_json::json!({"kind": "server", "server": "deploy-tools"}),
    ] {
        assert!(grant(&refused).is_err(), "{refused} must be refused");
    }

    let listed: ListToolGrantsParams = serde_json::from_value(serde_json::json!({
        "subject": {"kind": "identity", "mob_id": "mob-1", "identity": "worker"},
    }))
    .expect("an identity subject");
    assert_eq!(
        listed.subject,
        ToolGrantSubjectRequest::Identity {
            mob_id: "mob-1".to_string(),
            identity: "worker".to_string(),
        }
    );
    for refused in [
        serde_json::json!({"kind": "session", "session_id": "session-1", "mob_id": "mob-1"}),
        serde_json::json!({"kind": "workspace", "workspace_id": "w1"}),
    ] {
        assert!(subject_refused(&refused), "{refused} must be refused");
    }
}

/// A result's subject and target are tolerant: a kind a later server adds
/// decodes as `unknown` instead of failing the whole list or audit page,
/// and a field this version does not know is ignored.
#[test]
fn tool_grant_results_decode_unknown_subject_and_target_kinds() {
    use meerkat_contracts::{
        ListToolGrantsResult, ToolGrantAuditResult, WireToolGrantAuditEvent, WireToolGrantSubject,
        WireToolGrantTarget,
    };
    let listed: ListToolGrantsResult = serde_json::from_value(serde_json::json!({
        "grants": [
            {
                "grant_id": "g1",
                "subject": {"kind": "workspace", "workspace_id": "w1"},
                "target": {"kind": "server", "server": "deploy-tools"},
                "issuer": {"kind": "operator"},
                "status": "active",
                "issued_at_ms": 1,
                "expires_at_ms": 2,
            },
            {
                "grant_id": "g2",
                "subject": {"kind": "session", "session_id": "session-1"},
                "target": {"kind": "tool", "name": "deploy", "scope": "current_run"},
                "issuer": {"kind": "operator"},
                "status": "active",
                "issued_at_ms": 1,
                "expires_at_ms": 2,
            },
        ],
    }))
    .expect("a list with later kinds decodes");
    assert_eq!(listed.grants[0].subject, WireToolGrantSubject::Unknown);
    assert_eq!(listed.grants[0].target, WireToolGrantTarget::Unknown);
    assert_eq!(
        listed.grants[1].target,
        WireToolGrantTarget::Tool {
            name: "deploy".to_string()
        }
    );

    let page: ToolGrantAuditResult = serde_json::from_value(serde_json::json!({
        "rows": [{
            "sequence": 0,
            "at_ms": 1,
            "event": {
                "kind": "granted",
                "grant_id": "g1",
                "target": {"kind": "server", "server": "deploy-tools"},
                "issuer": {"kind": "operator"},
                "expires_at_ms": 2,
            },
        }],
    }))
    .expect("an audit page with a later target kind decodes");
    assert!(matches!(
        &page.rows[0].event,
        WireToolGrantAuditEvent::Granted {
            target: WireToolGrantTarget::Unknown,
            ..
        }
    ));
}

/// A `session/create` grant gate converts to the build's gate, and a field
/// the gate does not know is refused rather than read as an empty gate.
#[test]
fn a_session_create_grant_gate_refuses_an_unknown_field() {
    let gate: meerkat_contracts::WireGrantGatedTools = serde_json::from_value(serde_json::json!({
        "families": ["shell"],
        "tools": ["deploy"],
    }))
    .expect("a gate parses");
    let gate: meerkat_core::tool_grant::GrantGatedTools = gate.into();
    assert_eq!(
        gate,
        meerkat_core::tool_grant::GrantGatedTools::default()
            .with_family("shell")
            .with_tool("deploy")
    );
    assert!(
        serde_json::from_value::<meerkat_contracts::WireGrantGatedTools>(serde_json::json!({
            "family": ["shell"],
        }))
        .is_err(),
        "a misspelled gate field must not yield an empty gate"
    );
}

/// A gate names MCP servers and the unconfigured-servers mode, which convert
/// to the build's gate and are omitted when unset; a grant request targets
/// an MCP server, optionally narrowed to its tools, as a record does; an
/// identity grant answers `applies` and a list answers the member's `gate`,
/// each omitted for a session subject.
#[test]
fn tool_grant_server_targets_and_member_gates_pin_their_field_names() {
    use meerkat_contracts::{
        GrantToolResult, ListToolGrantsResult, ToolGrantTargetRequest, WireGrantGatedTools,
        WireMemberToolGrantGate, WireToolGrant, WireToolGrantApplies, WireToolGrantGateEntries,
        WireToolGrantGateView, WireToolGrantIssuer, WireToolGrantScope, WireToolGrantStatus,
        WireToolGrantSubject, WireToolGrantTarget,
    };
    let gate: WireGrantGatedTools = serde_json::from_value(serde_json::json!({
        "mcp_servers": ["tickets"],
        "unconfigured_mcp_servers": true,
    }))
    .expect("a server gate parses");
    assert_eq!(
        meerkat_core::tool_grant::GrantGatedTools::from(gate.clone()),
        meerkat_core::tool_grant::GrantGatedTools::default()
            .with_mcp_server("tickets")
            .with_unconfigured_mcp_servers()
    );
    assert!(!gate.is_empty());
    assert_eq!(
        serde_json::to_value(WireGrantGatedTools {
            families: vec!["shell".to_string()],
            ..WireGrantGatedTools::default()
        })
        .expect("serialize"),
        serde_json::json!({"families": ["shell"]}),
        "no servers and an unset mode are omitted"
    );

    let narrowed: ToolGrantTargetRequest = serde_json::from_value(serde_json::json!({
        "kind": "mcp_server",
        "server": "tickets",
        "tools": ["open_ticket"],
    }))
    .expect("a server target parses");
    assert_eq!(
        narrowed,
        ToolGrantTargetRequest::McpServer {
            server: "tickets".to_string(),
            tools: Some(vec!["open_ticket".to_string()]),
        }
    );
    assert!(
        serde_json::from_value::<ToolGrantTargetRequest>(serde_json::json!({
            "kind": "mcp_server",
            "server": "tickets",
            "names": ["open_ticket"],
        }))
        .is_err(),
        "a server target refuses a field it does not know"
    );

    let grant = WireToolGrant {
        grant_id: "0b6f9f5e-8f3d-4a51-9a52-3c1f6d1e2a10".to_string(),
        subject: WireToolGrantSubject::Session {
            session_id: "session-1".to_string(),
        },
        target: WireToolGrantTarget::McpServer {
            server: "tickets".to_string(),
            tools: None,
        },
        issuer: WireToolGrantIssuer::Operator {
            caller: None,
            decision_ref: None,
        },
        reason: None,
        status: WireToolGrantStatus::Active,
        issued_at_ms: 1_000,
        expires_at_ms: 61_000,
        ended_at_ms: None,
        scope: WireToolGrantScope::Window,
    };
    let granted = serde_json::to_value(GrantToolResult {
        grant: grant.clone(),
        applies: Some(WireToolGrantApplies::AtNextBuild),
    })
    .expect("serialize");
    assert_eq!(
        granted["grant"]["target"],
        serde_json::json!({"kind": "mcp_server", "server": "tickets"})
    );
    assert_eq!(granted["applies"], "at_next_build");
    let session_grant = serde_json::to_value(GrantToolResult {
        grant: grant.clone(),
        applies: None,
    })
    .expect("serialize");
    assert!(session_grant.get("applies").is_none(), "{session_grant}");

    let listed = serde_json::to_value(ListToolGrantsResult {
        grants: vec![grant],
        unreadable: Vec::new(),
        gate: Some(WireMemberToolGrantGate {
            running: None,
            next_build: WireToolGrantGateView {
                gated: WireToolGrantGateEntries {
                    mcp_servers: vec!["tickets".to_string()],
                    ..WireToolGrantGateEntries::default()
                },
                not_mounted: WireToolGrantGateEntries::default(),
            },
        }),
    })
    .expect("serialize");
    assert_eq!(
        listed["gate"],
        serde_json::json!({
            "running": null,
            "next_build": {"gated": {"mcp_servers": ["tickets"]}, "not_mounted": {}},
        })
    );
    let unknown: WireToolGrantApplies =
        serde_json::from_value(serde_json::json!("later")).expect("a later value decodes");
    assert_eq!(unknown, WireToolGrantApplies::Unknown);
}

/// The `tool_grants/*` params schemas require only what a request must
/// carry: the window, the reason and the paging fields stay optional.
#[cfg(feature = "schema")]
#[test]
fn tool_grant_params_schemas_require_only_their_subject_target_or_id() {
    fn required(schema: schemars::Schema) -> Vec<String> {
        let value = serde_json::to_value(schema).expect("schema json");
        let mut names: Vec<String> = value["required"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
    assert_eq!(
        required(schemars::schema_for!(meerkat_contracts::GrantToolParams)),
        ["subject", "target"]
    );
    assert_eq!(
        required(schemars::schema_for!(
            meerkat_contracts::RevokeToolGrantParams
        )),
        ["grant_id"]
    );
    assert_eq!(
        required(schemars::schema_for!(
            meerkat_contracts::ListToolGrantsParams
        )),
        ["subject"]
    );
    assert_eq!(
        required(schemars::schema_for!(
            meerkat_contracts::ToolGrantAuditParams
        )),
        ["subject"]
    );
}

/// What a 0.9.10 client reads of a later server's run-scoped grant: the
/// `run_ended` status and the `run_ended` audit event read as `unknown`, and
/// the grant's `scope` is ignored, so a list or an audit page never fails on
/// them. A window grant's parameters name no scope, so a 0.9.10 server
/// still takes them; a `current_run` grant is refused there, never widened.
#[test]
fn a_0910_reader_reads_run_scope_and_run_ended_as_unknown() {
    use meerkat_contracts::{
        GrantToolParams, ListToolGrantsResult, ToolGrantAuditResult, ToolGrantScopeRequest,
        ToolGrantSubjectRequest, ToolGrantTargetRequest, WireToolGrant, WireToolGrantAuditEvent,
        WireToolGrantAuditRow, WireToolGrantExpiryDriver, WireToolGrantIssuer, WireToolGrantScope,
        WireToolGrantStatus, WireToolGrantSubject, WireToolGrantTarget,
    };

    /// The 0.9.10 result shapes, frozen: what a released client decodes.
    /// Their fields are decoded, not read: a required one that is missing
    /// fails the decode.
    #[allow(dead_code)]
    mod v0910 {
        use serde::Deserialize;

        #[derive(Debug, PartialEq, Eq, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum WireToolGrantStatus {
            Active,
            Expired,
            Revoked,
            Requested,
            Declined,
            #[serde(other)]
            Unknown,
        }

        #[derive(Debug, Deserialize)]
        pub struct WireToolGrant {
            pub grant_id: String,
            pub subject: serde_json::Value,
            pub target: serde_json::Value,
            pub issuer: serde_json::Value,
            #[serde(default)]
            pub reason: Option<String>,
            pub status: WireToolGrantStatus,
            pub issued_at_ms: u64,
            pub expires_at_ms: u64,
            #[serde(default)]
            pub ended_at_ms: Option<u64>,
        }

        #[derive(Debug, Deserialize)]
        pub struct ListToolGrantsResult {
            pub grants: Vec<WireToolGrant>,
        }

        #[derive(Debug, PartialEq, Eq, Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        pub enum WireToolGrantAuditEvent {
            Granted {},
            Expired {},
            Revoked {},
            Refused {},
            #[serde(other)]
            Unknown,
        }

        #[derive(Debug, Deserialize)]
        pub struct WireToolGrantAuditRow {
            pub sequence: u64,
            pub at_ms: u64,
            pub event: WireToolGrantAuditEvent,
        }

        #[derive(Debug, Deserialize)]
        pub struct ToolGrantAuditResult {
            pub rows: Vec<WireToolGrantAuditRow>,
        }
    }

    let grant = WireToolGrant {
        grant_id: "0b6f9f5e-8f3d-4a51-9a52-3c1f6d1e2a10".to_string(),
        subject: WireToolGrantSubject::Session {
            session_id: "session-1".to_string(),
        },
        target: WireToolGrantTarget::Tool {
            name: "deploy".to_string(),
        },
        issuer: WireToolGrantIssuer::Operator {
            caller: None,
            decision_ref: None,
        },
        reason: None,
        status: WireToolGrantStatus::RunEnded,
        issued_at_ms: 1_000,
        expires_at_ms: 61_000,
        ended_at_ms: Some(2_000),
        scope: WireToolGrantScope::CurrentRun {
            run_id: "run-1".to_string(),
        },
    };
    let listed = serde_json::to_value(ListToolGrantsResult {
        grants: vec![grant],
        unreadable: Vec::new(),
        gate: None,
    })
    .expect("serialize");
    assert_eq!(listed["grants"][0]["status"], "run_ended", "{listed}");
    assert_eq!(
        listed["grants"][0]["scope"],
        serde_json::json!({"kind": "current_run", "run_id": "run-1"})
    );
    let old: v0910::ListToolGrantsResult =
        serde_json::from_value(listed).expect("a 0.9.10 client decodes the list");
    assert_eq!(old.grants[0].status, v0910::WireToolGrantStatus::Unknown);
    assert_eq!(old.grants[0].ended_at_ms, Some(2_000));

    let page = serde_json::to_value(ToolGrantAuditResult {
        rows: vec![WireToolGrantAuditRow {
            sequence: 1,
            at_ms: 2_000,
            event: WireToolGrantAuditEvent::RunEnded {
                grant_id: "0b6f9f5e-8f3d-4a51-9a52-3c1f6d1e2a10".to_string(),
                run_id: "run-1".to_string(),
                observed_at_ms: 2_000,
                driver: WireToolGrantExpiryDriver::Run,
            },
        }],
        unreadable: Vec::new(),
        next_sequence: None,
    })
    .expect("serialize");
    assert_eq!(page["rows"][0]["event"]["kind"], "run_ended", "{page}");
    let old: v0910::ToolGrantAuditResult =
        serde_json::from_value(page).expect("a 0.9.10 client decodes the page");
    assert_eq!(old.rows[0].event, v0910::WireToolGrantAuditEvent::Unknown);
    assert_eq!((old.rows[0].sequence, old.rows[0].at_ms), (1, 2_000));

    // A window grant's parameters carry no scope, so a 0.9.10 server, which
    // refuses an unknown field, still takes them.
    let window = serde_json::to_value(GrantToolParams {
        subject: ToolGrantSubjectRequest::Session {
            session_id: "session-1".to_string(),
        },
        target: ToolGrantTargetRequest::Tool {
            name: "deploy".to_string(),
        },
        expires_at_ms: None,
        duration_ms: Some(60_000),
        reason: None,
        scope: None,
        decision_ref: None,
    })
    .expect("serialize");
    assert!(window.get("scope").is_none(), "{window}");
    let current_run = serde_json::to_value(GrantToolParams {
        subject: ToolGrantSubjectRequest::Session {
            session_id: "session-1".to_string(),
        },
        target: ToolGrantTargetRequest::Tool {
            name: "deploy".to_string(),
        },
        expires_at_ms: None,
        duration_ms: Some(60_000),
        reason: None,
        scope: Some(ToolGrantScopeRequest::CurrentRun {}),
        decision_ref: None,
    })
    .expect("serialize");
    assert_eq!(
        current_run["scope"],
        serde_json::json!({"kind": "current_run"})
    );
}

#[cfg(feature = "schema")]
#[test]
fn session_and_turn_request_schemas_match_rpc_ingress() {
    use meerkat_contracts::wire::{CreateSessionParams, StartTurnParams};
    use serde_json::json;

    fn check<T: schemars::JsonSchema + serde::de::DeserializeOwned>(
        requests: &[(serde_json::Value, bool)],
    ) {
        let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
        let validator = jsonschema::validator_for(&schema).expect("valid request schema");
        assert!(schema["properties"].get("skill_references").is_none());
        for (request, expected) in requests {
            assert_eq!(
                serde_json::from_value::<T>(request.clone()).is_ok(),
                *expected,
                "handler: {request}"
            );
            assert_eq!(validator.is_valid(request), *expected, "schema: {request}");
        }
    }

    check::<CreateSessionParams>(&[
        (json!({}), false),
        (json!({"prompt":"hello"}), true),
        (
            json!({"prompt":[{"type":"text","text":"hello"}], "initial_turn":"deferred", "max_tokens":16}),
            true,
        ),
        (json!({"prompt":"hello","initial_turn":"invalid"}), false),
        (json!({"prompt":"hi","skill_references":null}), false),
        (json!({"prompt":"hi","skill_references":[]}), false),
        (json!({"prompt":"hi","future_field":true}), true),
    ]);
    check::<StartTurnParams>(&[
        (json!({"prompt":"hello"}), false),
        (json!({"session_id":"s"}), false),
        (
            json!({"session_id":"s","prompt":"hello","max_tokens":16}),
            false,
        ),
        (
            json!({"session_id":"s","prompt":"hello","max_tokens":null}),
            true,
        ),
        (
            json!({"session_id":"s","prompt":"hello","unknown":true}),
            false,
        ),
        (
            json!({"session_id":"s","prompt":"hello","reasoning_effort":"low"}),
            true,
        ),
        (
            json!({"session_id":"s","prompt":"hello","reasoning_effort":{"action":"set","value":"high"}}),
            true,
        ),
        (
            json!({"session_id":"s","prompt":"hello","reasoning_effort":{"action":"clear"}}),
            true,
        ),
    ]);
}
