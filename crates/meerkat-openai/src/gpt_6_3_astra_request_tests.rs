//! The Responses request body of the `gpt-6.3-astra` catalog row.
//!
//! OpenAI's guide for moving to GPT-6.3 Astra keeps the request of GPT-6.2
//! Astra and names two things the model does not accept: Pro mode
//! (`reasoning.mode`) and the Ultrafast service tier (`service_tier`). The
//! model page adds persistent reasoning, for which the reasoning effort is
//! left out. Meerkat offers none of the three for the row, so the body it
//! builds is the GPT-6 Astra body under the row's own id: the effort the
//! caller chose (`medium` when the caller names none), the
//! GPT-5.6-and-later prompt-cache options, no `reasoning.mode`, no
//! `service_tier` and nothing of persistent reasoning. A level, mode or
//! context the row does not list is refused before the provider is asked.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::sync::Arc;

use meerkat_core::lifecycle::run_primitive::{OpenAiPromptCacheOptions, ReasoningEffort};
use meerkat_core::model_profile::capabilities::{
    OpenAiPromptCacheMode, OpenAiPromptCacheTtl, OpenAiReasoningContext, OpenAiReasoningMode,
};
use meerkat_core::provider_matrix::OpenAiBackendKind;
use meerkat_core::{Message, OutputSchema, SystemMessage, ToolChoice, ToolDef, UserMessage};
use meerkat_llm_core::{LlmError, LlmRequest, ToolChoiceRefusal};
use serde_json::{Value, json};

use crate::OpenAiClient;

const MODEL: &str = "gpt-6.3-astra";
const EFFORTS: [ReasoningEffort; 5] = [
    ReasoningEffort::Low,
    ReasoningEffort::Medium,
    ReasoningEffort::High,
    ReasoningEffort::XHigh,
    ReasoningEffort::Max,
];

fn lookup_tool() -> Arc<ToolDef> {
    Arc::new(ToolDef {
        audience: Default::default(),
        name: "lookup".into(),
        description: "returns a fixed observation".to_string(),
        input_schema: json!({"type": "object", "properties": {}}),
        provenance: None,
    })
}

fn messages() -> Vec<Message> {
    vec![
        Message::System(SystemMessage::new("You are a careful reviewer.")),
        Message::User(UserMessage::text("Look the entry up.".to_string())),
    ]
}

/// A request that names no effort and offers no tool.
fn plain(model: &str) -> LlmRequest {
    LlmRequest::new(model, messages())
}

/// A request that offers one tool, forces it and asks for `effort`.
fn forced_tool(model: &str, effort: ReasoningEffort) -> LlmRequest {
    LlmRequest::new(model, messages())
        .with_tools(vec![lookup_tool()])
        .with_tool_choice(ToolChoice::Tool {
            name: "lookup".to_string(),
        })
        .with_openai_tag_merge(|tag| tag.reasoning_effort = Some(effort))
}

/// A request that asks for a structured answer in the native schema slot.
fn structured(model: &str) -> LlmRequest {
    let schema = OutputSchema::new(json!({
        "type": "object",
        "properties": {"verdict": {"type": "string"}},
        "required": ["verdict"]
    }))
    .expect("valid schema");
    LlmRequest::new(model, messages())
        .with_openai_tag_merge(|tag| tag.structured_output = Some(schema))
}

/// A request with the prompt-cache defaults a session's request policy sets
/// for a GPT-6 row, and `ttl` as the lifetime.
fn cached(model: &str, ttl: OpenAiPromptCacheTtl) -> LlmRequest {
    LlmRequest::new(model, messages()).with_openai_tag_merge(|tag| {
        tag.prompt_cache_enabled = Some(true);
        tag.prompt_cache_options = Some(OpenAiPromptCacheOptions {
            mode: Some(OpenAiPromptCacheMode::Implicit),
            ttl: Some(ttl),
        });
    })
}

/// Every request shape of these rows, for one model.
fn requests(model: &str) -> Vec<LlmRequest> {
    let mut requests = vec![
        plain(model),
        structured(model),
        cached(model, OpenAiPromptCacheTtl::ThirtyMinutes),
        cached(model, OpenAiPromptCacheTtl::TwelveHours),
    ];
    requests.extend(EFFORTS.map(|effort| forced_tool(model, effort)));
    requests
}

fn body(request: &LlmRequest) -> Value {
    OpenAiClient::new("unused".to_string())
        .build_request_body(request)
        .expect("the row accepts the request")
}

fn assert_refusal(request: &LlmRequest, expected: &str) {
    for &backend in OpenAiBackendKind::ALL {
        let client = crate::reasoning_route_tests::responses_client(backend);
        match client.build_request_body(request) {
            Err(LlmError::InvalidRequest { message }) => {
                assert_eq!(message, expected, "{backend:?}");
            }
            other => panic!("{backend:?} expected a refusal, got {other:?}"),
        }
    }
}

/// The body of a request that forces one tool at effort `max`, member for
/// member.
#[test]
fn forced_tool_request_body_is_compared_whole() {
    assert_eq!(
        body(&forced_tool(MODEL, ReasoningEffort::Max)),
        json!({
            "include": ["reasoning.encrypted_content"],
            "input": [
                {
                    "content": "You are a careful reviewer.",
                    "role": "system",
                    "type": "message"
                },
                {
                    "content": "Look the entry up.",
                    "role": "user",
                    "type": "message"
                }
            ],
            "max_output_tokens": 4096,
            "model": "gpt-6.3-astra",
            "reasoning": {"effort": "max", "summary": "auto"},
            "store": false,
            "stream": true,
            "tool_choice": {"name": "lookup", "type": "function"},
            "tools": [
                {
                    "description": "returns a fixed observation",
                    "name": "lookup",
                    "parameters": {"properties": {}, "type": "object"},
                    "strict": false,
                    "type": "function"
                }
            ]
        })
    );
}

/// Compare within each Responses route so route-specific transformations
/// (such as ChatGPT instructions) must agree across Astra versions.
#[test]
fn every_request_body_is_the_astra_body_under_the_rows_own_id() {
    for &backend in OpenAiBackendKind::ALL {
        let client = crate::reasoning_route_tests::responses_client(backend);
        for mut request in requests(MODEL) {
            // ChatGPT fixes tool choice to auto. Check the refusal first,
            // then compare the permitted tool request at the same effort.
            if backend == OpenAiBackendKind::ChatGptBackend
                && matches!(request.tool_choice, ToolChoice::Tool { .. })
            {
                for model in [MODEL, "gpt-6-astra", "gpt-6.2-astra"] {
                    request.model = model.to_owned();
                    assert!(
                        matches!(
                            client.build_request_body(&request),
                            Err(LlmError::ToolChoiceUnsupported {
                                reason: ToolChoiceRefusal::BackendFixesToolChoice,
                                ..
                            })
                        ),
                        "{model}"
                    );
                }
                request.model = MODEL.to_owned();
                request.tool_choice = ToolChoice::Auto;
            }
            let actual = client.build_request_body(&request).expect("GPT-6.3 Astra");
            for previous in ["gpt-6-astra", "gpt-6.2-astra"] {
                request.model = previous.to_owned();
                let mut expected = client.build_request_body(&request).expect(previous);
                assert_eq!(expected["model"], previous, "{backend:?}");
                expected["model"] = json!(MODEL);
                assert_eq!(actual, expected, "{backend:?} against {previous}");
            }
        }
    }
}

/// What the request says about reasoning and the cache, stated outright: the
/// caller's effort (`medium` when none is named), the cache options as set,
/// and no member for Pro mode, a service tier or persistent reasoning.
#[test]
fn request_body_carries_the_effort_and_cache_options_and_no_unoffered_member() {
    assert_eq!(body(&plain(MODEL))["reasoning"]["effort"], "medium");
    for effort in EFFORTS {
        assert_eq!(
            body(&forced_tool(MODEL, effort))["reasoning"]["effort"],
            effort.as_legacy_str()
        );
    }
    for (ttl, wire) in [
        (OpenAiPromptCacheTtl::ThirtyMinutes, "30m"),
        (OpenAiPromptCacheTtl::TwelveHours, "12h"),
    ] {
        assert_eq!(
            body(&cached(MODEL, ttl))["prompt_cache_options"],
            json!({"mode": "implicit", "ttl": wire})
        );
    }
    assert_eq!(
        body(&structured(MODEL))["text"]["format"]["type"],
        "json_schema"
    );
    for request in requests(MODEL) {
        let body = body(&request);
        let reasoning = body["reasoning"].as_object().expect("reasoning member");
        let mut members: Vec<&str> = reasoning.keys().map(String::as_str).collect();
        members.sort_unstable();
        assert_eq!(members, ["effort", "summary"], "{body}");
        assert!(body.get("service_tier").is_none(), "{body}");
        assert!(!body.to_string().contains("persistent"), "{body}");
        assert_eq!(body["store"], false);
    }
}

/// A level, mode or context the row does not list never reaches the
/// provider: the builder refuses it and names the model and the value.
#[test]
fn unlisted_effort_mode_and_context_are_refused_before_the_provider_is_asked() {
    let none = plain(MODEL)
        .with_openai_tag_merge(|tag| tag.reasoning_effort = Some(ReasoningEffort::None));
    assert_refusal(
        &none,
        "OpenAI model 'gpt-6.3-astra' does not support reasoning effort 'none'",
    );
    for (mode, wire) in [
        (OpenAiReasoningMode::Pro, "pro"),
        (OpenAiReasoningMode::Standard, "standard"),
    ] {
        let request = plain(MODEL).with_openai_tag_merge(|tag| tag.reasoning_mode = Some(mode));
        assert_refusal(
            &request,
            &format!("OpenAI model 'gpt-6.3-astra' does not support reasoning mode '{wire}'"),
        );
    }
    let context = plain(MODEL)
        .with_openai_tag_merge(|tag| tag.reasoning_context = Some(OpenAiReasoningContext::Auto));
    assert_refusal(
        &context,
        "OpenAI model 'gpt-6.3-astra' does not support reasoning context 'auto'",
    );
}
