#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! RCT tests for core types
//!
//! These tests verify the serialization/deserialization contracts.

use super::*;
use serde_json::json;

fn schema_for<T: schemars::JsonSchema>() -> Value {
    let schema = schemars::schema_for!(T);
    let mut value = serde_json::to_value(&schema).unwrap_or(Value::Null);

    // Ensure object schemas always have `properties` and `required` keys.
    if let Value::Object(ref mut obj) = value
        && obj.get("type").and_then(Value::as_str) == Some("object")
    {
        obj.entry("properties".to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        obj.entry("required".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
    }

    value
}

#[test]
fn prompt_projection_keeps_the_rows_between_superseded_versions() {
    let prompt = |key: &str, version| {
        let mut system = SystemMessage::new(format!("{key} {version}"));
        system.prompt_version = Some(SystemPromptVersionIdentity {
            key: SystemPromptKey::new(key).unwrap(),
            version: SystemPromptVersion::new(version).unwrap(),
        });
        Message::System(system)
    };
    let rows = vec![
        prompt("a", 1),
        prompt("b", 1),
        Message::System(SystemMessage::new("unkeyed")),
        prompt("a", 2),
        Message::User(UserMessage::text("request")),
        prompt("b", 2),
        prompt("a", 3),
    ];
    for end in 0..=rows.len() {
        let prefix = &rows[..end];
        let mut expected = prefix.to_vec();
        retain_latest_system_prompt_versions(&mut expected);
        assert_eq!(materialize_latest_system_prompt_versions(prefix), expected);
    }
    assert_eq!(
        materialize_latest_system_prompt_versions(&rows),
        vec![
            rows[2].clone(),
            rows[4].clone(),
            rows[5].clone(),
            rows[6].clone()
        ]
    );
}

#[test]
fn persisted_background_job_record_is_durable_and_sent_once() {
    let record = SystemNoticeMessage::persisted_background_job(
        "fork_off",
        "job-7",
        crate::event::BackgroundJobTerminalStatus::Completed,
        r#"{"text":"CHILD-TOKEN-4K"}"#.to_string(),
    );
    assert_eq!(record.persisted_background_job_id(), Some("job-7"));
    assert!(!record.is_synthetic_refresh_projection());
    // The outcome is stored once, in the block; the body is the header.
    assert_eq!(
        record.body.as_deref(),
        Some("Background fork_off job job-7 finished (completed):")
    );
    assert_eq!(
        serde_json::to_string(&record)
            .unwrap()
            .matches("CHILD-TOKEN-4K")
            .count(),
        1
    );
    // The model sees the header, then the outcome, once.
    let projected = record.model_projection_text();
    assert!(
        projected.starts_with("Background fork_off job job-7 finished (completed):\n"),
        "{projected}"
    );
    assert_eq!(
        projected.matches("CHILD-TOKEN-4K").count(),
        1,
        "{projected}"
    );

    // A refresh notice for the same job is not the durable record.
    let refresh = SystemNoticeMessage::with_block(
        SystemNoticeKind::BackgroundJob,
        None,
        SystemNoticeBlock::BackgroundJob {
            job_id: "job-7".to_string(),
            display_name: Some("fork_off".to_string()),
            status: crate::event::BackgroundJobTerminalStatus::Completed,
            detail: Some("done".to_string()),
            persisted: false,
        },
    );
    assert_eq!(refresh.persisted_background_job_id(), None);
    assert!(refresh.is_synthetic_refresh_projection());
}

/// A refresh notice of a background job states its detail in its body; the
/// block carries the same detail typed. The model reads it once. A notice
/// without a body still reads its block's detail.
#[test]
fn a_refresh_job_notice_is_read_with_its_detail_once() {
    let block = SystemNoticeBlock::BackgroundJob {
        job_id: "job-7".to_string(),
        display_name: Some("shell".to_string()),
        status: crate::event::BackgroundJobTerminalStatus::Completed,
        detail: Some("exit code 0 (0.4s)\nRESULT-ONCE".to_string()),
        persisted: false,
    };
    let body = "Background job `shell` (id=job-7) completed: exit code 0 (0.4s)\nRESULT-ONCE\n\
                Use shell_job_status to get the full output.";
    let refresh = SystemNoticeMessage::with_block(
        SystemNoticeKind::BackgroundJob,
        Some(body.to_string()),
        block.clone(),
    );
    assert_eq!(refresh.model_projection_text(), body);
    assert_eq!(refresh.model_projection_lead_text(), body);
    assert_eq!(
        serde_json::to_string(&refresh)
            .unwrap()
            .matches("RESULT-ONCE")
            .count(),
        2,
        "the stored notice keeps the typed detail beside its text"
    );

    let bare = SystemNoticeMessage::with_block(SystemNoticeKind::BackgroundJob, None, block);
    assert_eq!(
        bare.model_projection_text(),
        "exit code 0 (0.4s)\nRESULT-ONCE"
    );

    // A notice that holds a record and a refresh block together: the body is
    // the record's header and does not hold the refresh block's detail, so
    // both blocks are read, each once.
    let mut mixed = SystemNoticeMessage::persisted_background_job(
        "shell",
        "job-7",
        crate::event::BackgroundJobTerminalStatus::Completed,
        "RECORD-RESULT".to_string(),
    );
    mixed.blocks.push(SystemNoticeBlock::BackgroundJob {
        job_id: "job-8".to_string(),
        display_name: Some("shell".to_string()),
        status: crate::event::BackgroundJobTerminalStatus::Completed,
        detail: Some("REFRESH-TEXT".to_string()),
        persisted: false,
    });
    let projected = mixed.model_projection_text();
    assert_eq!(projected.matches("RECORD-RESULT").count(), 1, "{projected}");
    assert_eq!(projected.matches("REFRESH-TEXT").count(), 1, "{projected}");
}

#[test]
fn test_session_id_encoding() {
    // UUID v7 format test
    let id = SessionId::new();
    let json = serde_json::to_string(&id).unwrap();

    // Should be a valid UUID string in JSON
    assert!(json.starts_with('"'));
    assert!(json.ends_with('"'));

    // Should roundtrip
    let parsed: SessionId = serde_json::from_str(&json).unwrap();
    assert_eq!(id, parsed);

    // Parse from string should work
    let id_str = id.0.to_string();
    let parsed_from_str = SessionId::parse(&id_str).unwrap();
    assert_eq!(id, parsed_from_str);
}

#[test]
fn test_message_json_schema() {
    // System message
    let system = Message::System(SystemMessage::new("You are a helpful assistant."));
    let json = serde_json::to_value(&system).unwrap();
    assert_eq!(json["role"], "system");
    assert_eq!(json["content"], "You are a helpful assistant.");

    // User message
    let user = Message::User(UserMessage::text("Hello!"));
    let json = serde_json::to_value(&user).unwrap();
    assert_eq!(json["role"], "user");
    assert_eq!(json["content"], "Hello!");
    assert!(json.get("render_metadata").is_none());

    // System notice message
    let notice = Message::SystemNotice(SystemNoticeMessage::new(
        SystemNoticeKind::BackgroundJob,
        "Background job still running.",
    ));
    let json = serde_json::to_value(&notice).unwrap();
    assert_eq!(json["role"], "system_notice");
    assert_eq!(json["kind"], "background_job");
    assert_eq!(json["body"], "Background job still running.");

    // Assistant message
    let assistant = Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::Text {
            text: "Hi there!".to_string(),
            meta: None,
        }],
        stop_reason: Some(StopReason::EndTurn),
        identity: crate::types::TranscriptMessageIdentity::default(),
        created_at: message_timestamp_now(),
        assistant_message_id: None,
    });
    let json = serde_json::to_value(&assistant).unwrap();
    assert_eq!(json["role"], "block_assistant");
    assert_eq!(json["blocks"][0]["block_type"], "text");
    assert_eq!(json["blocks"][0]["data"]["text"], "Hi there!");
    assert_eq!(json["stop_reason"], "end_turn");

    // Legacy text-shaped assistant role fails closed at deserialization.
    let legacy = json!({
        "role": "assistant",
        "content": "Hi there!",
        "stop_reason": "end_turn"
    });
    serde_json::from_value::<Message>(legacy)
        .expect_err("legacy role=assistant persisted form must be rejected");

    // Tool results
    let tool_results = Message::tool_results(vec![ToolResult::new(
        "tool_123".to_string(),
        "Result content".to_string(),
        false,
    )]);
    let json = serde_json::to_value(&tool_results).unwrap();
    assert_eq!(json["role"], "tool_results");
    assert!(json["results"].is_array());
}

#[cfg(feature = "schema")]
#[test]
fn test_system_notice_timestamp_schema_is_stable_and_optional() {
    let schema = schema_for::<SystemNoticeMessage>();
    let timestamp = &schema["properties"]["created_at"];
    assert_eq!(timestamp["type"], "string");
    assert!(timestamp.get("default").is_none());
    assert!(
        !schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field == "created_at")
    );
    assert_eq!(schema, schema_for::<SystemNoticeMessage>());

    let before = message_timestamp_now();
    let notice: SystemNoticeMessage = serde_json::from_value(json!({
        "kind": "generic",
        "body": "Legacy notice without a timestamp"
    }))
    .unwrap();
    let after = message_timestamp_now();
    assert!(notice.created_at >= before && notice.created_at <= after);

    assert!(
        serde_json::from_value::<SystemNoticeMessage>(json!({
            "kind": "generic",
            "created_at": null
        }))
        .is_err()
    );
    let timestamp = "2026-01-02T03:04:05Z";
    let notice: SystemNoticeMessage = serde_json::from_value(json!({
        "kind": "generic",
        "created_at": timestamp
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(notice).unwrap()["created_at"],
        timestamp
    );
}

#[test]
fn test_user_message_render_metadata_serialization() {
    let user = Message::User(UserMessage::text_with_render_metadata(
        "notice",
        Some(RenderMetadata {
            class: RenderClass::ToolScopeNotice,
            salience: RenderSalience::Normal,
        }),
    ));

    let json = serde_json::to_value(&user).unwrap();
    assert_eq!(json["role"], "user");
    assert_eq!(json["render_metadata"]["class"], "tool_scope_notice");
    assert_eq!(json["render_metadata"]["salience"], "normal");
}

#[test]
fn test_transcript_message_identity_serialization_is_optional() {
    let plain = serde_json::to_value(Message::User(UserMessage::text("hello"))).unwrap();
    assert!(plain.get("identity").is_none());

    let interaction_id = crate::InteractionId(uuid::Uuid::nil());
    let run_id = crate::lifecycle::RunId::from_uuid(uuid::Uuid::from_u128(42));
    let mut user = UserMessage::text("hello");
    user.identity = TranscriptMessageIdentity {
        realtime_origin: None,
        interaction_id: Some(interaction_id),
        run_id: Some(run_id.clone()),
        objective_id: None,
        turn_input: None,
        requester: None,
    };

    let json = serde_json::to_value(Message::User(user)).unwrap();
    assert_eq!(
        json["identity"]["interaction_id"],
        interaction_id.to_string()
    );
    assert_eq!(json["identity"]["run_id"], run_id.to_string());

    let legacy: Message = serde_json::from_value(json!({
        "role": "block_assistant",
        "blocks": [{"block_type": "text", "data": {"text": "ok"}}],
        "stop_reason": "end_turn"
    }))
    .unwrap();
    match legacy {
        Message::BlockAssistant(message) => assert!(message.identity.is_empty()),
        other => panic!("expected block assistant, got {other:?}"),
    }
}

#[test]
fn test_legacy_user_notice_deserializes_as_user_text() {
    let parsed: Message = serde_json::from_value(json!({
        "role": "user",
        "content": "[SYSTEM NOTICE][TOOL_SCOPE] Tool configuration changed.",
        "render_metadata": {
            "class": "tool_scope_notice",
            "salience": "normal"
        }
    }))
    .unwrap();

    match parsed {
        Message::User(user) => {
            assert_eq!(
                user.text_content(),
                "[SYSTEM NOTICE][TOOL_SCOPE] Tool configuration changed."
            );
        }
        other => panic!("expected user message, got {other:?}"),
    }
}

#[test]
fn test_reserved_prefix_user_text_stays_user_without_notice_metadata() {
    let parsed: Message = serde_json::from_value(json!({
        "role": "user",
        "content": "[SYSTEM NOTICE][TOOL_SCOPE] pasted by a real user"
    }))
    .unwrap();

    match parsed {
        Message::User(user) => {
            assert_eq!(
                user.text_content(),
                "[SYSTEM NOTICE][TOOL_SCOPE] pasted by a real user"
            );
        }
        other => panic!("expected user message, got {other:?}"),
    }
}

#[test]
fn test_future_system_notice_block_deserializes_as_unknown_meta() {
    let parsed: Message = serde_json::from_value(json!({
        "role": "system_notice",
        "kind": "generic",
        "body": "Future runtime fact.",
        "blocks": [
            {
                "type": "future_runtime_fact",
                "summary": "Future fact",
                "payload": {
                    "alpha": 1
                },
                "extra": true
            }
        ]
    }))
    .unwrap();

    match parsed {
        Message::SystemNotice(notice) => {
            assert_eq!(notice.kind, SystemNoticeKind::Generic);
            assert_eq!(notice.body.as_deref(), Some("Future runtime fact."));
            assert_eq!(notice.blocks.len(), 1);
            match &notice.blocks[0] {
                SystemNoticeBlock::Unknown { summary, payload } => {
                    assert_eq!(summary.as_deref(), Some("Future fact"));
                    let payload = payload.as_ref().expect("unknown block payload");
                    assert_eq!(payload["type"], "future_runtime_fact");
                    assert_eq!(payload["payload"]["alpha"], 1);
                    assert_eq!(payload["extra"], true);
                }
                other => panic!("expected unknown block, got {other:?}"),
            }
        }
        other => panic!("expected system notice, got {other:?}"),
    }
}

#[test]
fn test_system_notice_block_without_type_is_invalid() {
    let err = serde_json::from_value::<Message>(json!({
        "role": "system_notice",
        "kind": "generic",
        "blocks": [
            {
                "summary": "Malformed block"
            }
        ]
    }))
    .expect_err("missing block type should remain invalid");

    assert!(
        err.to_string().contains("missing system notice block type"),
        "unexpected error: {err}"
    );
}

#[test]
fn peer_terminal_notice_projection_does_not_default_missing_status() {
    let block = SystemNoticeBlock::Comms {
        kind: CommsNoticeKind::ResponseTerminal,
        direction: SystemNoticeDirection::Incoming,
        peer: Some(SystemNoticePeer {
            id: crate::comms::PeerId::new(),
            display_name: Some("Peer A".to_string()),
        }),
        sender_taint: None,
        request_id: Some("request-1".to_string()),
        intent: None,
        status: None,
        summary: None,
        payload: Some(json!({"ok": true})),
        content: Vec::new(),
        delivery_id: None,
        in_reply_to: None,
    };

    let projection = block.model_projection_text();
    assert!(
        !projection.contains("Status: completed"),
        "missing terminal status must not be projected as completed: {projection}"
    );
    assert!(
        !projection.contains("Status:"),
        "missing terminal status must remain absent from model projection: {projection}"
    );
    assert!(projection.contains("Request ID: request-1"));
    assert!(projection.contains("Result:"));
}

#[test]
fn comms_notice_kind_wire_tags_match_legacy_strings() {
    // Serialization must emit the exact strings persisted transcripts and SDK
    // schemas already carry. The canonical (non-prefixed) forms are the wire
    // contract.
    let cases = [
        (CommsNoticeKind::Message, "message"),
        (CommsNoticeKind::Request, "request"),
        (CommsNoticeKind::ResponseProgress, "response_progress"),
        (CommsNoticeKind::ResponseTerminal, "response_terminal"),
        (CommsNoticeKind::Lifecycle, "lifecycle"),
    ];
    for (kind, tag) in cases {
        assert_eq!(serde_json::to_value(&kind).unwrap(), json!(tag));
        let parsed: CommsNoticeKind = serde_json::from_value(json!(tag)).unwrap();
        assert_eq!(parsed, kind);
    }
}

#[test]
fn comms_notice_kind_peer_prefixed_tags_are_not_canonical_variants() {
    // The retired `peer_`-prefixed wire tags are no longer folded into the
    // canonical typed vocabulary; they degrade to the explicit `Other`
    // capture like any other unrecognized tag.
    for tag in [
        "peer_request",
        "peer_response_progress",
        "peer_response_terminal",
    ] {
        let parsed: CommsNoticeKind = serde_json::from_value(json!(tag)).unwrap();
        assert_eq!(parsed, CommsNoticeKind::Other(tag.to_string()));
    }
}

#[test]
fn comms_notice_kind_unknown_round_trips_via_other() {
    // A genuinely-unknown wire kind is captured explicitly (never a silent
    // fall-through) and round-trips back to its original string.
    let parsed: CommsNoticeKind = serde_json::from_value(json!("brand_new_kind")).unwrap();
    assert_eq!(parsed, CommsNoticeKind::Other("brand_new_kind".to_string()));
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        json!("brand_new_kind")
    );
}

#[test]
fn comms_notice_sender_taint_none_and_clean_are_distinct_but_render_identically() {
    // Pin: `None` (no declaration) and `Clean` (affirmative declaration) are
    // DISTINCT typed states that must never be coalesced by receivers, while
    // the model projection deliberately renders them identically - the typed
    // `sender_taint` field is the carrier of the three-way distinction and
    // only a DECLARED taint gets a model-visible marker.
    let block = |sender_taint: Option<crate::comms::SenderContentTaint>| SystemNoticeBlock::Comms {
        kind: CommsNoticeKind::Message,
        direction: SystemNoticeDirection::Incoming,
        peer: Some(SystemNoticePeer {
            id: crate::comms::PeerId::new(),
            display_name: Some("Peer A".to_string()),
        }),
        sender_taint,
        request_id: None,
        intent: None,
        status: None,
        summary: Some("Peer message".to_string()),
        payload: None,
        content: vec![ContentBlock::Text {
            text: "hello".to_string(),
        }],
        delivery_id: None,
        in_reply_to: None,
    };

    let undeclared = block(None);
    let clean = block(Some(crate::comms::SenderContentTaint::Clean));
    let tainted = block(Some(crate::comms::SenderContentTaint::Tainted));

    // Typed field stays distinct on the wire.
    let undeclared_wire = serde_json::to_value(&undeclared).unwrap();
    let clean_wire = serde_json::to_value(&clean).unwrap();
    let tainted_wire = serde_json::to_value(&tainted).unwrap();
    assert!(undeclared_wire.get("sender_taint").is_none());
    assert_eq!(clean_wire["sender_taint"], json!("clean"));
    assert_eq!(tainted_wire["sender_taint"], json!("tainted"));
    let undeclared_roundtrip: SystemNoticeBlock = serde_json::from_value(undeclared_wire).unwrap();
    let clean_roundtrip: SystemNoticeBlock = serde_json::from_value(clean_wire).unwrap();
    assert_ne!(undeclared_roundtrip, clean_roundtrip);

    // Model projection: None and Clean render identically; only Tainted
    // appends the marker.
    let undeclared_text = undeclared.model_projection_text();
    let clean_text = clean.model_projection_text();
    let tainted_text = tainted.model_projection_text();
    assert_eq!(undeclared_text, clean_text);
    assert!(!undeclared_text.contains("tainted"));
    assert!(
        tainted_text.contains("[sender declared this content tainted]"),
        "declared taint must be model-visible: {tainted_text}"
    );
    assert!(
        tainted_text.starts_with(&undeclared_text),
        "taint marker must be appended, not replace the projection"
    );
}

#[test]
fn comms_message_notice_renders_in_reply_to_after_the_delivery_id() {
    // A reply names the delivery it answers as an `In reply to` line after
    // its own `Delivery ID`; the declared-taint marker stays the last line.
    let delivery = crate::interaction::InteractionId(uuid::Uuid::from_u128(0x5e));
    let answered = crate::interaction::InteractionId(uuid::Uuid::from_u128(0x5f));
    let block = |in_reply_to, sender_taint| SystemNoticeBlock::Comms {
        kind: CommsNoticeKind::Message,
        direction: SystemNoticeDirection::Incoming,
        peer: Some(SystemNoticePeer {
            id: crate::comms::PeerId::new(),
            display_name: Some("Peer A".to_string()),
        }),
        sender_taint,
        request_id: None,
        intent: None,
        status: None,
        summary: Some("Peer message".to_string()),
        payload: None,
        content: vec![ContentBlock::Text {
            text: "hello".to_string(),
        }],
        delivery_id: Some(delivery),
        in_reply_to,
    };

    let without = block(None, None).model_projection_text();
    let with = block(Some(answered), None).model_projection_text();
    assert!(!without.contains("In reply to"), "{without}");
    assert_eq!(with, format!("{without}\nIn reply to: {answered}"));
    let tainted = block(
        Some(answered),
        Some(crate::comms::SenderContentTaint::Tainted),
    )
    .model_projection_text();
    assert_eq!(
        tainted,
        format!("{with}\n[sender declared this content tainted]")
    );

    // The field rides the wire only when present, and round-trips.
    let wire = serde_json::to_value(block(Some(answered), None)).unwrap();
    assert_eq!(wire["in_reply_to"], json!(answered.to_string()));
    assert!(
        serde_json::to_value(block(None, None))
            .unwrap()
            .get("in_reply_to")
            .is_none()
    );
    let decoded: SystemNoticeBlock = serde_json::from_value(wire).unwrap();
    assert!(matches!(
        decoded,
        SystemNoticeBlock::Comms {
            in_reply_to: Some(id),
            ..
        } if id == answered
    ));
}

#[test]
fn comms_message_notice_renders_its_delivery_id_before_the_taint_marker() {
    // The id `reply_to_peer` takes as `reply_to` is model-visible on the
    // message notice it names; a notice without one renders as before, and
    // the declared-taint marker stays the last line.
    let delivery = crate::interaction::InteractionId(uuid::Uuid::from_u128(0x5e));
    let block = |delivery_id, sender_taint| SystemNoticeBlock::Comms {
        kind: CommsNoticeKind::Message,
        direction: SystemNoticeDirection::Incoming,
        peer: Some(SystemNoticePeer {
            id: crate::comms::PeerId::new(),
            display_name: Some("Peer A".to_string()),
        }),
        sender_taint,
        request_id: None,
        intent: None,
        status: None,
        summary: Some("Peer message".to_string()),
        payload: None,
        content: vec![ContentBlock::Text {
            text: "hello".to_string(),
        }],
        delivery_id,
        in_reply_to: None,
    };

    let without = block(None, None).model_projection_text();
    let with = block(Some(delivery), None).model_projection_text();
    assert!(!without.contains("Delivery ID"), "{without}");
    assert_eq!(with, format!("{without}\nDelivery ID: {delivery}"));

    let tainted = block(
        Some(delivery),
        Some(crate::comms::SenderContentTaint::Tainted),
    )
    .model_projection_text();
    assert_eq!(
        tainted,
        format!("{with}\n[sender declared this content tainted]")
    );

    // The field rides the wire only when present, and round-trips.
    let wire = serde_json::to_value(block(Some(delivery), None)).unwrap();
    assert_eq!(wire["delivery_id"], json!(delivery.to_string()));
    assert!(
        serde_json::to_value(block(None, None))
            .unwrap()
            .get("delivery_id")
            .is_none()
    );
    let decoded: SystemNoticeBlock = serde_json::from_value(wire).unwrap();
    assert!(matches!(
        decoded,
        SystemNoticeBlock::Comms { delivery_id: Some(id), .. } if id == delivery
    ));
}

#[test]
fn comms_block_round_trips_through_wire_with_typed_peer_id() {
    // The peer routing identity is typed but serializes as a hyphenated UUID
    // string on the wire, so persisted transcripts stay byte-stable.
    let peer_id = crate::comms::PeerId::new();
    let block = SystemNoticeBlock::Comms {
        kind: CommsNoticeKind::Request,
        direction: SystemNoticeDirection::Incoming,
        peer: Some(SystemNoticePeer {
            id: peer_id,
            display_name: Some("Analyst".to_string()),
        }),
        sender_taint: None,
        request_id: Some("request-9".to_string()),
        intent: Some("checksum".to_string()),
        status: None,
        summary: None,
        payload: None,
        content: Vec::new(),
        delivery_id: None,
        in_reply_to: None,
    };

    let value = serde_json::to_value(&block).unwrap();
    assert_eq!(value["type"], "comms");
    assert_eq!(value["kind"], "request");
    assert_eq!(value["peer"]["id"], json!(peer_id.as_str()));

    let parsed: SystemNoticeBlock = serde_json::from_value(value).unwrap();
    assert_eq!(parsed, block);
}

#[test]
fn system_notice_explicit_null_payloads_round_trip_without_becoming_absent() {
    let blocks = [
        SystemNoticeBlock::Comms {
            kind: CommsNoticeKind::ResponseTerminal,
            direction: SystemNoticeDirection::Incoming,
            peer: None,
            sender_taint: None,
            request_id: Some("request-null".to_string()),
            intent: None,
            status: Some("Completed".to_string()),
            summary: Some("Peer response terminal".to_string()),
            payload: Some(Value::Null),
            content: Vec::new(),
            delivery_id: None,
            in_reply_to: None,
        },
        SystemNoticeBlock::ExternalEvent {
            source: "connector".to_string(),
            event_type: "nullable".to_string(),
            summary: None,
            body: None,
            payload: Some(Value::Null),
            content: Vec::new(),
        },
        SystemNoticeBlock::RuntimeNotice {
            category: "nullable".to_string(),
            detail: None,
            payload: Some(Value::Null),
            content: Vec::new(),
        },
        SystemNoticeBlock::Unknown {
            summary: None,
            payload: Some(Value::Null),
        },
    ];

    for block in blocks {
        let encoded = serde_json::to_value(&block).expect("serialize explicit-null notice");
        assert!(
            encoded.get("payload").is_some_and(Value::is_null),
            "explicit null must be present on the wire: {encoded}"
        );
        let decoded: SystemNoticeBlock =
            serde_json::from_value(encoded.clone()).expect("deserialize explicit-null notice");
        assert_eq!(
            decoded, block,
            "present JSON null must remain distinct from an absent payload"
        );
        assert_eq!(
            serde_json::to_value(decoded).expect("re-serialize explicit-null notice"),
            encoded,
            "notice bytes must be stable across the typed persistence round trip"
        );
    }
}

#[test]
fn runtime_notice_content_is_optional_typed_and_projected() {
    // Without content the block keeps its former wire shape and projection.
    let bare = SystemNoticeBlock::RuntimeNotice {
        category: "consent_attempt".to_string(),
        detail: Some("detail line".to_string()),
        payload: Some(json!({"payload_marker": "never-projected"})),
        content: Vec::new(),
    };
    let encoded = serde_json::to_value(&bare).expect("serialize bare notice");
    assert!(
        encoded.get("content").is_none(),
        "empty content stays off the wire: {encoded}"
    );
    let decoded: SystemNoticeBlock = serde_json::from_value(json!({
        "type": "runtime_notice",
        "category": "consent_attempt",
        "detail": "detail line",
        "payload": {"payload_marker": "never-projected"},
    }))
    .expect("a notice without content decodes");
    assert_eq!(decoded, bare);
    assert_eq!(bare.model_projection_text(), "detail line");

    // Typed content round-trips; its text follows the detail, the payload
    // is never projected, and its media is visible to capability checks.
    let rich = SystemNoticeBlock::RuntimeNotice {
        category: "consent_attempt".to_string(),
        detail: Some("detail line".to_string()),
        payload: Some(json!({"payload_marker": "never-projected"})),
        content: vec![
            ContentBlock::Text {
                text: "result text".to_string(),
            },
            ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: ImageData::Inline {
                    data: "iVBOR...".to_string(),
                },
            },
        ],
    };
    let encoded = serde_json::to_value(&rich).expect("serialize rich notice");
    let decoded: SystemNoticeBlock =
        serde_json::from_value(encoded.clone()).expect("deserialize rich notice");
    assert_eq!(decoded, rich);
    assert_eq!(
        serde_json::to_value(&decoded).expect("re-serialize rich notice"),
        encoded
    );
    assert_eq!(
        rich.model_projection_text(),
        "detail line\nresult text\n[image: image/png]"
    );
    let with_media = SystemNoticeMessage::with_block(SystemNoticeKind::Generic, None, rich);
    assert!(with_media.has_images());
    assert!(
        !with_media
            .model_projection_text()
            .contains("never-projected")
    );
    assert!(!SystemNoticeMessage::with_block(SystemNoticeKind::Generic, None, bare).has_images());
}

#[test]
fn runtime_notice_lead_text_leaves_its_content_to_ordered_lowering() {
    let skill = ContentBlock::SkillContext {
        skill_key: crate::skills::SkillKey::new(
            crate::skills::SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap(),
            crate::skills::SkillName::parse("email").unwrap(),
        ),
        text: "skill body".to_string(),
    };
    let notice = SystemNoticeMessage::with_block(
        SystemNoticeKind::Generic,
        Some("Correlated outcome".to_string()),
        SystemNoticeBlock::RuntimeNotice {
            category: "consent_attempt".to_string(),
            detail: Some("call-1".to_string()),
            payload: None,
            content: vec![
                ContentBlock::Text {
                    text: "first".to_string(),
                },
                ContentBlock::structured(&json!({"rows": 2})).unwrap(),
                skill,
            ],
        },
    );
    // Providers send this, then lower each content block once, in order.
    assert_eq!(
        notice.model_projection_lead_text(),
        "Correlated outcome\ncall-1"
    );
    // Text-only consumers get the content's text in place, once.
    assert_eq!(
        notice.model_projection_text(),
        "Correlated outcome\ncall-1\nfirst\n{\"rows\":2}\nskill body"
    );
    // Other notices keep one projection for both.
    let plain = SystemNoticeMessage::new(SystemNoticeKind::Generic, "plain notice");
    assert_eq!(
        plain.model_projection_lead_text(),
        plain.model_projection_text()
    );
}

#[test]
fn canonical_raw_json_sorts_nested_objects_and_checks_reserved_keys_after_sorting() {
    let raw = RawValue::from_string(
        r#"{"z":[{"z":1,"a":"line\nα"},null],"a":{"z":false,"a":-0.0}}"#.into(),
    )
    .unwrap();
    assert_eq!(
        canonicalize_raw_json(&raw).unwrap().get(),
        r#"{"a":{"a":-0.0,"z":false},"z":[{"a":"line\nα","z":1},null]}"#
    );

    // Valid on input, but the reserved key moves into first position.
    let reserved = RawValue::from_string(
        r#"{"rows":[{"id":1,"$serde_json::private::RawValue":"[]"}]}"#.into(),
    )
    .unwrap();
    assert!(canonicalize_raw_json(&reserved).is_err());
}

#[test]
fn canonical_raw_json_borrows_only_byte_stable_payloads() {
    let wrap =
        |item: &str| RawValue::from_string(format!(r#"["{}",{}]"#, "α".repeat(130), item)).unwrap();
    let sorted = wrap(
        r#"{"a":[0,-1,-9223372036854775808,18446744073709551615,true,false,null],"b":{"α":"🦊"}}"#,
    );
    assert!(matches!(
        canonical_raw_value(&sorted).unwrap(),
        Cow::Borrowed(_)
    ));
    assert_eq!(canonicalize_raw_json(&sorted).unwrap().get(), sorted.get());

    for item in [
        r#"{"a":0, "b":2}"#,
        r#"{"b":1,"a":2}"#,
        r#"{"a":{"x":1,"x":2}}"#,
        r#"{"a":"\u0061"}"#,
        r#"{"a":1,"b":-0}"#,
        r#"{"a":1,"b":1.0}"#,
        r#"{"a":1,"b":-1.4182625540591977e+106}"#,
        r#"{"a":18446744073709551616}"#,
        r#"{"a":1,"b":{"z":0,"$serde_json::private::RawValue":"[]"}}"#,
    ] {
        let raw = wrap(item);
        assert!(!is_compact_json(&raw), "{item}");
        let mut value: Value = serde_json::from_str(raw.get()).unwrap();
        value.sort_all_objects();
        let expected = serde_json::value::to_raw_value(&value);
        let observed = canonicalize_raw_json(&raw);
        let bytes = |result: Result<Box<RawValue>, serde_json::Error>| {
            result
                .map(|v| v.get().to_owned())
                .map_err(|e| e.to_string())
        };
        assert_eq!(bytes(observed), bytes(expected), "{item}");
    }
}

/// A tool's structured result is built from a value, whose keys are written
/// in sorted order, and the JSON layer refuses text in which an object's
/// first key is its own reserved one. So a result in which that key would
/// stand first is refused where the result is built, before anything of it
/// is kept, and a result that is taken reads back as it was written: with
/// the key behind one that sorts before it, under another name of the
/// namespace, or only resembled.
#[test]
fn a_structured_result_with_the_json_layers_own_key_is_refused_or_reads_back() {
    for refused in [
        json!({ "$serde_json::private::RawValue": "{}" }),
        json!({ "rows": 2, "$serde_json::private::RawValue": "{}" }),
        json!({ "rows": [{ "id": 1, "$serde_json::private::RawValue": "[1]" }] }),
    ] {
        assert!(
            ContentBlock::structured(&refused).is_err(),
            "{refused}: refused where the result is built"
        );
    }

    for taken in [
        json!({ "!rows": 2, "$serde_json::private::RawValue": "{}" }),
        json!({ "rows": 2, "$serde_json::private::Other": 1 }),
        json!({ "$serde_json": 1, "$serde_json::private": 2 }),
        json!({ "text": "$serde_json::private::RawValue" }),
    ] {
        let block = ContentBlock::structured(&taken)
            .unwrap_or_else(|error| panic!("{taken}: taken where the result is built: {error}"));
        let message = Message::tool_results(vec![ToolResult::with_blocks(
            "tc_1".to_string(),
            vec![block],
            false,
        )]);
        let written = serde_json::to_string(&message)
            .unwrap_or_else(|error| panic!("{taken}: the message is written: {error}"));
        let read: Message = serde_json::from_str(&written)
            .unwrap_or_else(|error| panic!("{taken}: the message reads back: {error}"));
        let Message::ToolResults { results, .. } = read else {
            panic!("{taken}: a tool results message reads back as one");
        };
        let data = results[0].content[0]
            .structured_data()
            .unwrap_or_else(|| panic!("{taken}: the block reads back as structured content"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(data.get()).unwrap(),
            taken,
            "the result reads back as it was written"
        );
    }
}

#[test]
fn test_tool_call_serialization() {
    let tool_call = ToolCall::new(
        "tc_abc123".to_string(),
        "read_file".to_string(),
        json!({"path": "/tmp/test.txt"}),
    );

    let json = serde_json::to_string(&tool_call).unwrap();
    let parsed: ToolCall = serde_json::from_str(&json).unwrap();

    assert_eq!(parsed.id, "tc_abc123");
    assert_eq!(parsed.name, "read_file");
    assert_eq!(parsed.args["path"], "/tmp/test.txt");
}

#[test]
fn test_tool_result_serialization() {
    let result = ToolResult::new(
        "tc_abc123".to_string(),
        "File contents here".to_string(),
        false,
    );

    let json = serde_json::to_string(&result).unwrap();
    let parsed: ToolResult = serde_json::from_str(&json).unwrap();

    assert_eq!(parsed.tool_use_id, "tc_abc123");
    assert_eq!(parsed.text_content(), "File contents here");
    assert!(!parsed.is_error);

    // Error result
    let error_result = ToolResult::new(
        "tc_abc124".to_string(),
        "Permission denied".to_string(),
        true,
    );

    let json = serde_json::to_string(&error_result).unwrap();
    let parsed: ToolResult = serde_json::from_str(&json).unwrap();
    assert!(parsed.is_error);
}

#[test]
fn host_metadata_is_optional_and_round_trips_opaque_protocol_data() {
    let legacy = json!({"tool_use_id": "call", "content": "visible", "is_error": false});
    let mut result: ToolResult = serde_json::from_value(legacy.clone()).unwrap();
    assert!(result.host_metadata.is_empty());
    assert_eq!(serde_json::to_value(&result).unwrap(), legacy);
    result.host_metadata.insert(
        "example.test/app".into(),
        json!({
            "private": "HOST_ONLY_SECRET", "nested": {"result": [1, null, true]}
        }),
    );
    let restored: ToolResult =
        serde_json::from_value(serde_json::to_value(&result).unwrap()).unwrap();
    assert_eq!(restored, result);
    assert_eq!(restored.text_content(), "visible");
}

#[test]
fn tool_audience_defaults_to_model_and_round_trips_explicit_callers() {
    let plain = ToolDef::new("tool", "tool", json!({"type": "object"}));
    let plain_wire = serde_json::to_value(&plain).unwrap();
    assert!(plain_wire.get("audience").is_none());
    let restored: ToolDef = serde_json::from_value(plain_wire).unwrap();
    assert_eq!(restored.audience, ToolAudience::Model);
    assert!(restored.audience.allows_model());
    assert!(!restored.audience.allows_app());
    for audience in [
        ToolAudience::App,
        ToolAudience::ModelAndApp,
        ToolAudience::Hidden,
    ] {
        let tool = plain.clone().with_audience(audience);
        let restored: ToolDef =
            serde_json::from_value(serde_json::to_value(tool).unwrap()).unwrap();
        assert_eq!(restored.audience, audience);
        assert_eq!(
            restored.audience.allows_app(),
            audience != ToolAudience::Hidden
        );
        assert_eq!(
            restored.audience.allows_model(),
            audience == ToolAudience::ModelAndApp
        );
    }
}

#[test]
fn content_blocks_text_only_serializes_as_plain_string() {
    // TRIPWIRE (KEEP_FUNCTIONAL): `content_blocks_serde` keeps its
    // string-accepting deserialize arm ONLY because the serializer still emits
    // text-only content as a plain JSON string (round-trip symmetry). If this
    // test trips because serialization moved to always-array, the
    // string-accepting deserialize arm has become a legacy fold and must be
    // deleted along with this test.
    let tool_result = ToolResult::new("tc_1".to_string(), "just text".to_string(), false);
    let value = serde_json::to_value(&tool_result).unwrap();
    assert!(
        value["content"].is_string(),
        "text-only ToolResult content must serialize as a plain JSON string, got: {}",
        value["content"]
    );
    assert_eq!(value["content"], json!("just text"));

    let user = UserMessage::text("hello");
    let value = serde_json::to_value(&user).unwrap();
    assert!(
        value["content"].is_string(),
        "text-only UserMessage content must serialize as a plain JSON string, got: {}",
        value["content"]
    );
    assert_eq!(value["content"], json!("hello"));
}

#[test]
fn test_tool_result_from_tool_call() {
    let tool_call = ToolCall::new("tc_123".to_string(), "test_tool".to_string(), json!({}));

    let result = ToolResult::from_tool_call(&tool_call, "output".to_string(), false);

    assert_eq!(result.tool_use_id, "tc_123");
    assert_eq!(result.text_content(), "output");
    assert!(!result.is_error);
}

#[test]
fn test_stop_reason_mapping() {
    // All variants should serialize to snake_case
    let reasons = vec![
        (StopReason::EndTurn, "end_turn"),
        (StopReason::ToolUse, "tool_use"),
        (StopReason::MaxTokens, "max_tokens"),
        (StopReason::StopSequence, "stop_sequence"),
        (StopReason::ContentFilter, "content_filter"),
        (StopReason::Cancelled, "cancelled"),
        (StopReason::Refusal, "refusal"),
        (StopReason::PauseTurn, "pause_turn"),
        (StopReason::ContextWindowExceeded, "context_window_exceeded"),
    ];

    for (reason, expected_str) in reasons {
        let json = serde_json::to_value(reason).unwrap();
        assert_eq!(json.as_str().unwrap(), expected_str);

        // Roundtrip
        let parsed: StopReason = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, reason);
    }
}

#[test]
fn test_usage_accumulation() {
    let mut total = Usage::default();

    let turn1 = Usage {
        input_tokens: 100,
        output_tokens: 50,
        cache_creation_tokens: Some(10),
        cache_read_tokens: None,
        reasoning_tokens: None,
        provider_accounting: None,
    };

    let turn2 = Usage {
        input_tokens: 150,
        output_tokens: 75,
        cache_creation_tokens: None,
        cache_read_tokens: Some(10),
        reasoning_tokens: None,
        provider_accounting: None,
    };

    total.add(&turn1);
    assert_eq!(total.input_tokens, 100);
    assert_eq!(total.output_tokens, 50);
    assert_eq!(total.cache_creation_tokens, Some(10));
    assert_eq!(total.cache_read_tokens, None);
    assert_eq!(total.reasoning_tokens, None);

    total.add(&turn2);
    assert_eq!(total.input_tokens, 250);
    assert_eq!(total.output_tokens, 125);
    // A detail counter missing on one side counts as zero there, and stays
    // `None` only while no side has reported it.
    assert_eq!(total.cache_creation_tokens, Some(10));
    assert_eq!(total.cache_read_tokens, Some(10));
    assert_eq!(total.reasoning_tokens, None);
    assert_eq!(total.total_tokens(), 375);
}

#[test]
fn cumulative_usage_uses_normalized_presented_total_not_cache_details() {
    let turn = TurnUsage::new(
        Usage {
            input_tokens: 10,
            output_tokens: 7,
            cache_creation_tokens: Some(20),
            cache_read_tokens: Some(30),
            reasoning_tokens: None,
            provider_accounting: None,
        },
        crate::ProviderTokenAccounting::anthropic("claude-test", 10, 20, 30),
    );
    let mut cumulative = CumulativeUsage::default();
    cumulative.add_turn(&turn);

    assert_eq!(cumulative.input_tokens, 60);
    assert_eq!(cumulative.output_tokens, 7);
    // Anthropic's cache components are disjoint parts of the presented
    // total, so the cumulative cache counters are subsets of input.
    assert_eq!(cumulative.cache_creation_tokens, Some(20));
    assert_eq!(cumulative.cache_read_tokens, Some(30));
}

/// Recorded GPT-5.6 Responses `response.completed` usage (from a live
/// gpt-5.6-luna request): OpenAI's `input_tokens` already includes the cached
/// subset, and reasoning is a subset of output.
fn recorded_openai_turn(
    input: u64,
    cached: u64,
    cache_write: u64,
    output: u64,
    reasoning: u64,
) -> TurnUsage {
    TurnUsage::new(
        Usage {
            input_tokens: input,
            output_tokens: output,
            cache_creation_tokens: Some(cache_write),
            cache_read_tokens: Some(cached),
            reasoning_tokens: Some(reasoning),
            provider_accounting: None,
        },
        crate::ProviderTokenAccounting::openai("gpt-test", input),
    )
}

#[test]
fn cumulative_usage_sums_openai_cache_and_reasoning_as_subsets() {
    let mut cumulative = CumulativeUsage::default();
    cumulative.add_turn(&recorded_openai_turn(7272, 0, 7269, 143, 39));
    cumulative.add_turn(&recorded_openai_turn(7454, 7269, 182, 140, 30));
    cumulative.add_turn(&recorded_openai_turn(13269, 7451, 5815, 126, 38));

    assert_eq!(cumulative.input_tokens, 27995);
    assert_eq!(cumulative.output_tokens, 409);
    assert_eq!(cumulative.cache_read_tokens, Some(14720));
    assert_eq!(cumulative.cache_creation_tokens, Some(13266));
    assert_eq!(cumulative.reasoning_tokens, Some(107));
    assert_eq!(cumulative.total_tokens(), 27995 + 409);
}

#[test]
fn cumulative_usage_clamps_detail_counters_to_their_parent_totals() {
    // A misreporting adapter cannot break the subset invariant.
    let mut cumulative = CumulativeUsage::default();
    cumulative.add_turn(&recorded_openai_turn(100, 500, 700, 10, 90));
    assert_eq!(cumulative.cache_read_tokens, Some(100));
    // Reads and writes are disjoint parts of input: writes get what reads
    // leave, so reads + writes never exceed input.
    assert_eq!(cumulative.cache_creation_tokens, Some(0));
    let mut split = CumulativeUsage::default();
    split.add_turn(&recorded_openai_turn(100, 60, 70, 10, 5));
    assert_eq!(split.cache_read_tokens, Some(60));
    assert_eq!(split.cache_creation_tokens, Some(40));
    assert_eq!(cumulative.reasoning_tokens, Some(10));
}

#[test]
fn cumulative_usage_keeps_absent_detail_counters_absent() {
    let turn = TurnUsage::new(
        Usage {
            input_tokens: 40,
            output_tokens: 5,
            ..Default::default()
        },
        crate::ProviderTokenAccounting::openai("gpt-test", 40),
    );
    let mut cumulative = CumulativeUsage::default();
    cumulative.add_turn(&turn);
    assert_eq!(cumulative.cache_read_tokens, None);
    assert_eq!(cumulative.cache_creation_tokens, None);
    assert_eq!(cumulative.reasoning_tokens, None);
    let json = serde_json::to_value(cumulative.as_usage()).unwrap();
    assert!(json.get("reasoning_tokens").is_none());
}

#[test]
fn cumulative_delta_since_subtracts_every_counter_and_rejects_regression() {
    let mut earlier = CumulativeUsage::default();
    earlier.add_turn(&recorded_openai_turn(7272, 0, 7269, 143, 39));
    let mut later = earlier.clone();
    later.add_turn(&recorded_openai_turn(7454, 7269, 182, 140, 30));

    let delta = later
        .as_usage()
        .cumulative_delta_since(earlier.as_usage())
        .expect("monotone snapshots");
    assert_eq!(delta.input_tokens, 7454);
    assert_eq!(delta.output_tokens, 140);
    assert_eq!(delta.cache_read_tokens, Some(7269));
    assert_eq!(delta.cache_creation_tokens, Some(182));
    assert_eq!(delta.reasoning_tokens, Some(30));

    assert_eq!(
        earlier.as_usage().cumulative_delta_since(later.as_usage()),
        None
    );
    // A detail counter absent from the earlier snapshot counts as zero.
    let fresh = Usage::default();
    let from_zero = later.as_usage().cumulative_delta_since(&fresh).unwrap();
    assert_eq!(from_zero.cache_read_tokens, Some(7269));
}

#[test]
fn test_run_result_json_schema() {
    let result = RunResult {
        reasoning_effort: None,
        text: "Task completed".to_string(),
        session_id: SessionId::new(),
        usage: Usage {
            input_tokens: 1000,
            output_tokens: 500,
            cache_creation_tokens: None,
            cache_read_tokens: None,
            reasoning_tokens: None,
            provider_accounting: None,
        },
        turns: 3,
        tool_calls: 5,
        terminal_cause_kind: None,
        structured_output: None,
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
        run_usage: None,
        request_usage: Vec::new(),
    };

    let json = serde_json::to_value(&result).unwrap();

    assert_eq!(json["text"], "Task completed");
    assert!(json["session_id"].is_string());
    assert_eq!(json["usage"]["input_tokens"], 1000);
    assert_eq!(json["usage"]["output_tokens"], 500);
    assert_eq!(json["turns"], 3);
    assert_eq!(json["tool_calls"], 5);

    // Roundtrip
    let parsed: RunResult = serde_json::from_value(json).unwrap();
    assert_eq!(parsed.text, "Task completed");
    assert_eq!(parsed.turns, 3);
}

#[test]
fn test_tool_def_serialization() {
    #[derive(schemars::JsonSchema)]
    #[allow(dead_code)]
    struct TestToolDefInput {
        arg1: String,
    }

    let tool_def = ToolDef {
        audience: Default::default(),
        name: "test_tool".into(),
        description: "A test tool".to_string(),
        input_schema: schema_for::<TestToolDefInput>(),
        provenance: None,
    };

    let json = serde_json::to_string(&tool_def).unwrap();
    let parsed: ToolDef = serde_json::from_str(&json).unwrap();

    assert_eq!(parsed.name, "test_tool");
    assert_eq!(parsed.description, "A test tool");
    assert_eq!(parsed.input_schema["type"], "object");
    assert_eq!(parsed.input_schema["required"], json!(["arg1"]));

    let value = serde_json::to_value(&tool_def).unwrap();
    let keys = value
        .as_object()
        .expect("ToolDef must serialize as an object")
        .keys()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        keys,
        ["description", "input_schema", "name"]
            .into_iter()
            .map(str::to_string)
            .collect(),
        "internal execution metadata must never enter provider-facing ToolDef"
    );
}

#[test]
fn test_tool_def_empty_schema_serialization() {
    #[derive(schemars::JsonSchema)]
    struct EmptyObject {}

    let tool_def = ToolDef {
        audience: Default::default(),
        name: "empty_tool".into(),
        description: "An empty tool".to_string(),
        input_schema: schema_for::<EmptyObject>(),
        provenance: None,
    };

    let json = serde_json::to_string(&tool_def).unwrap();
    let parsed: ToolDef = serde_json::from_str(&json).unwrap();

    assert_eq!(parsed.name, "empty_tool");
    assert_eq!(parsed.input_schema["type"], "object");
    assert_eq!(parsed.input_schema["required"], json!([]));
}

#[test]
fn test_artifact_ref_serialization() {
    let artifact = ArtifactRef {
        id: "artifact_123".to_string(),
        session_id: SessionId::new(),
        size_bytes: 1024,
        ttl_seconds: Some(3600),
        version: 1,
    };

    let json = serde_json::to_string(&artifact).unwrap();
    let parsed: ArtifactRef = serde_json::from_str(&json).unwrap();

    assert_eq!(parsed.id, "artifact_123");
    assert_eq!(parsed.size_bytes, 1024);
    assert_eq!(parsed.ttl_seconds, Some(3600));
    assert_eq!(parsed.version, 1);

    // Without TTL
    let permanent = ArtifactRef {
        id: "artifact_456".to_string(),
        session_id: SessionId::new(),
        size_bytes: 2048,
        ttl_seconds: None,
        version: 1,
    };

    let json = serde_json::to_value(&permanent).unwrap();
    assert!(!json.as_object().unwrap().contains_key("ttl_seconds"));
}

#[test]
fn test_session_checkpoint_empty() {
    // Empty session should serialize correctly
    let messages: Vec<Message> = vec![];
    let json = serde_json::to_string(&messages).unwrap();
    assert_eq!(json, "[]");

    let parsed: Vec<Message> = serde_json::from_str(&json).unwrap();
    assert!(parsed.is_empty());
}

#[test]
fn test_session_checkpoint_complex() {
    // Complex session with 50+ messages
    let mut messages = Vec::new();

    // Add system message
    messages.push(Message::System(SystemMessage::new(
        "You are a helpful coding assistant.",
    )));

    // Add 25 user/assistant pairs with tool calls
    for i in 0..25 {
        messages.push(Message::User(UserMessage::text(format!("Request {i}"))));

        if i % 3 == 0 {
            // With tool calls
            messages.push(Message::BlockAssistant(BlockAssistantMessage {
                blocks: vec![
                    AssistantBlock::Text {
                        text: format!("Let me help with request {i}"),
                        meta: None,
                    },
                    AssistantBlock::ToolUse {
                        id: format!("tc_{i}"),
                        name: "test_tool".to_string(),
                        args: serde_json::value::RawValue::from_string(format!(
                            "{{\"index\":{i}}}"
                        ))
                        .expect("valid args"),
                        meta: None,
                    },
                ],
                stop_reason: Some(StopReason::ToolUse),
                identity: crate::types::TranscriptMessageIdentity::default(),
                created_at: message_timestamp_now(),
                assistant_message_id: None,
            }));

            messages.push(Message::tool_results(vec![ToolResult::new(
                format!("tc_{i}"),
                format!("Tool result for {i}"),
                false,
            )]));

            messages.push(Message::BlockAssistant(BlockAssistantMessage {
                blocks: vec![AssistantBlock::Text {
                    text: format!("Completed request {i} with tool result"),
                    meta: None,
                }],
                stop_reason: Some(StopReason::EndTurn),
                identity: crate::types::TranscriptMessageIdentity::default(),
                created_at: message_timestamp_now(),
                assistant_message_id: None,
            }));
        } else {
            // Without tool calls
            messages.push(Message::BlockAssistant(BlockAssistantMessage {
                blocks: vec![AssistantBlock::Text {
                    text: format!("Response to request {i}"),
                    meta: None,
                }],
                stop_reason: Some(StopReason::EndTurn),
                identity: crate::types::TranscriptMessageIdentity::default(),
                created_at: message_timestamp_now(),
                assistant_message_id: None,
            }));
        }
    }

    assert!(messages.len() >= 50, "Should have at least 50 messages");

    // Serialize and deserialize
    let json = serde_json::to_string(&messages).unwrap();
    let parsed: Vec<Message> = serde_json::from_str(&json).unwrap();

    assert_eq!(messages.len(), parsed.len());

    // Verify first and last messages
    match &parsed[0] {
        Message::System(s) => assert!(s.content.contains("helpful")),
        _ => panic!("First message should be System"),
    }
}

#[test]
fn test_session_meta_timestamps() {
    use chrono::{DateTime, Utc};

    // Timestamps should be ISO8601 compatible
    let now = std::time::SystemTime::now();
    let datetime: DateTime<Utc> = now.into();
    let iso_string = datetime.to_rfc3339();

    // Should parse back
    let parsed = DateTime::parse_from_rfc3339(&iso_string).unwrap();
    assert_eq!(datetime.timestamp(), parsed.timestamp());
}

#[test]
fn test_output_schema_new() -> Result<(), Box<dyn std::error::Error>> {
    let schema = json!({
        "type": "object",
        "properties": {
            "name": {"type": "string"},
            "age": {"type": "integer"}
        },
        "required": ["name", "age"]
    });

    let output_schema = OutputSchema::new(schema.clone())?;

    assert_eq!(output_schema.schema.as_value(), &schema);
    assert!(output_schema.name.is_none());
    assert!(!output_schema.strict);
    Ok(())
}

#[test]
fn test_output_schema_with_name() -> Result<(), Box<dyn std::error::Error>> {
    let schema = json!({"type": "string"});
    let output_schema = OutputSchema::new(schema)?.with_name("my_output");

    assert_eq!(output_schema.name, Some("my_output".to_string()));
    Ok(())
}

#[test]
fn test_output_schema_strict() -> Result<(), Box<dyn std::error::Error>> {
    let schema = json!({"type": "string"});
    let output_schema = OutputSchema::new(schema)?.strict();

    assert!(output_schema.strict);
    Ok(())
}

#[test]
fn test_output_schema_serde_roundtrip() -> Result<(), Box<dyn std::error::Error>> {
    let schema = json!({
        "type": "object",
        "properties": {"field": {"type": "string"}}
    });
    let output_schema = OutputSchema::new(schema.clone())?
        .with_name("test_schema")
        .strict();

    let json = serde_json::to_string(&output_schema).unwrap();
    let parsed: OutputSchema = serde_json::from_str(&json).unwrap();

    let mut expected = schema;
    expected["required"] = json!([]);
    assert_eq!(parsed.schema.as_value(), &expected);
    assert_eq!(parsed.name, Some("test_schema".to_string()));
    assert!(parsed.strict);
    Ok(())
}

#[test]
fn test_output_schema_serde_skip_none_name() -> Result<(), Box<dyn std::error::Error>> {
    let schema = json!({"type": "string"});
    let output_schema = OutputSchema::new(schema)?;

    let json = serde_json::to_value(&output_schema).unwrap();

    // name should be skipped when None
    assert!(json.get("name").is_none() || json.get("name") == Some(&Value::Null));
    Ok(())
}

#[test]
fn test_output_schema_deserialize_wrapper() -> Result<(), Box<dyn std::error::Error>> {
    let input = json!({
        "schema": {"type": "object"},
        "name": "wrapped",
        "strict": true,
        "compat": "lossy",
        "format": "meerkat_v1"
    });
    let parsed: OutputSchema = serde_json::from_value(input)?;
    assert_eq!(parsed.name, Some("wrapped".to_string()));
    assert!(parsed.strict);
    Ok(())
}

#[test]
fn test_output_schema_deserialize_raw() -> Result<(), Box<dyn std::error::Error>> {
    let input = json!({"type": "object"});
    let parsed: OutputSchema = serde_json::from_value(input)?;
    assert!(parsed.name.is_none());
    assert_eq!(parsed.schema.as_value()["type"], "object");
    Ok(())
}

#[test]
fn test_output_schema_deserialize_raw_with_schema_key() -> Result<(), Box<dyn std::error::Error>> {
    let input = json!({
        "type": "object",
        "schema": {"type": "string"},
        "properties": {"value": {"type": "string"}}
    });
    let parsed: OutputSchema = serde_json::from_value(input)?;
    assert!(parsed.name.is_none());
    assert_eq!(parsed.schema.as_value()["type"], "object");
    Ok(())
}

#[test]
fn test_output_schema_from_type() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(Debug, Clone, serde::Serialize, schemars::JsonSchema)]
    struct Payload {
        label: String,
        count: u32,
    }

    let output_schema = OutputSchema::from_type::<Payload>()?;
    let schema = output_schema.schema.as_value();

    assert_eq!(schema["type"], "object");
    assert!(schema["properties"]["label"].is_object());
    assert!(schema["properties"]["count"].is_object());
    Ok(())
}

#[test]
fn test_run_result_with_structured_output() {
    let result = RunResult {
        reasoning_effort: None,
        text: "Here's the structured data".to_string(),
        session_id: SessionId::new(),
        usage: Usage::default(),
        turns: 2,
        tool_calls: 0,
        terminal_cause_kind: None,
        structured_output: Some(json!({"name": "Alice", "age": 30})),
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
        run_usage: None,
        request_usage: Vec::new(),
    };

    let json = serde_json::to_value(&result).unwrap();
    assert_eq!(json["structured_output"]["name"], "Alice");
    assert_eq!(json["structured_output"]["age"], 30);

    // Roundtrip
    let parsed: RunResult = serde_json::from_value(json).unwrap();
    assert!(parsed.structured_output.is_some());
    assert_eq!(parsed.structured_output.unwrap()["name"], "Alice");
}

#[test]
fn test_run_result_without_structured_output_skips_field() {
    let result = RunResult {
        reasoning_effort: None,
        text: "Regular response".to_string(),
        session_id: SessionId::new(),
        usage: Usage::default(),
        turns: 1,
        tool_calls: 0,
        terminal_cause_kind: None,
        structured_output: None,
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
        run_usage: None,
        request_usage: Vec::new(),
    };

    let json = serde_json::to_value(&result).unwrap();

    // structured_output should be skipped when None
    assert!(
        json.get("structured_output").is_none()
            || json.get("structured_output") == Some(&Value::Null)
    );
    assert!(
        json.get("schema_warnings").is_none() || json.get("schema_warnings") == Some(&Value::Null)
    );
}

// ===========================================================================
// New tests for ordered transcript types (spec section 3.1)
// ===========================================================================

mod ordered_transcript_types {
    use super::*;
    use serde_json::value::RawValue;

    // -----------------------------------------------------------------------
    // ProviderMeta serialization round-trip tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_provider_meta_anthropic_roundtrip() {
        let meta = ProviderMeta::Anthropic {
            signature: "opaque_sig_abc123".to_string(),
        };

        let json = serde_json::to_string(&meta).unwrap();
        let parsed: ProviderMeta = serde_json::from_str(&json).unwrap();

        assert_eq!(meta, parsed);
        // Verify tagged enum structure
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["provider"], "anthropic");
        assert_eq!(value["signature"], "opaque_sig_abc123");
    }

    #[test]
    fn test_provider_meta_gemini_roundtrip() {
        let meta = ProviderMeta::Gemini {
            thought_signature: "gemini_thought_xyz".to_string(),
        };

        let json = serde_json::to_string(&meta).unwrap();
        let parsed: ProviderMeta = serde_json::from_str(&json).unwrap();

        assert_eq!(meta, parsed);
        // Verify tagged enum structure with camelCase rename
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["provider"], "gemini");
        assert_eq!(value["thoughtSignature"], "gemini_thought_xyz");
    }

    #[test]
    fn gemini_function_call_metadata_preserves_native_id_with_optional_signature() {
        for thought_signature in [None, Some("opaque-signature".to_string())] {
            let meta = ProviderMeta::GeminiFunctionCall {
                provider_id: "provider-call-1".into(),
                thought_signature: thought_signature.clone(),
            };
            let value = serde_json::to_value(&meta).unwrap();
            assert_eq!(value["provider"], "gemini_function_call");
            assert_eq!(value["provider_id"], "provider-call-1");
            assert!(value.get("id").is_none());
            assert_eq!(
                value.get("thoughtSignature").and_then(Value::as_str),
                thought_signature.as_deref()
            );
            assert_eq!(serde_json::from_value::<ProviderMeta>(value).unwrap(), meta);
        }
        // Old durable signature-only metadata still has exactly its old shape.
        let legacy = serde_json::json!({"provider": "gemini", "thoughtSignature": "old"});
        let parsed: ProviderMeta = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), legacy);
    }

    #[test]
    fn gemini_function_call_metadata_requires_provider_id() {
        for value in [
            serde_json::json!({"provider": "gemini_function_call"}),
            serde_json::json!({"provider": "gemini_function_call", "id": "native-call"}),
            serde_json::json!({"provider": "gemini_function_call", "id": "native-call", "thoughtSignature": "signature"}),
            serde_json::json!({"provider": "gemini_function_call", "provider_id": null}),
            serde_json::json!({"provider": "gemini_function_call", "provider_id": 7}),
        ] {
            assert!(serde_json::from_value::<ProviderMeta>(value).is_err());
        }
    }

    #[test]
    fn test_provider_meta_openai_roundtrip() {
        let meta = ProviderMeta::OpenAi {
            id: "reasoning_item_123".to_string(),
            encrypted_content: Some("encrypted_tokens_abc".to_string()),
            phase: Some("reasoning".to_string()),
            response_id: None,
        };

        let json = serde_json::to_string(&meta).unwrap();
        let parsed: ProviderMeta = serde_json::from_str(&json).unwrap();

        assert_eq!(meta, parsed);
        // Verify tagged enum structure
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["provider"], "open_ai");
        assert_eq!(value["id"], "reasoning_item_123");
        assert_eq!(value["encrypted_content"], "encrypted_tokens_abc");
        assert_eq!(value["phase"], "reasoning");
    }

    #[test]
    fn test_provider_meta_openai_without_encrypted_content() {
        let meta = ProviderMeta::OpenAi {
            id: "reasoning_item_456".to_string(),
            encrypted_content: None,
            phase: None,
            response_id: None,
        };

        let json = serde_json::to_string(&meta).unwrap();
        let value: Value = serde_json::from_str(&json).unwrap();

        // encrypted_content should be skipped when None
        assert!(
            value.get("encrypted_content").is_none()
                || value.get("encrypted_content") == Some(&Value::Null)
        );

        // Roundtrip still works
        let parsed: ProviderMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(meta, parsed);
    }

    #[test]
    fn test_provider_meta_openai_response_roundtrip() {
        let meta = ProviderMeta::OpenAiResponse {
            response_id: "resp_123".to_string(),
        };

        let json = serde_json::to_string(&meta).unwrap();
        let parsed: ProviderMeta = serde_json::from_str(&json).unwrap();

        assert_eq!(meta, parsed);
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["provider"], "open_ai_response");
        assert_eq!(value["response_id"], "resp_123");
    }

    // -----------------------------------------------------------------------
    // AssistantBlock serialization round-trip tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_assistant_block_text_roundtrip() {
        let block = AssistantBlock::Text {
            text: "Hello, world!".to_string(),
            meta: None,
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();

        assert_eq!(block, parsed);
        // Verify adjacently tagged enum structure
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["block_type"], "text");
        assert_eq!(value["data"]["text"], "Hello, world!");
    }

    #[test]
    fn test_assistant_block_text_with_gemini_meta() {
        let block = AssistantBlock::Text {
            text: "Response with signature".to_string(),
            meta: Some(Box::new(ProviderMeta::Gemini {
                thought_signature: "trailing_sig".to_string(),
            })),
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();

        assert_eq!(block, parsed);
    }

    #[test]
    fn test_assistant_block_reasoning_roundtrip() {
        let block = AssistantBlock::Reasoning {
            text: "Let me think about this...".to_string(),
            meta: Some(Box::new(ProviderMeta::Anthropic {
                signature: "thinking_sig_abc".to_string(),
            })),
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();

        assert_eq!(block, parsed);
        // Verify adjacently tagged enum structure
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["block_type"], "reasoning");
        assert_eq!(value["data"]["text"], "Let me think about this...");
        assert!(value["data"]["meta"].is_object());
    }

    #[test]
    fn test_assistant_block_reasoning_empty_text() {
        // OpenAI may have empty text with only encrypted_content
        let block = AssistantBlock::Reasoning {
            text: String::new(),
            meta: Some(Box::new(ProviderMeta::OpenAi {
                id: "reasoning_123".to_string(),
                encrypted_content: Some("encrypted".to_string()),
                phase: None,
                response_id: None,
            })),
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();

        assert_eq!(block, parsed);
    }

    #[test]
    fn reasoning_with_provider_metadata_counts_as_actionable_output() {
        let blocks = vec![AssistantBlock::Reasoning {
            text: String::new(),
            meta: Some(Box::new(ProviderMeta::OpenAi {
                id: "reasoning_123".to_string(),
                encrypted_content: Some("encrypted".to_string()),
                phase: None,
                response_id: None,
            })),
        }];

        assert!(
            crate::assistant_blocks_have_visible_or_actionable_output(&blocks),
            "reasoning-only completions with provider continuity metadata are valid output"
        );
    }

    #[test]
    fn empty_reasoning_without_metadata_is_not_actionable_output() {
        let blocks = vec![AssistantBlock::Reasoning {
            text: String::new(),
            meta: None,
        }];

        assert!(
            !crate::assistant_blocks_have_visible_or_actionable_output(&blocks),
            "empty reasoning without continuity metadata is still an empty completion"
        );
    }

    #[test]
    fn test_assistant_block_tool_use_roundtrip() {
        let args = RawValue::from_string(r#"{"path":"/tmp/test.txt"}"#.to_string()).unwrap();
        let block = AssistantBlock::ToolUse {
            id: "tool_123".to_string(),
            name: "read_file".into(),
            args,
            meta: None,
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();

        // Verify adjacently tagged enum structure
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["block_type"], "tool_use");
        assert_eq!(value["data"]["id"], "tool_123");
        assert_eq!(value["data"]["name"], "read_file");

        // Check args round-trip (compare as JSON values)
        match parsed {
            AssistantBlock::ToolUse { id, name, args, .. } => {
                assert_eq!(id, "tool_123");
                assert_eq!(name, "read_file");
                let args_value: Value = serde_json::from_str(args.get()).unwrap();
                assert_eq!(args_value["path"], "/tmp/test.txt");
            }
            _ => panic!("Expected ToolUse block"),
        }
    }

    fn assert_tool_use_message_roundtrip(
        raw_message: &Message,
        expected_args: &Value,
        expected_id: &str,
    ) {
        match raw_message {
            Message::BlockAssistant(parsed_message) => {
                assert_eq!(parsed_message.blocks.len(), 2);
                assert_eq!(parsed_message.stop_reason, Some(StopReason::ToolUse));
                match &parsed_message.blocks[1] {
                    AssistantBlock::ToolUse { id, name, args, .. } => {
                        assert_eq!(id, expected_id);
                        assert_eq!(name, "read_dir");
                        let args_value: Value = serde_json::from_str(args.get()).unwrap();
                        assert_eq!(&args_value, expected_args);
                    }
                    _ => panic!("Expected ToolUse block"),
                }
            }
            _ => panic!("Expected BlockAssistant message"),
        }
    }

    #[test]
    fn test_assistant_block_tool_use_with_gemini_meta() {
        let args = RawValue::from_string(r#"{"query":"test"}"#.to_string()).unwrap();
        let block = AssistantBlock::ToolUse {
            id: "tool_456".to_string(),
            name: "search".into(),
            args,
            meta: Some(Box::new(ProviderMeta::Gemini {
                thought_signature: "first_parallel_call_sig".to_string(),
            })),
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();

        match parsed {
            AssistantBlock::ToolUse { meta, .. } => {
                assert!(meta.is_some());
                match *meta.unwrap() {
                    ProviderMeta::Gemini { thought_signature } => {
                        assert_eq!(thought_signature, "first_parallel_call_sig");
                    }
                    _ => panic!("Expected Gemini meta"),
                }
            }
            _ => panic!("Expected ToolUse block"),
        }
    }

    #[test]
    fn test_assistant_block_server_tool_content_reads_legacy_name_shape() {
        let value = serde_json::json!({
            "block_type": "server_tool_content",
            "data": {
                "id": "tool-1",
                "name": "web_search",
                "content": { "query": "meerkat" }
            }
        });

        let parsed: AssistantBlock = serde_json::from_value(value).unwrap();
        match parsed {
            AssistantBlock::ServerToolContent {
                id,
                kind,
                content,
                meta,
            } => {
                assert_eq!(id.as_deref(), Some("tool-1"));
                assert_eq!(kind, ServerToolKind::WebSearch);
                assert_eq!(content["query"], "meerkat");
                assert!(meta.is_none());
            }
            other => panic!("Expected ServerToolContent, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // AssistantBlock::Transcript variant
    // -----------------------------------------------------------------------

    #[test]
    fn test_assistant_block_transcript_spoken_roundtrip() {
        let block = AssistantBlock::Transcript {
            text: "spoken response".to_string(),
            source: TranscriptSource::Spoken,
            meta: None,
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();

        assert_eq!(block, parsed);
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["block_type"], "transcript");
        assert_eq!(value["data"]["text"], "spoken response");
        assert_eq!(value["data"]["source"], "spoken");
    }

    #[test]
    fn test_assistant_block_transcript_with_provider_meta_roundtrip() {
        let block = AssistantBlock::Transcript {
            text: "with meta".to_string(),
            source: TranscriptSource::Spoken,
            meta: Some(Box::new(ProviderMeta::OpenAi {
                id: "item_abc".to_string(),
                encrypted_content: None,
                phase: Some("response".to_string()),
                response_id: None,
            })),
        };

        let json = serde_json::to_string(&block).unwrap();
        let parsed: AssistantBlock = serde_json::from_str(&json).unwrap();
        assert_eq!(block, parsed);
    }

    #[test]
    fn test_message_block_assistant_mixed_text_transcript_roundtrip() {
        // Mixed Text + Transcript + Text preserves order and lane provenance.
        let message = Message::BlockAssistant(BlockAssistantMessage::new(
            vec![
                AssistantBlock::Text {
                    text: "display first".to_string(),
                    meta: None,
                },
                AssistantBlock::Transcript {
                    text: "spoken middle".to_string(),
                    source: TranscriptSource::Spoken,
                    meta: None,
                },
                AssistantBlock::Text {
                    text: "display last".to_string(),
                    meta: None,
                },
            ],
            StopReason::EndTurn,
        ));

        let json = serde_json::to_string(&message).unwrap();
        let parsed: Message = serde_json::from_str(&json).unwrap();

        match &parsed {
            Message::BlockAssistant(parsed_message) => {
                assert_eq!(parsed_message.blocks.len(), 3);
                assert!(matches!(
                    &parsed_message.blocks[0],
                    AssistantBlock::Text { text, .. } if text == "display first"
                ));
                match &parsed_message.blocks[1] {
                    AssistantBlock::Transcript { text, source, .. } => {
                        assert_eq!(text, "spoken middle");
                        assert_eq!(*source, TranscriptSource::Spoken);
                    }
                    other => panic!("expected Transcript block, got {other:?}"),
                }
                assert!(matches!(
                    &parsed_message.blocks[2],
                    AssistantBlock::Text { text, .. } if text == "display last"
                ));
                // Display projects both lanes to the same text stream.
                assert_eq!(
                    parsed_message.to_string(),
                    "display firstspoken middledisplay last"
                );
                // text_blocks() iterator includes Transcript text as well.
                let collected: Vec<&str> = parsed_message.text_blocks().collect();
                assert_eq!(
                    collected,
                    vec!["display first", "spoken middle", "display last"]
                );
            }
            other => panic!("expected BlockAssistant, got {other:?}"),
        }
    }

    #[test]
    fn assistant_snapshot_roundtrip_does_not_invent_a_stop_reason() {
        let snapshot = BlockAssistantMessage::snapshot(vec![AssistantBlock::Transcript {
            text: "still speaking".into(),
            source: TranscriptSource::SpokenUnmeasured,
            meta: None,
        }]);
        let encoded = serde_json::to_value(&snapshot).unwrap();
        assert!(encoded.get("stop_reason").is_none());
        let decoded: BlockAssistantMessage = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, snapshot);
        assert_eq!(decoded.stop_reason, None);
        let terminal = BlockAssistantMessage::new(Vec::new(), StopReason::EndTurn);
        assert_eq!(
            serde_json::to_value(terminal).unwrap()["stop_reason"],
            "end_turn"
        );
    }

    #[test]
    fn transcript_model_text_preserves_unmeasured_provenance_without_changing_ordinary_text() {
        let ordinary = TranscriptSource::Spoken.text_for_model("original speech");
        assert!(matches!(
            ordinary,
            std::borrow::Cow::Borrowed("original speech")
        ));
        let observed = TranscriptSource::SpokenUnmeasured.text_for_model("voice-only discussion");
        assert!(observed.contains("voice-only discussion"));
        assert!(observed.contains("UNMEASURED"));
        assert!(observed.contains("Not proof"));
        assert_eq!(TranscriptSource::SpokenUnmeasured.text_for_model(""), "");
    }

    #[test]
    fn test_transcript_source_roundtrip_snake_case() {
        let source = TranscriptSource::Spoken;
        let json = serde_json::to_string(&source).unwrap();
        assert_eq!(json, "\"spoken\"");
        let parsed: TranscriptSource = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, TranscriptSource::Spoken);
    }

    #[test]
    fn test_message_block_assistant_tool_use_roundtrip() {
        for (case_id, args_json) in [
            ("tool_001", r#"{"path":"/tmp","recursive":false}"#),
            ("tool_002", r"{}"),
            ("tool_003", r#"{"config":{"nested":true}}"#),
            ("tool_004", r"[1,2,3]"),
            ("tool_005", r#""line1\nline2\\\"quoted\\\"""#),
        ] {
            let expected_args: Value = serde_json::from_str(args_json).unwrap();
            let message = Message::BlockAssistant(BlockAssistantMessage::new(
                vec![
                    AssistantBlock::Text {
                        text: "Checking files".to_string(),
                        meta: None,
                    },
                    AssistantBlock::ToolUse {
                        id: case_id.to_string(),
                        name: "read_dir".into(),
                        args: RawValue::from_string(args_json.to_string()).unwrap(),
                        meta: None,
                    },
                ],
                StopReason::ToolUse,
            ));

            let json = serde_json::to_string(&message).unwrap();
            let parsed: Message = serde_json::from_str(&json).unwrap();
            assert_tool_use_message_roundtrip(&parsed, &expected_args, case_id);

            let persisted_json = serde_json::json!({
                "role": "block_assistant",
                "blocks": [
                    {
                        "block_type": "text",
                        "data": {"text": "Checking files"}
                    },
                    {
                        "block_type": "tool_use",
                        "data": {
                            "id": case_id,
                            "name": "read_dir",
                            "args": expected_args
                        }
                    }
                ],
                "stop_reason": "tool_use"
            });
            let persisted_roundtrip: Message = serde_json::from_value(persisted_json).unwrap();
            assert_tool_use_message_roundtrip(&persisted_roundtrip, &expected_args, case_id);
        }
    }

    // -----------------------------------------------------------------------
    // ToolCallView::parse_args tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_tool_call_view_parse_args() {
        #[derive(Debug, serde::Deserialize, PartialEq)]
        struct ReadFileArgs {
            path: String,
            #[serde(default)]
            encoding: Option<String>,
        }

        let args =
            RawValue::from_string(r#"{"path":"/tmp/test.txt","encoding":"utf-8"}"#.to_string())
                .unwrap();
        let view = ToolCallView {
            id: "tc_123",
            name: "read_file",
            args: &args,
        };

        let parsed: ReadFileArgs = view.parse_args().unwrap();
        assert_eq!(parsed.path, "/tmp/test.txt");
        assert_eq!(parsed.encoding, Some("utf-8".to_string()));
    }

    #[test]
    fn test_tool_call_view_parse_args_error() {
        #[derive(Debug, serde::Deserialize)]
        struct ExpectedArgs {
            #[allow(dead_code)]
            required_field: String,
        }

        let args = RawValue::from_string(r#"{"wrong_field":"value"}"#.to_string()).unwrap();
        let view = ToolCallView {
            id: "tc_456",
            name: "some_tool",
            args: &args,
        };

        let result: Result<ExpectedArgs, _> = view.parse_args();
        assert!(result.is_err());
    }

    // -----------------------------------------------------------------------
    // BlockAssistantMessage::tool_calls() iterator tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_assistant_message_tool_calls_iterator() {
        let args1 = RawValue::from_string(r#"{"path":"/a"}"#.to_string()).unwrap();
        let args2 = RawValue::from_string(r#"{"query":"test"}"#.to_string()).unwrap();

        let msg = BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Text {
                    text: "Let me help".to_string(),
                    meta: None,
                },
                AssistantBlock::ToolUse {
                    id: "tc_1".to_string(),
                    name: "read_file".into(),
                    args: args1,
                    meta: None,
                },
                AssistantBlock::Reasoning {
                    text: "thinking...".to_string(),
                    meta: None,
                },
                AssistantBlock::ToolUse {
                    id: "tc_2".to_string(),
                    name: "search".into(),
                    args: args2,
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::ToolUse),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };

        let tool_calls: Vec<_> = msg.tool_calls().collect();
        assert_eq!(tool_calls.len(), 2);
        assert_eq!(tool_calls[0].id, "tc_1");
        assert_eq!(tool_calls[0].name, "read_file");
        assert_eq!(tool_calls[1].id, "tc_2");
        assert_eq!(tool_calls[1].name, "search");
    }

    #[test]
    fn test_assistant_message_tool_calls_empty() {
        let msg = BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "No tools needed".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };

        let tool_calls: Vec<_> = msg.tool_calls().collect();
        assert!(tool_calls.is_empty());
    }

    #[test]
    fn test_assistant_message_has_tool_calls() {
        let args = RawValue::from_string(r"{}".to_string()).unwrap();

        let msg_with_tools = BlockAssistantMessage {
            blocks: vec![AssistantBlock::ToolUse {
                id: "tc_1".to_string(),
                name: "test".into(),
                args,
                meta: None,
            }],
            stop_reason: Some(StopReason::ToolUse),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };
        assert!(msg_with_tools.has_tool_calls());

        let msg_without_tools = BlockAssistantMessage {
            blocks: vec![AssistantBlock::Text {
                text: "Hello".to_string(),
                meta: None,
            }],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };
        assert!(!msg_without_tools.has_tool_calls());
    }

    #[test]
    fn test_assistant_message_get_tool_use() {
        let args1 = RawValue::from_string(r#"{"a":1}"#.to_string()).unwrap();
        let args2 = RawValue::from_string(r#"{"b":2}"#.to_string()).unwrap();

        let msg = BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::ToolUse {
                    id: "tc_first".to_string(),
                    name: "tool_a".into(),
                    args: args1,
                    meta: None,
                },
                AssistantBlock::ToolUse {
                    id: "tc_second".to_string(),
                    name: "tool_b".into(),
                    args: args2,
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::ToolUse),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };

        let found = msg.get_tool_use("tc_second");
        assert!(found.is_some());
        let view = found.unwrap();
        assert_eq!(view.name, "tool_b");

        let not_found = msg.get_tool_use("tc_nonexistent");
        assert!(not_found.is_none());
    }

    // -----------------------------------------------------------------------
    // BlockAssistantMessage Display impl tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_assistant_message_display() {
        let args = RawValue::from_string(r"{}".to_string()).unwrap();

        let msg = BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Text {
                    text: "First part. ".to_string(),
                    meta: None,
                },
                AssistantBlock::Reasoning {
                    text: "This should not appear".to_string(),
                    meta: None,
                },
                AssistantBlock::Text {
                    text: "Second part.".to_string(),
                    meta: None,
                },
                AssistantBlock::ToolUse {
                    id: "tc_1".to_string(),
                    name: "test".into(),
                    args,
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::ToolUse),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };

        let display = format!("{msg}");
        assert_eq!(display, "First part. Second part.");
    }

    #[test]
    fn test_assistant_message_display_empty() {
        let msg = BlockAssistantMessage {
            blocks: vec![],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };

        let display = format!("{msg}");
        assert_eq!(display, "");
    }

    // -----------------------------------------------------------------------
    // BlockAssistantMessage text_blocks iterator tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_assistant_message_text_blocks() {
        let args = RawValue::from_string(r"{}".to_string()).unwrap();

        let msg = BlockAssistantMessage {
            blocks: vec![
                AssistantBlock::Text {
                    text: "Hello".to_string(),
                    meta: None,
                },
                AssistantBlock::Reasoning {
                    text: "thinking".to_string(),
                    meta: None,
                },
                AssistantBlock::Text {
                    text: "World".to_string(),
                    meta: None,
                },
                AssistantBlock::ToolUse {
                    id: "tc_1".to_string(),
                    name: "test".into(),
                    args,
                    meta: None,
                },
            ],
            stop_reason: Some(StopReason::EndTurn),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        };

        let text_blocks: Vec<_> = msg.text_blocks().collect();
        assert_eq!(text_blocks.len(), 2);
        assert_eq!(text_blocks[0], "Hello");
        assert_eq!(text_blocks[1], "World");
    }
}

// ===========================================================================
// Multimodal ContentBlock + ContentInput tests
// ===========================================================================

mod content_block_tests {
    use super::*;

    #[test]
    fn content_block_text_roundtrip() {
        let block = ContentBlock::Text {
            text: "hello world".to_string(),
        };
        let json = serde_json::to_value(&block).unwrap();
        assert_eq!(json["type"], "text");
        let parsed: ContentBlock = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, block);
    }

    #[test]
    fn content_block_image_roundtrip() {
        let block = ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: "iVBOR".into(),
        };
        let json = serde_json::to_value(&block).unwrap();
        assert_eq!(json["type"], "image");
        assert_eq!(json["media_type"], "image/png");
        assert_eq!(json["source"], "inline");
        let parsed: ContentBlock = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, block);
    }

    #[test]
    fn image_block_serializes_inline_source_discriminator() {
        let block = ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: "abc".into(),
        };
        let json = serde_json::to_string(&block).unwrap();
        assert!(
            json.contains("\"source\":\"inline\""),
            "inline discriminator missing: {json}"
        );
    }

    #[test]
    fn image_block_requires_source_discriminator() {
        let json = r#"{"type":"image","media_type":"image/png","data":"abc"}"#;
        assert!(serde_json::from_str::<ContentBlock>(json).is_err());
    }

    #[test]
    fn content_block_image_roundtrips_blob_source() {
        let block = ContentBlock::Image {
            media_type: "image/jpeg".to_string(),
            data: crate::types::ImageData::Blob {
                blob_id: crate::BlobId::new("sha256:abc"),
            },
        };
        let json = serde_json::to_value(&block).unwrap();
        assert_eq!(json["source"], "blob");
        assert_eq!(json["blob_id"], "sha256:abc");
        let parsed: ContentBlock = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, block);
    }

    #[test]
    fn content_block_video_roundtrip() {
        let block = ContentBlock::Video {
            media_type: "video/mp4".to_string(),
            duration_ms: 12_000,
            data: crate::types::VideoData::Inline {
                data: "AAA".to_string(),
            },
        };
        let json = serde_json::to_value(&block).unwrap();
        assert_eq!(json["type"], "video");
        assert_eq!(json["media_type"], "video/mp4");
        assert_eq!(json["duration_ms"], 12000);
        assert_eq!(json["source"], "inline");
        let parsed: ContentBlock = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, block);
    }

    #[test]
    fn content_block_video_uri_roundtrip() {
        let block = ContentBlock::Video {
            media_type: "video/mp4".to_string(),
            duration_ms: 12_000,
            data: crate::types::VideoData::Uri {
                uri: "gs://bucket/camera-timeline.mp4".to_string(),
            },
        };
        let json = serde_json::to_value(&block).unwrap();
        assert_eq!(json["type"], "video");
        assert_eq!(json["media_type"], "video/mp4");
        assert_eq!(json["duration_ms"], 12000);
        assert_eq!(json["source"], "uri");
        assert_eq!(json["uri"], "gs://bucket/camera-timeline.mp4");
        let parsed: ContentBlock = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, block);
    }

    #[test]
    fn text_projection_text_returns_text() {
        let block = ContentBlock::Text {
            text: "hello".to_string(),
        };
        assert_eq!(block.text_projection().as_ref(), "hello");
    }

    #[test]
    fn text_projection_image_excludes_source_path() {
        let block = ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: "d".into(),
        };
        assert_eq!(block.text_projection().as_ref(), "[image: image/png]");
    }

    #[test]
    fn text_projection_video_returns_placeholder() {
        let block = ContentBlock::Video {
            media_type: "video/mp4".to_string(),
            duration_ms: 12_000,
            data: crate::types::VideoData::Inline {
                data: "d".to_string(),
            },
        };
        assert_eq!(block.text_projection().as_ref(), "[video: video/mp4]");
    }

    #[test]
    fn content_block_video_requires_duration_ms() {
        let json = r#"{"type":"video","media_type":"video/mp4","source":"inline","data":"abc"}"#;
        assert!(serde_json::from_str::<ContentBlock>(json).is_err());
    }

    #[test]
    fn tool_result_deserialize_legacy_string() {
        let json = json!({"tool_use_id": "tc_1", "content": "hello", "is_error": false});
        let result: ToolResult = serde_json::from_value(json).unwrap();
        assert_eq!(result.content.len(), 1);
        assert!(matches!(&result.content[0], ContentBlock::Text { text } if text == "hello"));
    }

    #[test]
    fn tool_result_deserialize_array() {
        let json = json!({
            "tool_use_id": "tc_1",
            "content": [{"type": "text", "text": "desc"}, {"type": "image", "media_type": "image/png", "source": "inline", "data": "abc"}],
            "is_error": false
        });
        let result: ToolResult = serde_json::from_value(json).unwrap();
        assert_eq!(result.content.len(), 2);
    }

    #[test]
    fn tool_result_serialize_text_only_string() {
        let result = ToolResult::new("tc_1".to_string(), "hello".to_string(), false);
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["content"], "hello");
    }

    #[test]
    fn tool_result_serialize_with_image_array() {
        let result = ToolResult::with_blocks(
            "tc_1".to_string(),
            vec![
                ContentBlock::Text {
                    text: "desc".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "abc".into(),
                },
            ],
            false,
        );
        let json = serde_json::to_value(&result).unwrap();
        assert!(json["content"].is_array());
    }

    #[test]
    fn tool_result_text_content_concatenates() {
        let result = ToolResult::with_blocks(
            "tc_1".to_string(),
            vec![
                ContentBlock::Text {
                    text: "line1".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "d".into(),
                },
                ContentBlock::Text {
                    text: "line2".to_string(),
                },
            ],
            false,
        );
        assert_eq!(result.text_content(), "line1\n[image: image/png]\nline2");
    }

    #[test]
    fn tool_result_has_images() {
        let with = ToolResult::with_blocks(
            "t".into(),
            vec![ContentBlock::Image {
                media_type: "image/png".into(),
                data: "d".into(),
            }],
            false,
        );
        assert!(with.has_images());
        let without = ToolResult::new("t".into(), "text".into(), false);
        assert!(!without.has_images());
    }

    #[test]
    fn tool_result_has_video() {
        let with = ToolResult::with_blocks(
            "t".into(),
            vec![ContentBlock::Video {
                media_type: "video/mp4".into(),
                duration_ms: 12_000,
                data: crate::types::VideoData::Inline {
                    data: "abc".to_string(),
                },
            }],
            false,
        );
        assert!(with.has_video());
        let without = ToolResult::new("t".into(), "text".into(), false);
        assert!(!without.has_video());
    }

    #[test]
    fn user_message_deserialize_legacy_string() {
        let json = json!({"role": "user", "content": "hello"});
        let msg: Message = serde_json::from_value(json).unwrap();
        match msg {
            Message::User(u) => assert_eq!(u.text_content(), "hello"),
            _ => panic!("Expected User"),
        }
    }

    #[test]
    fn user_message_serialize_text_only_string() {
        let msg = UserMessage::text("hello");
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["content"], "hello");
    }

    #[test]
    fn user_message_serialize_with_image_array() {
        let msg = UserMessage::with_blocks(vec![
            ContentBlock::Text {
                text: "look".to_string(),
            },
            ContentBlock::Image {
                media_type: "image/png".into(),
                data: "d".into(),
            },
        ]);
        let json = serde_json::to_value(&msg).unwrap();
        assert!(json["content"].is_array());
    }

    #[test]
    fn indexable_text_user_with_image_uses_projection() {
        let msg = Message::User(UserMessage::with_blocks(vec![
            ContentBlock::Text {
                text: "describe this".to_string(),
            },
            ContentBlock::Image {
                media_type: "image/png".into(),
                data: "d".into(),
            },
        ]));
        let text = msg.as_indexable_text();
        assert!(text.contains("describe this"));
        assert!(text.contains("[image: image/png]"));
    }

    /// Dogma gate (#319): the indexability decision is an explicit typed value,
    /// not a silent empty-`String` convention. Conversation turns are
    /// `Indexable`; system prompts, system notices, and tool results carry a
    /// typed `MemoryIndexExclusion` reason a consumer can see and own.
    #[test]
    fn indexable_content_carries_typed_inclusion_policy() {
        let user = Message::User(UserMessage::text("hello".to_string()));
        match user.indexable_content() {
            MemoryIndexableContent::Indexable(text) => assert_eq!(text, "hello"),
            other => panic!("user content should be indexable, got: {other:?}"),
        }

        let system = Message::System(SystemMessage::new("You are a helpful assistant."));
        assert_eq!(
            system.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::SystemPrompt),
        );

        let notice = Message::SystemNotice(SystemNoticeMessage::new(
            SystemNoticeKind::BackgroundJob,
            "Background job still running.",
        ));
        assert_eq!(
            notice.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::SystemNotice),
        );

        let tool_results = Message::tool_results(vec![ToolResult::new(
            "call-1".to_string(),
            "structured output".to_string(),
            false,
        )]);
        assert_eq!(
            tool_results.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::ToolResults),
        );

        // The text projection stays consistent with the typed decision: only
        // indexable messages produce text, excluded ones project to empty.
        assert_eq!(user.as_indexable_text(), "hello");
        assert!(system.as_indexable_text().is_empty());
        assert!(notice.as_indexable_text().is_empty());
        assert!(tool_results.as_indexable_text().is_empty());
        assert!(!system.indexable_content().is_indexable());
        assert_eq!(user.indexable_content().indexable_text(), Some("hello"));
    }

    /// The user-channel indexability decision consults the typed transcript
    /// role: a runtime compaction summary is a projection of already-indexed
    /// history, and host-attached injected context is not user-authored
    /// conversation — both carry typed exclusion reasons instead of being
    /// re-indexed as conversation.
    #[test]
    fn indexable_content_excludes_typed_user_channel_roles() {
        let summary = Message::User(UserMessage::compaction_summary(
            "[Context compacted] summary of prior work",
        ));
        assert_eq!(
            summary.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::CompactionSummary),
        );
        assert!(summary.as_indexable_text().is_empty());

        let injected = Message::User(UserMessage::injected_context("ambient host context"));
        assert_eq!(
            injected.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::InjectedContext),
        );
        assert!(injected.as_indexable_text().is_empty());

        let injected_blocks = Message::User(UserMessage::injected_context_with_blocks(vec![
            ContentBlock::Text {
                text: "typed ambient blocks".to_string(),
            },
        ]));
        assert_eq!(
            injected_blocks.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::InjectedContext),
        );

        // Ordinary conversation stays indexable.
        let conversational = Message::User(UserMessage::text("hello"));
        assert!(conversational.indexable_content().is_indexable());
    }

    /// A message whose text projection is empty or whitespace-only has nothing
    /// to match: it is `Excluded(EmptyText)`, never `Indexable("")`. An empty
    /// memory embedding is a zero vector, which cosine distance scores as a
    /// perfect match for every query.
    #[test]
    fn indexable_content_excludes_empty_text() {
        let tool_call_only = Message::BlockAssistant(BlockAssistantMessage {
            blocks: vec![AssistantBlock::ToolUse {
                id: "tc_1".to_string(),
                name: "test_tool".to_string(),
                args: serde_json::value::RawValue::from_string("{}".to_string())
                    .expect("valid args"),
                meta: None,
            }],
            stop_reason: Some(StopReason::ToolUse),
            identity: crate::types::TranscriptMessageIdentity::default(),
            created_at: message_timestamp_now(),
            assistant_message_id: None,
        });
        assert_eq!(
            tool_call_only.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::EmptyText),
        );
        assert!(tool_call_only.as_indexable_text().is_empty());

        let blank_user = Message::User(UserMessage::text("  \n\t "));
        assert_eq!(
            blank_user.indexable_content(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::EmptyText),
        );

        // `normalized` applies the same rule to a decision built directly.
        assert_eq!(
            MemoryIndexableContent::Indexable("   ".to_string()).normalized(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::EmptyText),
        );
        assert_eq!(
            MemoryIndexableContent::Indexable("kept".to_string()).normalized(),
            MemoryIndexableContent::Indexable("kept".to_string()),
        );
        assert_eq!(
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::ToolResults).normalized(),
            MemoryIndexableContent::Excluded(MemoryIndexExclusion::ToolResults),
        );
    }

    #[test]
    fn injected_context_constructors_stamp_typed_role() {
        let text = UserMessage::injected_context("ambient");
        assert!(text.transcript_role.is_injected_context());
        assert!(!text.transcript_role.is_compaction_summary());
        assert!(!text.transcript_role.is_conversational());
        assert_eq!(text.identity, TranscriptMessageIdentity::default());

        let blocks = UserMessage::injected_context_with_blocks(vec![ContentBlock::Text {
            text: "ambient".to_string(),
        }]);
        assert!(blocks.transcript_role.is_injected_context());
        assert_eq!(blocks.identity, TranscriptMessageIdentity::default());
    }

    /// Serde round-trip for the typed transcript role: `injected_context`
    /// serializes as the snake_case field, an absent field defaults to
    /// `Conversational`, and a conversational message omits the field.
    #[test]
    fn transcript_role_injected_context_serde_round_trip() {
        let msg = Message::User(UserMessage::injected_context("ambient host context"));
        let json = serde_json::to_value(&msg).unwrap();
        assert_eq!(json["transcript_role"], "injected_context");

        let round_tripped: Message = serde_json::from_value(json).unwrap();
        match round_tripped {
            Message::User(user) => {
                assert!(user.transcript_role.is_injected_context());
                assert_eq!(user.text_content(), "ambient host context");
            }
            other => panic!("expected user message, got {other:?}"),
        }

        // Absent field defaults to Conversational (durable-format
        // compatibility: old persisted transcripts carry no role field).
        let legacy: Message = serde_json::from_value(serde_json::json!({
            "role": "user",
            "content": "plain history",
        }))
        .unwrap();
        match legacy {
            Message::User(user) => assert!(user.transcript_role.is_conversational()),
            other => panic!("expected user message, got {other:?}"),
        }

        // Conversational messages omit the field entirely.
        let conversational = serde_json::to_value(Message::User(UserMessage::text("hi"))).unwrap();
        assert!(conversational.get("transcript_role").is_none());
    }

    // ContentInput tests
    #[test]
    fn content_input_from_string() {
        let input = ContentInput::from("hello".to_string());
        assert_eq!(input.text_content(), "hello");
        assert!(!input.has_images());
        assert!(!input.has_video());
        assert!(!input.has_non_text_content());
    }

    #[test]
    fn content_input_from_blocks() {
        let input = ContentInput::Blocks(vec![
            ContentBlock::Text {
                text: "desc".to_string(),
            },
            ContentBlock::Image {
                media_type: "image/png".into(),
                data: "d".into(),
            },
        ]);
        assert!(input.has_images());
        assert!(input.has_non_text_content());
        assert!(input.text_content().contains("[image: image/png]"));
    }

    #[test]
    fn content_input_video_helpers_work() {
        let input = ContentInput::Blocks(vec![
            ContentBlock::Text {
                text: "watch".to_string(),
            },
            ContentBlock::Video {
                media_type: "video/mp4".into(),
                duration_ms: 12_000,
                data: crate::types::VideoData::Inline {
                    data: "abc".to_string(),
                },
            },
        ]);
        assert!(input.has_video());
        assert!(input.has_non_text_content());
        assert!(input.text_content().contains("[video: video/mp4]"));
    }

    #[test]
    fn content_input_deserialize_string() {
        let input: ContentInput = serde_json::from_value(json!("hello")).unwrap();
        assert_eq!(input.text_content(), "hello");
    }

    #[test]
    fn content_input_deserialize_array() {
        let input: ContentInput = serde_json::from_value(json!([
            {"type": "text", "text": "look"},
            {"type": "image", "media_type": "image/png", "source": "inline", "data": "abc"}
        ]))
        .unwrap();
        assert!(input.has_images());
    }

    #[test]
    fn content_input_serialize_text_as_string() {
        let input = ContentInput::Text("hello".to_string());
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json, "hello");
    }

    #[test]
    fn tool_result_serialize_multi_text_blocks_as_array() {
        let result = ToolResult::with_blocks(
            "tc_1".into(),
            vec![
                ContentBlock::Text {
                    text: "line1".into(),
                },
                ContentBlock::Text {
                    text: "line2".into(),
                },
            ],
            false,
        );
        let json = serde_json::to_value(&result).unwrap();
        // Multiple text blocks should serialize as array, not collapsed string
        assert!(json["content"].is_array());
        assert_eq!(json["content"].as_array().unwrap().len(), 2);

        // Round-trip should preserve both blocks
        let parsed: ToolResult = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.content.len(), 2);
        assert!(matches!(&parsed.content[0], ContentBlock::Text { text } if text == "line1"));
        assert!(matches!(&parsed.content[1], ContentBlock::Text { text } if text == "line2"));
    }

    #[test]
    fn content_block_display_text() {
        let block = ContentBlock::Text {
            text: "hello world".to_string(),
        };
        assert_eq!(format!("{block}"), "hello world");
    }

    #[test]
    fn content_block_display_image() {
        let block = ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: "abc".into(),
        };
        assert_eq!(format!("{block}"), "[image: image/png]");
    }

    #[test]
    fn content_block_display_video() {
        let block = ContentBlock::Video {
            media_type: "video/mp4".to_string(),
            duration_ms: 12_000,
            data: crate::types::VideoData::Inline {
                data: "abc".to_string(),
            },
        };
        assert_eq!(format!("{block}"), "[video: video/mp4]");
    }

    // -----------------------------------------------------------------------
    // ToolProvenance / ToolDef provenance
    // -----------------------------------------------------------------------

    #[test]
    fn tool_name_and_set_keep_string_wire_shape() {
        use super::{ToolName, ToolNameSet};

        let name = ToolName::new("read_file");
        assert_eq!(serde_json::to_string(&name).unwrap(), "\"read_file\"");
        let parsed: ToolName = serde_json::from_str("\"read_file\"").unwrap();
        assert_eq!(parsed.as_str(), "read_file");

        let names: ToolNameSet = ["read_file", "shell"].into_iter().collect();
        let value = serde_json::to_value(&names).unwrap();
        let array = value
            .as_array()
            .expect("tool name set remains array-shaped");
        assert_eq!(array.len(), 2);
        assert!(array.contains(&serde_json::json!("read_file")));
        assert!(array.contains(&serde_json::json!("shell")));

        let parsed: ToolNameSet = serde_json::from_value(value).unwrap();
        assert!(parsed.contains("read_file"));
        assert!(parsed.contains("shell"));
    }

    #[test]
    fn tool_name_set_serialization_is_canonical_across_insertion_order() {
        use super::ToolNameSet;

        let forward: ToolNameSet = ["read_file", "shell", "web_search"].into_iter().collect();
        let reverse: ToolNameSet = ["web_search", "shell", "read_file"].into_iter().collect();

        let forward_json = serde_json::to_string(&forward).expect("serialize forward set");
        let reverse_json = serde_json::to_string(&reverse).expect("serialize reverse set");

        assert_eq!(forward_json, r#"["read_file","shell","web_search"]"#);
        assert_eq!(reverse_json, forward_json);
    }

    #[test]
    fn tool_provenance_roundtrip_all_kinds() {
        use super::{ToolProvenance, ToolSourceKind};

        let kinds = [
            ToolSourceKind::Builtin,
            ToolSourceKind::Shell,
            ToolSourceKind::Comms,
            ToolSourceKind::Memory,
            ToolSourceKind::Schedule,
            ToolSourceKind::Mob,
            ToolSourceKind::Callback,
            ToolSourceKind::Mcp,
            ToolSourceKind::RustBundle,
        ];
        for kind in kinds {
            let prov = ToolProvenance {
                kind: kind.clone(),
                source_id: "test-source".into(),
                artifact: None,
            };
            let json = serde_json::to_string(&prov).unwrap();
            let parsed: ToolProvenance = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, prov);
        }
    }

    #[test]
    fn tool_def_without_provenance_backward_compat() {
        // Existing JSON without provenance field should deserialize fine
        let json = r#"{"name":"test","description":"a tool","input_schema":{"type":"object"}}"#;
        let def: ToolDef = serde_json::from_str(json).unwrap();
        assert_eq!(def.name, "test");
        assert!(def.provenance.is_none());
    }

    #[test]
    fn tool_def_with_provenance_roundtrip() {
        use super::{ToolProvenance, ToolSourceKind};

        let def = ToolDef::new("my_tool", "does things", json!({"type": "object"}))
            .with_provenance(ToolProvenance {
                kind: ToolSourceKind::Mcp,
                source_id: "code-server".into(),
                artifact: None,
            });

        let json = serde_json::to_string(&def).unwrap();
        let parsed: ToolDef = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.name, "my_tool");
        let prov = parsed.provenance.unwrap();
        assert_eq!(prov.kind, ToolSourceKind::Mcp);
        assert_eq!(prov.source_id, "code-server");
    }

    #[test]
    fn tool_def_without_provenance_skips_serialization() {
        let def = ToolDef::new("t", "d", json!({}));
        let json = serde_json::to_string(&def).unwrap();
        assert!(!json.contains("provenance"));
    }

    #[test]
    fn tool_def_new_constructor() {
        let def = ToolDef::new("name", "desc", json!({"type": "object"}));
        assert_eq!(def.name, "name");
        assert_eq!(def.description, "desc");
        assert!(def.provenance.is_none());
    }
}

// ===========================================================================
// Usage aggregation semantics (pins docs/reference/usage-accounting.mdx)
// ===========================================================================

mod usage_aggregation_semantics {
    use super::*;
    use crate::{Provider, ProviderTokenAccounting};

    /// One Anthropic-shaped provider call from the documented worked example.
    ///
    /// `uncached`/`cache_creation`/`cache_read` are the disjoint input
    /// components Anthropic reports; `presented_tokens` is their sum.
    fn documented_call(
        model: &str,
        uncached: u64,
        cache_creation: u64,
        cache_read: u64,
        output: u64,
    ) -> TurnUsage {
        TurnUsage::new(
            Usage {
                input_tokens: uncached,
                output_tokens: output,
                cache_creation_tokens: Some(cache_creation),
                cache_read_tokens: Some(cache_read),
                reasoning_tokens: None,
                provider_accounting: None,
            },
            ProviderTokenAccounting::anthropic(model, uncached, cache_creation, cache_read),
        )
    }

    /// The four calls of the worked example in
    /// `docs/reference/usage-accounting.mdx`: three in the session's first run,
    /// then one in a second run on the same session. These literals and the
    /// assertions below must stay identical to that page.
    fn documented_session() -> Vec<TurnUsage> {
        vec![
            documented_call("test-anthropic-model", 1000, 4000, 0, 200),
            documented_call("test-anthropic-model", 300, 0, 4000, 150),
            documented_call("test-anthropic-model", 120, 0, 4300, 90),
            documented_call("test-anthropic-model", 200, 0, 4500, 60),
        ]
    }

    #[test]
    fn cumulative_usage_matches_documented_aggregation_example() {
        let calls = documented_session();
        assert_eq!(
            calls
                .iter()
                .map(TurnUsage::presented_tokens)
                .collect::<Vec<_>>(),
            vec![5000, 4300, 4420, 4700],
            "per-call presented totals are the documented per-call inputs"
        );

        // The account is session-scoped, so the first run's total is a snapshot
        // of the same running value rather than a separate per-run account.
        let mut cumulative = CumulativeUsage::default();
        for call in &calls[..3] {
            cumulative.add_turn(call);
        }
        assert_eq!(cumulative.input_tokens, 13_720);
        assert_eq!(cumulative.output_tokens, 440);
        assert_eq!(cumulative.total_tokens(), 14_160);
        let first_run_snapshot = cumulative.total_tokens();

        cumulative.add_turn(&calls[3]);
        assert_eq!(cumulative.input_tokens, 18_420);
        assert_eq!(cumulative.output_tokens, 500);
        assert_eq!(cumulative.total_tokens(), 18_920);

        // Anthropic's cache components are disjoint parts of each call's
        // presented total, so their sums are subsets of the cumulative input.
        assert_eq!(cumulative.cache_creation_tokens, Some(4_000));
        assert_eq!(cumulative.cache_read_tokens, Some(12_800));
        assert_eq!(cumulative.reasoning_tokens, None);

        // The second run's own usage is the delta of the session total.
        let mut first_run = CumulativeUsage::default();
        for call in &calls[..3] {
            first_run.add_turn(call);
        }
        let second_run = cumulative
            .as_usage()
            .cumulative_delta_since(first_run.as_usage())
            .expect("session total is monotone");
        assert_eq!(second_run.input_tokens, 4_700);
        assert_eq!(second_run.output_tokens, 60);
        assert_eq!(second_run.cache_read_tokens, Some(4_500));
        assert_eq!(second_run.cache_creation_tokens, Some(0));
        assert!(
            cumulative.provider_accounting.is_none(),
            "a possibly multi-model aggregate must not claim one per-call convention"
        );

        // A consumer that adds the two observed run totals instead of taking
        // the latest one.
        assert_eq!(
            first_run_snapshot + cumulative.total_tokens(),
            33_080,
            "summing session-cumulative snapshots is the documented double count"
        );
    }

    #[test]
    fn per_call_usage_owns_provider_and_model_attribution() {
        let call = documented_call("test-anthropic-model", 120, 0, 4300, 90);
        assert_eq!(call.accounting().provider, Provider::Anthropic);
        assert_eq!(call.accounting().model, "test-anthropic-model");
        assert_eq!(call.presented_tokens(), 4420);
        assert_eq!(call.normalized_total_tokens(), 4510);
        assert_eq!(
            call.total_tokens(),
            210,
            "raw per-call total uses the uncached input denominator"
        );
    }

    #[test]
    fn turn_usage_serializes_provider_and_model_beside_the_counters() {
        let call = documented_call("test-anthropic-model", 120, 0, 4300, 90);
        let json = serde_json::to_value(&call).unwrap();
        assert_eq!(json["accounting"]["provider"], json!("anthropic"));
        assert_eq!(json["accounting"]["model"], json!("test-anthropic-model"));
        assert_eq!(json["accounting"]["presented_tokens"], json!(4420));
        assert_eq!(json["input_tokens"], json!(120));

        let decoded: TurnUsage = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, call);
    }
}

mod tool_artifact_provenance {
    use super::*;

    #[test]
    fn provenance_without_an_artifact_keeps_its_wire_shape() {
        let provenance = ToolProvenance::new(ToolSourceKind::Callback, "meta-callback:build-1");
        let value = serde_json::to_value(&provenance).unwrap();
        assert_eq!(
            value,
            json!({"kind": "callback", "source_id": "meta-callback:build-1"})
        );
        let decoded: ToolProvenance = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, provenance);
    }

    #[test]
    fn a_verified_artifact_round_trips_beside_the_per_build_source() {
        let artifact = ToolArtifactRef::new("ext.weather", "sha256:abc123").unwrap();
        let provenance = ToolProvenance::new(ToolSourceKind::Callback, "meta-callback:build-2")
            .with_artifact(artifact.clone());
        let value = serde_json::to_value(&provenance).unwrap();
        assert_eq!(
            value["artifact"],
            json!({"artifact_id": "ext.weather", "digest": "sha256:abc123"})
        );
        assert_eq!(value["source_id"], json!("meta-callback:build-2"));
        let decoded: ToolProvenance = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.artifact, Some(artifact));
    }

    #[test]
    fn malformed_artifact_references_are_refused() {
        assert_eq!(
            ToolArtifactRef::new("", "sha256:x"),
            Err(ToolArtifactRefError::Empty(ToolArtifactRefPart::ArtifactId))
        );
        assert_eq!(
            ToolArtifactRef::new("ext", " "),
            Err(ToolArtifactRefError::InvalidCharacter(
                ToolArtifactRefPart::Digest
            ))
        );
        assert_eq!(
            ToolArtifactRef::new("x".repeat(TOOL_ARTIFACT_REF_PART_MAX_BYTES + 1), "d"),
            Err(ToolArtifactRefError::TooLong(
                ToolArtifactRefPart::ArtifactId
            ))
        );
        let wire = json!({
            "kind": "callback",
            "source_id": "s",
            "artifact": {"artifact_id": "ext", "digest": ""}
        });
        assert!(serde_json::from_value::<ToolProvenance>(wire).is_err());
        let extra = json!({"artifact_id": "ext", "digest": "d", "trusted": true});
        assert!(serde_json::from_value::<ToolArtifactRef>(extra).is_err());
    }
}

mod tool_artifact_refusal {
    use super::*;

    #[test]
    fn a_refusal_is_a_typed_build_error_with_a_stable_kind() {
        let refusal = ToolArtifactRefusal::DigestMismatch {
            tool: "forecast".into(),
            artifact_id: "ext.weather".into(),
            declared: "sha256:bb".into(),
            installed: "sha256:aa".into(),
        };
        assert_eq!(refusal.tool(), "forecast");
        assert!(refusal.to_string().starts_with(ToolArtifactRefusal::KIND));
        assert_eq!(
            serde_json::to_value(&refusal).unwrap(),
            json!({
                "reason": "digest_mismatch",
                "tool": "forecast",
                "artifact_id": "ext.weather",
                "declared": "sha256:bb",
                "installed": "sha256:aa"
            })
        );
        let error = crate::error::AgentError::ToolArtifactRefused(Box::new(refusal.clone()));
        assert_eq!(error.to_string(), refusal.to_string());
    }
}

/// #1888: provider stop text is capped at a character boundary and
/// ends with the truncation marker; shorter text is kept as it is.
#[test]
fn provider_stop_detail_text_is_capped_with_a_marker() {
    let short = ProviderStopDetail::openai("refusal", Some("I can't help with that.".to_string()));
    assert_eq!(
        short,
        ProviderStopDetail::OpenAi {
            reason: "refusal".to_string(),
            refusal: Some("I can't help with that.".to_string()),
        }
    );

    // Multi-byte characters straddle the cap, so the cut must find a boundary.
    let long = "\u{00e9}".repeat(PROVIDER_STOP_DETAIL_TEXT_CAP);
    let ProviderStopDetail::Anthropic {
        explanation: Some(explanation),
        ..
    } = ProviderStopDetail::anthropic(None, Some(long.clone()))
    else {
        panic!("anthropic detail keeps its explanation");
    };
    assert!(
        explanation.len() <= PROVIDER_STOP_DETAIL_TEXT_CAP,
        "{}",
        explanation.len()
    );
    assert!(explanation.ends_with(PROVIDER_STOP_DETAIL_TRUNCATION_MARKER));
    let kept = &explanation[..explanation.len() - PROVIDER_STOP_DETAIL_TRUNCATION_MARKER.len()];
    assert!(long.starts_with(kept));
    assert!(kept.len() > PROVIDER_STOP_DETAIL_TEXT_CAP / 2);

    let exact = "a".repeat(PROVIDER_STOP_DETAIL_TEXT_CAP);
    let ProviderStopDetail::OpenAi {
        refusal: Some(refusal),
        ..
    } = ProviderStopDetail::openai("refusal", Some(exact.clone()))
    else {
        panic!("openai detail keeps its refusal");
    };
    assert_eq!(refusal, exact, "text at the cap is kept whole");
}

/// The detail's wire shape: tagged by provider, raw provider strings as data.
#[test]
fn provider_stop_detail_wire_shape_is_provider_tagged() {
    let cases = [
        (
            ProviderStopDetail::anthropic(Some("cyber".to_string()), None),
            json!({"provider": "anthropic", "category": "cyber"}),
        ),
        (
            ProviderStopDetail::openai("content_filter", None),
            json!({"provider": "open_ai", "reason": "content_filter"}),
        ),
        (
            ProviderStopDetail::gemini(
                GeminiStopStage::Prompt,
                "BLOCKLIST",
                vec!["HARM_CATEGORY_HARASSMENT".to_string()],
            ),
            json!({
                "provider": "gemini",
                "stage": "prompt",
                "reason": "BLOCKLIST",
                "blocked_categories": ["HARM_CATEGORY_HARASSMENT"]
            }),
        ),
    ];
    for (detail, wire) in cases {
        assert_eq!(serde_json::to_value(&detail).unwrap(), wire);
        let back: ProviderStopDetail = serde_json::from_value(wire).unwrap();
        assert_eq!(back, detail);
    }
}

/// The closed pair of refusing stops, and nothing else.
#[test]
fn content_filtered_stop_names_only_the_refusing_stops() {
    for stop_reason in [
        StopReason::EndTurn,
        StopReason::ToolUse,
        StopReason::MaxTokens,
        StopReason::StopSequence,
        StopReason::Cancelled,
        StopReason::PauseTurn,
        StopReason::ContextWindowExceeded,
    ] {
        assert_eq!(
            ContentFilteredStop::from_stop_reason(stop_reason),
            None,
            "{stop_reason:?}"
        );
    }
    for (stop_reason, stop, wire) in [
        (StopReason::Refusal, ContentFilteredStop::Refusal, "refusal"),
        (
            StopReason::ContentFilter,
            ContentFilteredStop::ContentFilter,
            "content_filter",
        ),
    ] {
        assert_eq!(
            ContentFilteredStop::from_stop_reason(stop_reason),
            Some(stop)
        );
        assert_eq!(stop.stop_reason(), stop_reason);
        assert_eq!(serde_json::to_value(stop).unwrap(), json!(wire));
        assert_eq!(serde_json::to_value(stop_reason).unwrap(), json!(wire));
    }
}

/// An `mcp` block reports its lifecycle fact from its phase, whatever bit it
/// stored (`settled`, or `persisted` from 0.9.3); a block without a phase
/// reports its stored bit, the only record it has. Either way the block is
/// written back with the key and value it was stored with.
#[test]
fn mcp_notice_block_derives_settled_from_its_phase_on_decode() {
    for (phase, stored, settled) in [
        (Some("pending"), true, false),
        (Some("draining"), true, false),
        (Some("applied"), false, true),
        (Some("failed"), false, true),
        (None, true, true),
        (None, false, false),
    ] {
        for key in ["persisted", "settled"] {
            let mut raw = json!({"type": "mcp", "server_id": "server", key: stored});
            if let Some(phase) = phase {
                raw["phase"] = json!(phase);
            }
            let block: SystemNoticeBlock = serde_json::from_value(raw.clone()).unwrap();
            assert!(matches!(block, SystemNoticeBlock::Mcp { .. }), "{block:?}");
            assert_eq!(
                block.lifecycle_settled(),
                Some(settled),
                "phase {phase:?}, stored {key}={stored}"
            );
            assert_eq!(
                serde_json::to_value(&block).unwrap(),
                raw,
                "phase {phase:?}, stored {key}={stored}: written back unchanged"
            );
        }
    }
}

/// The values the agent loop and the session task hold inline stay as small
/// as they are. At opt-level 0 every temporary of an event, of provider
/// params or of a run result has its own stack slot in a poll frame, the
/// frames of one turn nest, and an embedding host's worker stack is bounded
/// (the stack-budget rows of `meerkat-mob-mcp` run a restart on 1.5 MiB). A
/// payload added inline to one of these values grows every such frame: box
/// it at its definition instead (a `Box<T>` serializes as `T`). The bounds
/// are the sizes on a 64-bit target; lower one when a value shrinks.
#[cfg(target_pointer_width = "64")]
#[test]
fn the_values_the_agent_loop_holds_inline_keep_their_sizes() {
    use std::mem::size_of;

    let sizes = [
        (
            "ProviderParamsOverride",
            size_of::<crate::lifecycle::run_primitive::ProviderParamsOverride>(),
            304,
        ),
        (
            "SessionLlmIdentity",
            size_of::<crate::SessionLlmIdentity>(),
            440,
        ),
        ("AgentEvent", size_of::<crate::AgentEvent>(), 1024),
        ("RunResult", size_of::<RunResult>(), 576),
        ("AgentError", size_of::<crate::error::AgentError>(), 96),
        (
            "TurnErrorMetadata",
            size_of::<crate::TurnErrorMetadata>(),
            160,
        ),
    ];
    let over: Vec<String> = sizes
        .iter()
        .filter(|(_, size, bound)| size > bound)
        .map(|(name, size, bound)| format!("{name} is {size} bytes, over {bound}"))
        .collect();
    assert!(over.is_empty(), "{over:?} (all: {sizes:?})");
}

/// A run result whose structured output is JSON null reads back as it was
/// written: an explicit null is a value, not an absent field. The run's
/// result is stored with digests taken over it, so a result that reads back
/// differently makes its stored row unreadable.
#[test]
fn run_result_null_structured_output_reads_back_as_present() {
    let result = RunResult {
        reasoning_effort: None,
        text: "null".to_string(),
        session_id: SessionId::new(),
        usage: Usage::default(),
        turns: 1,
        tool_calls: 0,
        terminal_cause_kind: None,
        structured_output: Some(Value::Null),
        extraction_error: None,
        schema_warnings: None,
        skill_diagnostics: None,
        run_usage: None,
        request_usage: Vec::new(),
    };
    let written = serde_json::to_vec(&result).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&written).unwrap()["structured_output"],
        Value::Null
    );
    let reread: RunResult = serde_json::from_slice(&written).unwrap();
    assert_eq!(reread.structured_output, Some(Value::Null));
    assert_eq!(serde_json::to_vec(&reread).unwrap(), written);

    // An absent field stays absent, and a value stays the value.
    let mut absent = result.clone();
    absent.structured_output = None;
    let written = serde_json::to_vec(&absent).unwrap();
    assert!(
        serde_json::from_slice::<Value>(&written)
            .unwrap()
            .get("structured_output")
            .is_none()
    );
    let reread: RunResult = serde_json::from_slice(&written).unwrap();
    assert_eq!(reread.structured_output, None);

    let mut valued = result;
    valued.structured_output = Some(json!({"answer": 1}));
    let reread: RunResult = serde_json::from_slice(&serde_json::to_vec(&valued).unwrap()).unwrap();
    assert_eq!(reread.structured_output, Some(json!({"answer": 1})));
}
