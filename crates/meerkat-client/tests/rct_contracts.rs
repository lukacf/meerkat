use async_trait::async_trait;
use futures::Stream;
use meerkat_client::LlmClientAdapter;
use meerkat_client::error::LlmError;
use meerkat_client::types::{LlmClient, LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_core::{
    AgentEvent, AgentLlmClient, AssistantBlock, Provider, ProviderMeta, StopReason,
};
use serde_json::json;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::mpsc;

struct MockClient {
    events: Vec<LlmEvent>,
}

#[async_trait]
impl LlmClient for MockClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        _request: &'a LlmRequest,
    ) -> Pin<Box<dyn Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let events = self.events.clone();
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

#[tokio::test]
async fn test_llm_adapter_streaming_contract() -> Result<(), Box<dyn std::error::Error>> {
    let events = vec![
        LlmEvent::TextDelta {
            delta: "hello".to_string(),
            meta: None,
        },
        LlmEvent::ToolCallDelta {
            id: "tc1".to_string(),
            name: Some("tool_a".to_string()),
            args_delta: "{\"foo\":".to_string(),
        },
        LlmEvent::ToolCallDelta {
            id: "tc1".to_string(),
            name: None,
            args_delta: "\"bar\"}".to_string(),
        },
        LlmEvent::ToolCallComplete {
            id: "tc1".to_string(),
            name: "tool_a".to_string(),
            args: json!({"foo":"bar"}),
            meta: None,
        },
        LlmEvent::ToolCallComplete {
            id: "tc2".to_string(),
            name: "tool_b".to_string(),
            args: json!({"baz": true}),
            meta: Some(Box::new(ProviderMeta::Gemini {
                thought_signature: "sig-123".to_string(),
            })),
        },
        LlmEvent::Done {
            outcome: LlmDoneOutcome::success(StopReason::EndTurn),
        },
    ];

    let client = Arc::new(MockClient { events });
    let (tx, mut rx) = mpsc::channel(4);
    let adapter = LlmClientAdapter::with_event_channel(client, "model-x".to_string(), tx);

    let result = adapter.stream_response(&[], &[], 128, None, None).await?;

    let mut text = String::new();
    for block in result.blocks() {
        if let AssistantBlock::Text { text: t, .. } = block {
            text.push_str(t);
        }
    }
    assert_eq!(text, "hello");
    assert_eq!(result.stop_reason(), StopReason::EndTurn);

    let mut tc1 = None;
    let mut tc2 = None;
    for block in result.blocks() {
        if let AssistantBlock::ToolUse {
            id,
            name,
            args,
            meta,
        } = block
        {
            match id.as_str() {
                "tc1" => tc1 = Some((name, args, meta)),
                "tc2" => tc2 = Some((name, args, meta)),
                _ => {}
            }
        }
    }

    let tc1 = tc1.ok_or("buffered tool call missing")?;
    assert_eq!(tc1.0, "tool_a");
    let tc1_args: serde_json::Value = serde_json::from_str(tc1.1.get())?;
    assert_eq!(tc1_args, json!({"foo":"bar"}));
    assert!(tc1.2.is_none());

    let tc2 = tc2.ok_or("complete tool call missing")?;
    assert_eq!(tc2.0, "tool_b");
    let tc2_args: serde_json::Value = serde_json::from_str(tc2.1.get())?;
    assert_eq!(tc2_args, json!({"baz": true}));
    match tc2.2.as_deref() {
        Some(ProviderMeta::Gemini { thought_signature }) => {
            assert_eq!(thought_signature, "sig-123");
        }
        other => return Err(format!("unexpected meta: {other:?}").into()),
    }

    let event = rx.recv().await.ok_or("text delta event missing")?;
    match event {
        AgentEvent::TextDelta { delta, .. } => assert_eq!(delta, "hello"),
        _ => return Err("unexpected event".into()),
    }

    Ok(())
}

#[tokio::test]
async fn test_llm_adapter_event_tap_mirrors_text_delta() -> Result<(), Box<dyn std::error::Error>> {
    let events = vec![
        LlmEvent::TextDelta {
            delta: "tap-delta".to_string(),
            meta: None,
        },
        LlmEvent::Done {
            outcome: LlmDoneOutcome::success(StopReason::EndTurn),
        },
    ];

    let client = Arc::new(MockClient { events });
    let tap = meerkat_core::new_event_tap();
    let (tap_tx, mut tap_rx) = mpsc::channel(16);
    {
        let mut guard = tap.lock();
        *guard = Some(meerkat_core::event_tap::EventTapState {
            tx: tap_tx,
            truncated: AtomicBool::new(false),
        });
    }

    let adapter = LlmClientAdapter::new(client, "model-x".to_string()).with_event_tap(tap);
    let _ = adapter.stream_response(&[], &[], 128, None, None).await?;

    let event = tap_rx.recv().await.ok_or("tap event missing")?;
    match event {
        AgentEvent::TextDelta { delta, .. } => assert_eq!(delta, "tap-delta"),
        _ => return Err("unexpected tap event".into()),
    }

    Ok(())
}

#[test]
fn test_provider_resolution_contract() -> Result<(), Box<dyn std::error::Error>> {
    fn infer(m: &str) -> Provider {
        meerkat_models::infer_provider(m).unwrap_or(Provider::Other)
    }
    assert_eq!(infer("claude-opus-4-8"), Provider::Anthropic);
    assert_eq!(infer("gpt-5.4"), Provider::OpenAI);
    assert_eq!(infer("gemini-3.5-flash"), Provider::Gemini);
    assert_eq!(infer("unknown"), Provider::Other);

    // Phase 6.6 removed the legacy env-precedence credential helpers
    // from this struct. The RKAT_*-preferred env resolution now lives
    // inside the factory's env-var fallback (crates/meerkat/src/factory.rs)
    // and inside the provider-runtime registry's env_lookup seam.
    // This test stays focused on the catalog-backed infer_provider contract above;
    // env-precedence is covered by integration tests that exercise
    // the registry.

    Ok(())
}

#[test]
fn test_inv_006_provider_inference_uses_resolver() {
    let provider = meerkat_models::infer_provider("claude-sonnet-4-6").unwrap_or(Provider::Other);
    assert_eq!(provider, Provider::Anthropic);
}

// The same authored tool reaches four real builders. Inspect Anthropic's
// crate-private builder through a local Messages endpoint; the other three
// expose their built request bodies directly. No provider credentials or
// external endpoint are involved.
#[cfg(all(feature = "anthropic", feature = "gemini", feature = "openai"))]
mod tool_schema_refs {
    use std::sync::Arc;
    use std::time::Duration;

    use axum::{Json, Router, routing::post};
    use futures::StreamExt;
    use meerkat_client::{
        AnthropicClient, GeminiClient, LlmClient, LlmError, LlmRequest, OpenAiClient,
        OpenAiCompatibleClient, OpenAiCompatibleMode,
    };
    use meerkat_core::{Message, ToolDef, UserMessage};
    use serde_json::{Value, json};

    fn request(model: &str, tool: &Arc<ToolDef>) -> LlmRequest {
        LlmRequest::new(model, vec![Message::User(UserMessage::text("lookup"))])
            .with_tools(vec![Arc::clone(tool)])
    }

    fn chat() -> OpenAiCompatibleClient {
        OpenAiCompatibleClient::new(
            OpenAiCompatibleMode::ChatCompletions,
            "fixture-model".into(),
            "http://127.0.0.1:9/v1".into(),
            None,
            true,
            false,
            false,
        )
    }

    const OK_STREAM: &str = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
        "data: {\"type\":\"content_block_stop\"}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );

    #[tokio::test]
    async fn literal_refs_remain_data_on_all_four_tool_wires()
    -> Result<(), Box<dyn std::error::Error>> {
        // One string names a real definition and one is unresolvable. Neither
        // is a schema reference when it appears inside an instance value.
        let literal = json!({
            "$ref": "#/$defs/a~1b~0", "$id": "literal-id",
            "$defs": {"quoted": {"$ref": "urn:literal:only"}}
        });
        let target = json!({"type": "object", "description": "definition"});
        let authored = json!({
            "type": "object", "required": ["$ref", "$defs", "default"],
            "$defs": {"a/b~": target},
            "properties": {
                "$ref": {"type": "object", "default": literal, "example": literal,
                         "examples": [literal], "enum": [literal], "const": literal},
                "$defs": {"$ref": "#/$defs/a~1b~0"},
                "default": {"type": "array", "items": {"$ref": "#/$defs/a~1b~0",
                            "description": "use", "default": literal}}
            }
        });
        let tool = Arc::new(ToolDef::new("lookup", "Look up a value", authored.clone()));
        let mut expected = authored.clone();
        expected
            .as_object_mut()
            .ok_or("expected object root")?
            .remove("$defs");
        expected["properties"]["$defs"] = target;
        expected["properties"]["default"]["items"] = json!({
            "type": "object", "description": "use", "default": literal
        });

        let openai = OpenAiClient::new("test-key".into());
        let openai_request = request("gpt-5.5", &tool);
        let responses_body = openai.build_request_body(&openai_request)?;
        let chat_body = chat().build_chat_completions_body(&openai_request)?;
        assert_eq!(responses_body["tools"][0]["parameters"], expected);
        assert_eq!(chat_body["tools"][0]["function"]["parameters"], expected);

        let gemini = GeminiClient::new("test-key".into());
        let body = gemini.build_request_body(&request("gemini-3.8-flash", &tool))?;
        let mut gemini_expected = expected.clone();
        // The function Schema proto has default and example, but not examples
        // or const, and its repeated-string enum cannot hold this object.
        gemini_expected["properties"]["$ref"] = json!({
            "type": "object", "default": literal, "example": literal
        });
        assert_eq!(
            body["tools"][0]["functionDeclarations"][0]["parameters"],
            gemini_expected
        );

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new().route(
            "/v1/messages",
            post(move |Json(body): Json<Value>| {
                let tx = tx.clone();
                async move {
                    let _ = tx.send(body);
                    ([("content-type", "text/event-stream")], OK_STREAM)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let anthropic = AnthropicClient::builder("test-key".into())
            .base_url(url)
            .request_timeout(Duration::from_secs(10))
            .build()?;
        let anthropic_request = request("claude-sonnet-4-6", &tool);
        let mut stream = anthropic.stream(&anthropic_request);
        while let Some(event) = stream.next().await {
            event?;
        }
        server.abort();
        let body = rx.try_recv()?;
        assert_eq!(body["tools"][0]["input_schema"], expected);
        assert_eq!(tool.input_schema, authored);
        Ok(())
    }

    #[test]
    fn genuine_refs_keep_their_provider_boundaries() -> Result<(), Box<dyn std::error::Error>> {
        let openai = OpenAiClient::new("test-key".into());
        let chat = chat();
        let gemini = GeminiClient::new("test-key".into());
        let anthropic = AnthropicClient::new("test-key".into())?;
        for reference in [
            "#/$defs/Node",
            "https://example.invalid/Node",
            "#/$defs/Missing",
        ] {
            let authored = json!({
                "type": "object", "properties": {"tree": {"$ref": "#/$defs/Node"}},
                "$defs": {"Node": {"type": "array", "items": {"$ref": reference}}}
            });
            let tool = Arc::new(ToolDef::new("lookup", "Look up a value", authored));
            let request_openai = request("gpt-5.5", &tool);
            let responses_body = openai.build_request_body(&request_openai)?;
            let chat_body = chat.build_chat_completions_body(&request_openai)?;
            for parameters in [
                &responses_body["tools"][0]["parameters"],
                &chat_body["tools"][0]["function"]["parameters"],
            ] {
                assert_eq!(parameters["properties"]["tree"]["items"]["$ref"], reference);
                assert!(parameters.get("$defs").is_some());
            }
            // request_pressure builds the same Messages body, without sending.
            for error in [
                anthropic
                    .request_pressure(&request("claude-sonnet-4-6", &tool))
                    .err()
                    .ok_or("Messages accepted a genuine unresolved ref")?,
                gemini
                    .build_request_body(&request("gemini-3.8-flash", &tool))
                    .err()
                    .ok_or("Gemini accepted a genuine unresolved ref")?,
            ] {
                assert!(
                    matches!(error, LlmError::InvalidRequest { message } if message.contains("unresolved $ref") && message.contains(reference))
                );
            }
        }
        Ok(())
    }
}
