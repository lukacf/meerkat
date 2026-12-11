#![cfg(feature = "integration-real-tests")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//!
//! E2E regression tests for the Meerkat native Rust SDK.
//!
//! These tests cover session service lifecycle, structured output across
//! providers, and event capture through the AgentFactory path.
//!
//! Each test requires API keys and makes real API calls. When keys are missing,
//! tests skip gracefully with an informational message.
//!
//! Run with:
//!   cargo test -p meerkat --test live_meerkat_regression -- --ignored --test-threads=1

use async_trait::async_trait;
use futures::StreamExt;
use meerkat::*;
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::image_generation::{
    GenerateImageExecutionPlan, GenerateImageRequest, ImageContinuityTokenSupport,
    ImageFormatPreference, ImageGenerationBackendKind, ImageGenerationIntent,
    ImageGenerationPlanner, ImageGenerationResolvedPlan, ImageGenerationTargetCapabilities,
    ImageGenerationTargetPreference, ImageOperationDenialReason, ImageOperationId,
    ImageOperationTerminalClass, ImageQualityPreference, ImageSizePreference, PromptSource,
    PromptText, SessionModelRoutingStatus, ToolCallId,
};
use meerkat_core::lifecycle::run_primitive::{ModelId, RuntimeExecutionKind};
use meerkat_core::model_profile::catalog::ImageGenerationModelRoute;
use meerkat_core::service::{InitialTurnPolicy, SessionBuildOptions};
use meerkat_core::{
    AgentToolDispatcher, AssistantBlock, BlobStore, BlockAssistantMessage, ContentBlock, ImageData,
    Message, ProviderId, SessionEffect, StopReason, ToolCallView, ToolDef, ToolResult, UserMessage,
};
use meerkat_runtime::{MeerkatMachine, SessionServiceRuntimeExt};
use meerkat_session::ephemeral::{SessionAgent, SessionAgentBuilder, SessionAgentTurnInput};
use meerkat_store::MemoryBlobStore;
use meerkat_tools::builtin::{BuiltinToolConfig, CompositeDispatcher, MemoryTaskStore};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use tempfile::TempDir;
use tokio::sync::mpsc;

#[path = "live_meerkat_regression/optional_tool_contract.rs"]
mod optional_tool_contract;

// ============================================================================
// HELPER FUNCTIONS
// ============================================================================

fn first_env(vars: &[&str]) -> Option<String> {
    for name in vars {
        if let Ok(value) = std::env::var(name) {
            return Some(value);
        }
    }
    None
}

fn anthropic_api_key() -> Option<String> {
    first_env(&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"])
}

#[allow(dead_code)]
fn openai_api_key() -> Option<String> {
    first_env(&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"])
}

#[allow(dead_code)]
fn gemini_api_key() -> Option<String> {
    first_env(&["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"])
}

/// Get the model to use for regression tests (cheaper model by default).
fn smoke_model() -> String {
    std::env::var("SMOKE_MODEL").unwrap_or_else(|_| "claude-sonnet-4-6".to_string())
}

/// The catalog's OpenAI image-generation default, unless
/// `RKAT_OPENAI_IMAGE_MODEL` names another model.
fn openai_image_model() -> String {
    std::env::var("RKAT_OPENAI_IMAGE_MODEL").unwrap_or_else(|_| {
        meerkat_models::default_image_generation_model(meerkat_core::Provider::OpenAI)
            .expect("the catalog has an OpenAI image-generation default")
            .model_id
            .to_string()
    })
}

fn live_image_request(provider: &str, model: &str) -> GenerateImageRequest {
    GenerateImageRequest::new(
        ImageGenerationIntent::Generate {
            prompt: PromptText::new(
                "Generate a simple original image: one teal square centered on a plain white background.",
            )
            .unwrap(),
            prompt_source: PromptSource::ModelDistilled {
                tool_call_id: ToolCallId::new("live-substrate-image-smoke"),
            },
            reference_images: Vec::new(),
        },
        ImageGenerationTargetPreference::Model {
            provider: ProviderId::new(provider),
            model: ModelId::new(model),
        },
        ImageSizePreference::Square1024,
        ImageQualityPreference::Low,
        ImageFormatPreference::Png,
        std::num::NonZeroU32::new(1).unwrap(),
    )
    .unwrap()
}

// ============================================================================
// IMAGE SUBSTRATE LIVE SMOKE
// ============================================================================

mod image_generation_substrate {
    use super::*;

    struct LiveImagePlanner;

    impl ImageGenerationPlanner for LiveImagePlanner {
        fn resolve_image_generation_plan(
            &self,
            status: &SessionModelRoutingStatus,
            _operation_id: ImageOperationId,
            request: &GenerateImageRequest,
        ) -> Result<ImageGenerationResolvedPlan, ImageOperationDenialReason> {
            let ImageGenerationTargetPreference::Model { provider, model } = &request.target else {
                return Err(ImageOperationDenialReason::UnsupportedTarget);
            };
            let capabilities = ImageGenerationTargetCapabilities {
                hosted_image_generation_tool: true,
                native_image_output: true,
                custom_tools: true,
                image_search_grounding: false,
                image_continuity_tokens: ImageContinuityTokenSupport::SameProviderOnly,
            };
            let (provider_model, execution_plan) = match provider.0.as_str() {
                "openai" => {
                    // The catalog owns the route, as in the factory planner.
                    let profile = meerkat_models::image_generation_model(
                        meerkat_core::Provider::OpenAI,
                        model.as_str(),
                    )
                    .ok_or(ImageOperationDenialReason::UnsupportedTarget)?;
                    let output = json!({
                        "size": "square1024",
                        "quality": "low",
                        "output_format": "png"
                    });
                    let (provider_model, backend, provider_plan) = match profile.route {
                        ImageGenerationModelRoute::OpenAiHostedResponsesTool {
                            provider_call_model_id,
                            tool_model_id,
                        } => (
                            ModelId::new(provider_call_model_id.unwrap_or(profile.model_id)),
                            ImageGenerationBackendKind::HostedTool,
                            json!({
                                "tool_name": "image_generation",
                                "model": tool_model_id,
                                "output": output
                            }),
                        ),
                        ImageGenerationModelRoute::OpenAiImagesApi { request_shape } => (
                            model.clone(),
                            ImageGenerationBackendKind::ProviderApi,
                            json!({
                                "endpoint": "generations",
                                "request_shape": request_shape,
                                "output": output
                            }),
                        ),
                        ImageGenerationModelRoute::GeminiNativeModel { .. } => {
                            return Err(ImageOperationDenialReason::UnsupportedTarget);
                        }
                    };
                    (
                        provider_model,
                        GenerateImageExecutionPlan {
                            provider: provider.clone(),
                            backend,
                            max_count: request.count,
                            capabilities,
                            requires_scoped_override: false,
                            provider_plan,
                        },
                    )
                }
                "gemini" | "google" => (
                    model.clone(),
                    GenerateImageExecutionPlan {
                        provider: provider.clone(),
                        backend: ImageGenerationBackendKind::NativeModel,
                        max_count: request.count,
                        capabilities,
                        requires_scoped_override: true,
                        provider_plan: json!({
                            "projection_snapshot_id": "00000000-0000-0000-0000-000000000001",
                            "output": {
                                "aspect_ratio": "square1x1",
                                "image_size": "one_k"
                            }
                        }),
                    },
                ),
                _ => return Err(ImageOperationDenialReason::UnsupportedTarget),
            };
            let machine_routing_model = if execution_plan.requires_scoped_override() {
                provider_model.clone()
            } else {
                status.effective_model.clone()
            };
            Ok(ImageGenerationResolvedPlan {
                provider_model,
                machine_routing_model,
                machine_routing_realtime_capable: false,
                execution_plan,
                projected_messages: Vec::new(),
            })
        }

        fn infer_provider_for_model(&self, model: &str) -> Option<ProviderId> {
            meerkat_models::image_generation_provider_for_model(model)
                .map(|provider| ProviderId::new(provider.as_str()))
        }
    }

    struct ScriptedImageToolCallClient {
        provider: &'static str,
        model: String,
        calls: Mutex<usize>,
    }

    #[async_trait]
    impl LlmClient for ScriptedImageToolCallClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            _request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            let mut guard = self.calls.lock().expect("scripted client lock");
            let call_index = *guard;
            *guard += 1;
            drop(guard);

            let events = if call_index == 0 {
                vec![
                    LlmEvent::ToolCallComplete {
                        id: "live-agent-image-call".to_string(),
                        name: "generate_image".to_string(),
                        args: json!({
                            "request": live_image_request(self.provider, &self.model)
                        }),
                        meta: None,
                    },
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::ToolUse),
                    },
                ]
            } else {
                vec![
                    LlmEvent::TextDelta {
                        delta: "image complete".to_string(),
                        meta: None,
                    },
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    },
                ]
            };
            Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// Hands the image request on and prints how the provider's answer was
    /// read, so that a run that commits no image still says why: the tool
    /// result carries the terminal class, not the HTTP status behind it, and
    /// one run should tell a refused request body (400) from a tier or a
    /// model the key is not served (403, 429, 404). It prints the typed
    /// observation, the image count and the warnings, or the kind of an
    /// executor error; never a response text, a header or a credential.
    struct ObservedImageExecutor {
        inner: Arc<dyn meerkat_llm_core::ImageGenerationExecutor>,
    }

    /// The kind of an executor error with its numbers and without its text.
    fn executor_error_kind(error: &LlmError) -> String {
        match error {
            LlmError::RateLimited { retry_after_ms } => {
                format!("rate_limited retry_after_ms={retry_after_ms:?}")
            }
            LlmError::ServerOverloaded => "server_overloaded".to_string(),
            LlmError::NetworkTimeout { duration_ms } => {
                format!("network_timeout duration_ms={duration_ms}")
            }
            LlmError::ConnectionReset => "connection_reset".to_string(),
            LlmError::ServerError { status, .. } => format!("server_error status={status}"),
            LlmError::InvalidRequest { .. } => "invalid_request".to_string(),
            LlmError::AuthenticationFailed { .. } => "authentication_failed".to_string(),
            LlmError::InvalidApiKey => "invalid_api_key".to_string(),
            LlmError::ModelNotFound { .. } => "model_not_found".to_string(),
            LlmError::QuotaExhausted { .. } => "quota_exhausted".to_string(),
            LlmError::StreamParseError { .. } => "stream_parse_error".to_string(),
            _ => "another kind".to_string(),
        }
    }

    /// The kind of a warning without its text.
    fn warning_kind(warning: &meerkat_core::ImageGenerationWarning) -> &'static str {
        use meerkat_core::ImageGenerationWarning as Warning;
        match warning {
            Warning::ContinuityDegraded => "continuity_degraded",
            Warning::UnsupportedArtifactDropped => "unsupported_artifact_dropped",
            Warning::ProviderReturnedFewerImages { .. } => "provider_returned_fewer_images",
            Warning::ProviderExecutionFailed { .. } => "provider_execution_failed",
            Warning::BlobCommitFailed { .. } => "blob_commit_failed",
            Warning::ProviderTextCaptureFailed { .. } => "provider_text_capture_failed",
        }
    }

    #[async_trait]
    impl meerkat_llm_core::ImageGenerationExecutor for ObservedImageExecutor {
        async fn execute_image_generation(
            &self,
            request: meerkat_llm_core::ProviderImageGenerationRequest,
        ) -> Result<meerkat_llm_core::ProviderImageGenerationOutput, LlmError> {
            let model = request.model.clone();
            let result = self.inner.execute_image_generation(request).await;
            match &result {
                Ok(output) => eprintln!(
                    "[image-substrate] model={model} observation={:?} images={} warnings={:?}",
                    output.terminal_observation,
                    output.images.len(),
                    output.warnings.iter().map(warning_kind).collect::<Vec<_>>()
                ),
                Err(error) => eprintln!(
                    "[image-substrate] model={model} executor error: {}",
                    executor_error_kind(error)
                ),
            }
            result
        }
    }

    async fn run_live_generate_image_substrate(
        provider: &str,
        model: &str,
        executor: Arc<dyn meerkat_llm_core::ImageGenerationExecutor>,
    ) {
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let session = Session::new();
        let session_id = session.id().clone();
        runtime
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should be prepared");
        runtime
            .configure_model_routing_baseline(&session_id, ModelId::new(model), false)
            .await
            .expect("baseline image model should be configured");

        let blob_store = Arc::new(MemoryBlobStore::default());
        let mut dispatcher = CompositeDispatcher::new(
            Arc::new(MemoryTaskStore::new()),
            &BuiltinToolConfig::default(),
            // dogma #299: the composite fails closed without a concrete,
            // caller-owned project root. Use the crate manifest dir (a stable
            // real directory) rather than relying on the removed ambient-CWD
            // fallback; this live image-gen path does not touch apply_patch.
            Some(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
            None,
            None,
            None,
        )
        .expect("builtin dispatcher should construct");
        dispatcher.register_image_generation_tool(
            meerkat_tools::builtin::image_generation::ImageGenerationToolRuntime {
                session_id,
                machine: runtime,
                planner: Arc::new(LiveImagePlanner),
                blob_store: blob_store.clone(),
                executor: Arc::new(ObservedImageExecutor { inner: executor }),
            },
            meerkat_core::ToolCategoryOverride::Enable,
        );

        let raw = RawValue::from_string(
            serde_json::to_string(&json!({
                "request": live_image_request(provider, model)
            }))
            .expect("request should serialize"),
        )
        .expect("request should become raw json");
        let outcome = dispatcher
            .dispatch(ToolCallView {
                id: "live-image-call",
                name: "generate_image",
                args: &raw,
            })
            .await
            .expect("generate_image dispatch should succeed");

        assert_eq!(
            outcome.session_effects.len(),
            1,
            "generated images should be appended to session truth"
        );
        let SessionEffect::AppendAssistantBlocks { blocks } = &outcome.session_effects[0] else {
            panic!("expected assistant image block effect");
        };
        assert_eq!(blocks.len(), 1, "live smoke should commit one image block");

        // JSON object tool outputs are carried as a structured block.
        let data = outcome.result.content[0]
            .structured_data()
            .expect("tool result should be a structured JSON block");
        let result: meerkat_core::image_generation::ImageGenerationToolResult =
            serde_json::from_str(data.get()).expect("tool result should decode");
        assert!(
            matches!(result.terminal, ImageOperationTerminalClass::Generated),
            "image substrate terminal should be Generated, got {:?}",
            result.terminal
        );
        assert_eq!(result.images.len(), 1);
        let payload = blob_store
            .get(&result.images[0].blob_ref.blob_id)
            .await
            .expect("committed image blob should be readable");
        assert!(
            payload.data.len() > 256,
            "committed image payload should contain real image bytes"
        );
        eprintln!(
            "[image-substrate] {provider} model={model} committed {} bytes as {}",
            payload.data.len(),
            result.images[0].media_type.as_str()
        );
    }

    #[tokio::test]
    #[ignore = "lane:e2e-smoke"]
    async fn e2e_smoke_openai_generate_image_substrate() {
        let Some(api_key) = openai_api_key() else {
            eprintln!("Skipping OpenAI substrate image smoke: missing OPENAI_API_KEY");
            return;
        };
        let model = openai_image_model();
        run_live_generate_image_substrate(
            "openai",
            &model,
            Arc::new(meerkat_client::OpenAiClient::new(api_key)),
        )
        .await;
    }

    #[tokio::test]
    #[ignore = "lane:e2e-smoke"]
    async fn e2e_smoke_openai_responses_tool_result_image_output() {
        let Some(api_key) = openai_api_key() else {
            eprintln!("Skipping OpenAI tool-result image smoke: missing OPENAI_API_KEY");
            return;
        };
        let model = std::env::var("RKAT_OPENAI_TEXT_MODEL")
            .or_else(|_| std::env::var("SMOKE_OPENAI_MODEL"))
            .unwrap_or_else(|_| "gpt-5.4".to_string());
        let call_id = "call_meerkat_tool_result_image_smoke";
        let args = RawValue::from_string("{}".to_string()).expect("valid empty args");
        let request = LlmRequest::new(
            &model,
            vec![
                Message::User(UserMessage::text(
                    "A screenshot tool has already returned a tiny PNG. Reply with one short sentence confirming the tool result image was accepted."
                        .to_string(),
                )),
                Message::BlockAssistant(BlockAssistantMessage::new(
                    vec![AssistantBlock::ToolUse {
                        id: call_id.to_string(),
                        name: "capture_screenshot".to_string(),
                        args,
                        meta: None,
                    }],
                    StopReason::ToolUse,
                )),
                Message::tool_results(vec![ToolResult::with_blocks(
                    call_id.to_string(),
                    vec![
                        ContentBlock::Text {
                            text: "Captured a 1x1 PNG smoke-test image.".to_string(),
                        },
                        ContentBlock::Image {
                            media_type: "image/png".to_string(),
                            data: ImageData::Inline {
                                data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=="
                                    .to_string(),
                            },
                        },
                    ],
                    false,
                )]),
            ],
        )
        .with_tools(vec![Arc::new(ToolDef::new(
            "capture_screenshot",
            "Capture a screenshot and return image content.",
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        ))]);

        let client = meerkat_client::OpenAiClient::new(api_key);
        let mut stream = client.stream(&request);
        let mut saw_text = false;
        let mut saw_done = false;
        while let Some(event) = stream.next().await {
            match event {
                Ok(LlmEvent::TextDelta { delta, .. }) => {
                    saw_text |= !delta.trim().is_empty();
                }
                Ok(LlmEvent::Done { outcome, .. }) => {
                    assert!(
                        matches!(outcome, LlmDoneOutcome::Success { .. }),
                        "OpenAI Responses image tool-result smoke should finish successfully, got {outcome:?}"
                    );
                    saw_done = true;
                }
                Ok(_) => {}
                Err(error) => {
                    panic!(
                        "OpenAI Responses rejected or failed image tool-result output for {model}: {error:?}"
                    );
                }
            }
        }

        assert!(saw_text, "OpenAI smoke should stream assistant text");
        assert!(saw_done, "OpenAI smoke should reach Done");
    }

    #[tokio::test]
    #[ignore = "lane:e2e-smoke"]
    async fn e2e_smoke_gemini_generate_image_substrate() {
        let Some(api_key) = gemini_api_key() else {
            eprintln!(
                "Skipping Gemini substrate image smoke: missing GEMINI_API_KEY/RKAT_GEMINI_API_KEY/GOOGLE_API_KEY"
            );
            return;
        };
        let model = std::env::var("RKAT_GEMINI_IMAGE_MODEL")
            .unwrap_or_else(|_| "gemini-3.1-flash-image-preview".into());
        run_live_generate_image_substrate(
            "gemini",
            &model,
            Arc::new(meerkat_client::GeminiClient::new(api_key)),
        )
        .await;
    }

    /// The path and the body the Gemini executor sends for the smoke's plan
    /// of `model`, taken from the real client against a local stand-in. The
    /// client is built with a made-up key as a constructor argument, and the
    /// stand-in answers with no candidate.
    async fn captured_gemini_image_request(model: &str) -> (String, Value) {
        use axum::{Json, Router, extract::State, http::Uri, routing::post};

        type Seen = Arc<Mutex<Vec<(String, Value)>>>;
        async fn reply(State(seen): State<Seen>, uri: Uri, Json(body): Json<Value>) -> Json<Value> {
            seen.lock()
                .expect("seen lock")
                .push((uri.path().to_owned(), body));
            Json(json!({"candidates": []}))
        }

        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let router = Router::new().fallback(post(reply)).with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the stand-in should bind");
        let base_url = format!(
            "http://{}",
            listener.local_addr().expect("the stand-in's address")
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .await
                .expect("the stand-in should serve");
        });

        let request = live_image_request("gemini", model);
        let status = SessionModelRoutingStatus::new(ModelId::new(model), None, None, None);
        let operation_id: ImageOperationId =
            serde_json::from_str("\"00000000-0000-0000-0000-000000000002\"")
                .expect("an operation id");
        let plan = LiveImagePlanner
            .resolve_image_generation_plan(&status, operation_id, &request)
            .expect("the smoke's planner should plan a Gemini model");
        let client =
            meerkat_client::GeminiClient::new_with_base_url("capture-only".to_string(), base_url);
        // The stand-in's empty answer is of no interest; only what was sent is.
        let _ = meerkat_llm_core::ImageGenerationExecutor::execute_image_generation(
            &client,
            meerkat_llm_core::ProviderImageGenerationRequest {
                operation_id,
                model: plan.provider_model.to_string(),
                generate_request: request,
                execution_plan: plan.execution_plan,
                projected_messages: plan.projected_messages,
            },
        )
        .await;
        server.abort();

        let mut seen = seen.lock().expect("seen lock");
        assert_eq!(seen.len(), 1, "the executor should send one request");
        seen.remove(0)
    }

    /// The captured request is the one the diagnostic posts: the named
    /// model's `generateContent` route and the image body. Keyless; it talks
    /// to the local stand-in alone.
    #[tokio::test]
    async fn the_captured_gemini_image_request_is_the_generate_content_request() {
        let (path, body) = captured_gemini_image_request("some-image-model").await;
        assert_eq!(path, "/v1beta/models/some-image-model:generateContent");
        assert_eq!(
            body["generationConfig"]["responseModalities"],
            json!(["IMAGE"])
        );
        assert_eq!(
            body["generationConfig"]["imageConfig"],
            json!({"aspectRatio": "1:1", "imageSize": "1K"})
        );
        assert!(
            body["contents"][0]["parts"][0]["text"]
                .as_str()
                .is_some_and(|text| text.contains("teal square")),
            "the request carries the smoke's prompt"
        );
    }

    /// Removes the member a dot-separated path names from a JSON object and
    /// says whether it was there.
    fn remove_member(body: &mut Value, path: &str) -> bool {
        let mut keys: Vec<&str> = path.split('.').collect();
        let Some(last) = keys.pop() else {
            return false;
        };
        let mut node = body;
        for key in keys {
            match node.get_mut(key) {
                Some(next) => node = next,
                None => return false,
            }
        }
        node.as_object_mut()
            .is_some_and(|object| object.remove(last).is_some())
    }

    /// A member is removed where the path names one and nothing else moves.
    #[test]
    fn remove_member_takes_out_the_named_member_alone() {
        let mut body = json!({"a": {"b": 1, "c": 2}, "d": 3});
        assert!(remove_member(&mut body, "a.b"));
        assert_eq!(body, json!({"a": {"c": 2}, "d": 3}));
        assert!(!remove_member(&mut body, "a.b"), "it is gone");
        assert!(!remove_member(&mut body, "x.y"), "no such parent");
        assert!(!remove_member(&mut body, "d.e"), "the parent is no object");
        assert!(remove_member(&mut body, "d"));
        assert_eq!(body, json!({"a": {"c": 2}}));
    }

    /// What Google answers a Gemini image request for one model, in the
    /// members of a refusal that are safe to print. The smoke above says only
    /// that a call failed and with which HTTP status; this sends the same
    /// request once more and prints the status word of the error, the reason
    /// words of its details, its field violations and its message.
    ///
    /// It runs only when `RKAT_GEMINI_IMAGE_DIAGNOSE_MODEL` names a model, and
    /// it sends ONE request. `RKAT_GEMINI_IMAGE_DIAGNOSE_DROP` may name members
    /// of the body to leave out (dot-separated paths, separated by commas),
    /// so that a request without a refused member can be tried before the
    /// route is changed. A printed text is withheld whole when it holds the
    /// key's value, and is cut at a fixed length; no header and no other
    /// member of the answer is printed.
    #[tokio::test]
    #[ignore = "lane:e2e-smoke"]
    async fn diagnose_gemini_image_request_refusal() {
        let Ok(model) = std::env::var("RKAT_GEMINI_IMAGE_DIAGNOSE_MODEL") else {
            eprintln!(
                "Skipping Gemini image diagnostic: RKAT_GEMINI_IMAGE_DIAGNOSE_MODEL names no model"
            );
            return;
        };
        let Some(api_key) = gemini_api_key() else {
            eprintln!(
                "Skipping Gemini image diagnostic: missing GEMINI_API_KEY/RKAT_GEMINI_API_KEY/GOOGLE_API_KEY"
            );
            return;
        };
        let guarded = |text: &str, limit: usize| -> String {
            if text.contains(api_key.as_str()) {
                "[withheld]".to_string()
            } else {
                text.chars().take(limit).collect()
            }
        };

        let (path, mut body) = captured_gemini_image_request(&model).await;
        if let Ok(dropped) = std::env::var("RKAT_GEMINI_IMAGE_DIAGNOSE_DROP") {
            for member in dropped.split(',').map(str::trim) {
                if member.is_empty() {
                    continue;
                }
                let was_there = remove_member(&mut body, member);
                eprintln!(
                    "[image-diagnostic] left out {}: {}",
                    guarded(member, 200),
                    if was_there {
                        "it was in the body"
                    } else {
                        "it was not in the body"
                    }
                );
            }
        }
        // A transport failure is reported without its text: the error names
        // nothing this run may print.
        let Ok(response) = reqwest::Client::new()
            .post(format!("https://generativelanguage.googleapis.com{path}"))
            .header("x-goog-api-key", api_key.as_str())
            .json(&body)
            .send()
            .await
        else {
            panic!("the diagnostic request was not answered");
        };
        let http_status = response.status().as_u16();
        let answer: Value = response.json().await.unwrap_or(Value::Null);
        eprintln!("[image-diagnostic] model={model} path={path} http_status={http_status}");

        let error = &answer["error"];
        if let Some(word) = error["status"].as_str() {
            eprintln!("[image-diagnostic] error.status={}", guarded(word, 100));
        }
        if let Some(message) = error["message"].as_str() {
            eprintln!("[image-diagnostic] error.message={}", guarded(message, 400));
        }
        for detail in error["details"].as_array().into_iter().flatten() {
            if let Some(reason) = detail["reason"].as_str() {
                eprintln!("[image-diagnostic] detail.reason={}", guarded(reason, 100));
            }
            for violation in detail["fieldViolations"].as_array().into_iter().flatten() {
                eprintln!(
                    "[image-diagnostic] field_violation field={} description={}",
                    guarded(violation["field"].as_str().unwrap_or_default(), 200),
                    guarded(violation["description"].as_str().unwrap_or_default(), 400),
                );
            }
        }
        let image_parts = answer["candidates"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|candidate| {
                candidate["content"]["parts"]
                    .as_array()
                    .into_iter()
                    .flatten()
            })
            .filter(|part| part.get("inlineData").is_some())
            .count();
        eprintln!("[image-diagnostic] image parts in the answer: {image_parts}");
    }

    #[tokio::test]
    #[ignore = "lane:e2e-smoke"]
    async fn e2e_smoke_openai_generate_image_factory_session_turn() {
        let Some(api_key) = openai_api_key() else {
            eprintln!("Skipping OpenAI factory/session image smoke: missing OPENAI_API_KEY");
            return;
        };
        let model = openai_image_model();
        let temp_dir = TempDir::new().unwrap();
        let runtime = Arc::new(MeerkatMachine::ephemeral());
        let blob_store = Arc::new(MemoryBlobStore::default());
        let factory = AgentFactory::new(temp_dir.path().join("sessions"))
            .builtins(true)
            .with_image_generation_machine(runtime.clone());
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_llm_client = Some(Arc::new(ScriptedImageToolCallClient {
            provider: "openai",
            model: model.clone(),
            calls: Mutex::new(0),
        }));
        builder.default_blob_store = Some(blob_store.clone());
        builder.default_image_generation_executor =
            Some(Arc::new(meerkat_client::OpenAiClient::new(api_key)));

        let session = Session::new();
        let session_id = session.id().clone();
        let bindings = runtime
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should be prepared");
        runtime
            .configure_model_routing_baseline(&session_id, ModelId::new("gpt-5.4"), false)
            .await
            .expect("baseline text model should be configured");

        let req = CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: "make an image".to_string().into(),
            system_prompt: meerkat::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::RunImmediately,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(SessionBuildOptions {
                resume_session: Some(session),
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                ..SessionBuildOptions::default()
            }),
            labels: None,
        };
        let (build_tx, _build_rx) = mpsc::channel(8);
        let mut agent = builder
            .build_agent(&req, build_tx)
            .await
            .expect("factory should build runtime-backed image agent");
        let (run_tx, _run_rx) = mpsc::channel(32);
        let result = SessionAgent::run_turn_with_events(
            &mut agent,
            SessionAgentTurnInput {
                work_authorization: None,
                prompt: "make an image".to_string().into(),
                injected_context: Vec::new(),
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                render_metadata: None,
                typed_turn_appends: Vec::new(),
                request_contexts: Vec::new(),
                transcript_identity: None,
                execution_kind: Some(RuntimeExecutionKind::ContentTurn),
            },
            run_tx,
        )
        .await
        .expect("agent turn should complete after generate_image");
        assert_eq!(result.tool_calls, 1);

        let image_ref = agent
            .session()
            .messages()
            .iter()
            .find_map(|message| match message {
                Message::BlockAssistant(blocks) => blocks.blocks.iter().find_map(|block| {
                    if let AssistantBlock::Image { blob_ref, .. } = block {
                        Some(blob_ref.clone())
                    } else {
                        None
                    }
                }),
                _ => None,
            })
            .expect("factory/session path should append assistant image block");
        let payload = blob_store
            .get(&image_ref.blob_id)
            .await
            .expect("factory/session image blob should be readable");
        assert!(
            payload.data.len() > 256,
            "factory/session path should commit real image bytes"
        );
        eprintln!(
            "[image-substrate] factory/session OpenAI model={model} committed {} bytes as {}",
            payload.data.len(),
            image_ref.media_type
        );
    }
}

// ============================================================================
// SCENARIO 22: Session service lifecycle
// ============================================================================

mod scenario_22_session_service_lifecycle {
    use super::*;

    #[tokio::test]
    #[ignore = "lane:e2e-live"]
    async fn e2e_scenario_22_session_service_lifecycle() {
        let Some(_api_key) = anthropic_api_key() else {
            eprintln!("Skipping scenario 22: missing ANTHROPIC_API_KEY");
            return;
        };

        let temp_dir = TempDir::new().unwrap();
        let factory = AgentFactory::new(temp_dir.path().join("sessions")).builtins(true);
        let config = Config::default();

        let service = build_ephemeral_service(factory, config, 10);

        // --- create_session ---
        eprintln!("[scenario 22] Creating session...");
        let create_result = service
            .create_session(CreateSessionRequest {
                injected_context: Vec::new(),
                model: smoke_model(),
                prompt: "I am EphBot. Remember this name.".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,

                initial_turn: InitialTurnPolicy::RunImmediately,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
                build: None,
                labels: None,
            })
            .await
            .expect("create_session should succeed");

        assert!(
            !create_result.text.is_empty(),
            "create_session response text should not be empty"
        );
        let session_id = create_result.session_id.clone();
        eprintln!(
            "[scenario 22] Created session {}, text: {}",
            session_id,
            create_result.text.trim()
        );

        // --- start_turn ---
        eprintln!("[scenario 22] Starting second turn...");
        let turn_result = service
            .start_turn(
                &session_id,
                StartTurnRequest {
                    injected_context: Vec::new(),
                    prompt: "What is my name? Reply in one sentence.".to_string().into(),
                    system_prompt: None,
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
                },
            )
            .await
            .expect("start_turn should succeed");

        assert!(
            turn_result.text.to_lowercase().contains("ephbot"),
            "Second turn should mention EphBot, got: {}",
            turn_result.text
        );
        eprintln!("[scenario 22] Turn 2 OK: {}", turn_result.text.trim());

        // --- read ---
        eprintln!("[scenario 22] Reading session...");
        let view = service
            .read(&session_id)
            .await
            .expect("read should succeed");

        assert!(
            view.state.message_count >= 4,
            "Should have at least 4 messages (user+assistant x2), got {}",
            view.state.message_count
        );
        // is_active means a turn is currently running; after completion it's false
        assert!(
            !view.state.is_active,
            "Session should be idle after turn completes"
        );
        eprintln!(
            "[scenario 22] Read OK: {} messages, active={}",
            view.state.message_count, view.state.is_active
        );

        // --- list ---
        eprintln!("[scenario 22] Listing sessions...");
        let summaries = service
            .list(SessionQuery::default())
            .await
            .expect("list should succeed");

        assert!(
            summaries.iter().any(|s| s.session_id == session_id),
            "Session {session_id} should appear in list results"
        );
        eprintln!("[scenario 22] List OK: {} sessions", summaries.len());

        // --- archive ---
        eprintln!("[scenario 22] Archiving session...");
        service
            .archive(&session_id)
            .await
            .expect("archive should succeed");
        eprintln!("[scenario 22] Archive OK");

        // --- read after archive returns archived view (not error) ---
        let archived_view = service
            .read(&session_id)
            .await
            .expect("archived session should still be readable");
        assert!(
            !archived_view.state.is_active,
            "Archived session should not be active"
        );
        eprintln!("[scenario 22] Post-archive read correctly returned inactive view");
    }
}

// ============================================================================
// SCENARIO 23: Structured output
// ============================================================================

mod scenario_23_structured_output {
    use super::*;

    #[tokio::test]
    #[ignore = "lane:e2e-live"]
    async fn e2e_scenario_23_structured_output() {
        let mut ran_any = false;

        let schema_json = json!({
            "type": "object",
            "properties": {
                "answer": { "type": "string" }
            },
            "required": ["answer"]
        });

        // --- Anthropic ---
        if let Some(_api_key) = anthropic_api_key() {
            eprintln!(
                "[scenario 23] Testing structured output with Anthropic ({})",
                smoke_model()
            );
            let temp_dir = TempDir::new().unwrap();
            let factory = AgentFactory::new(temp_dir.path().join("sessions"));
            let config = Config::default();
            let mut build_config = AgentBuildConfig::new(smoke_model());
            build_config.output_schema = Some(
                OutputSchema::new(schema_json.clone())
                    .expect("schema should be valid")
                    .with_name("answer_schema"),
            );

            let mut agent = factory
                .build_agent(build_config, &config)
                .await
                .expect("Anthropic structured output agent should build");

            let result = agent
                .run("What is the capital of France? Respond in the required JSON format.".into())
                .await
                .expect("Anthropic structured output run should succeed");

            assert!(
                result.structured_output.is_some(),
                "structured_output should be Some for Anthropic"
            );
            let parsed: Value = result.structured_output.unwrap();
            assert!(
                parsed.get("answer").is_some(),
                "Structured output should have 'answer' key, got: {parsed}"
            );
            let answer = parsed["answer"].as_str().unwrap_or("");
            assert!(
                answer.to_lowercase().contains("paris"),
                "Answer should contain Paris, got: {answer}"
            );
            eprintln!("[scenario 23] Anthropic OK: {parsed}");
            ran_any = true;
        } else {
            eprintln!("[scenario 23] Skipping Anthropic: no API key");
        }

        // --- OpenAI ---
        #[cfg(feature = "openai")]
        if let Some(_api_key) = openai_api_key() {
            let openai_model = "gpt-5.4".to_string();
            eprintln!("[scenario 23] Testing structured output with OpenAI ({openai_model})");
            let temp_dir = TempDir::new().unwrap();
            let factory = AgentFactory::new(temp_dir.path().join("sessions"));
            let config = Config::default();
            let mut build_config = AgentBuildConfig::new(openai_model);
            build_config.provider = Some(Provider::OpenAI);
            build_config.output_schema = Some(
                OutputSchema::new(schema_json.clone())
                    .expect("schema should be valid")
                    .with_name("answer_schema"),
            );

            let mut agent = factory
                .build_agent(build_config, &config)
                .await
                .expect("OpenAI structured output agent should build");

            let result = agent
                .run("What is the capital of France? Respond in the required JSON format.".into())
                .await
                .expect("OpenAI structured output run should succeed");

            assert!(
                result.structured_output.is_some(),
                "structured_output should be Some for OpenAI"
            );
            let parsed: Value = result.structured_output.unwrap();
            assert!(
                parsed.get("answer").is_some(),
                "Structured output should have 'answer' key, got: {parsed}"
            );
            let answer = parsed["answer"].as_str().unwrap_or("");
            assert!(
                answer.to_lowercase().contains("paris"),
                "Answer should contain Paris, got: {answer}"
            );
            eprintln!("[scenario 23] OpenAI OK: {parsed}");
            ran_any = true;
        } else {
            eprintln!("[scenario 23] Skipping OpenAI: no API key");
        }

        // --- Gemini ---
        #[cfg(feature = "gemini")]
        if let Some(_api_key) = gemini_api_key() {
            let gemini_model = "gemini-3.5-flash".to_string();
            eprintln!("[scenario 23] Testing structured output with Gemini ({gemini_model})");
            let temp_dir = TempDir::new().unwrap();
            let factory = AgentFactory::new(temp_dir.path().join("sessions"));
            let config = Config::default();
            let mut build_config = AgentBuildConfig::new(gemini_model);
            build_config.provider = Some(Provider::Gemini);
            build_config.output_schema = Some(
                OutputSchema::new(schema_json.clone())
                    .expect("schema should be valid")
                    .with_name("answer_schema"),
            );

            let mut agent = factory
                .build_agent(build_config, &config)
                .await
                .expect("Gemini structured output agent should build");

            let result = agent
                .run("What is the capital of France? Respond in the required JSON format.".into())
                .await
                .expect("Gemini structured output run should succeed");

            assert!(
                result.structured_output.is_some(),
                "structured_output should be Some for Gemini"
            );
            let parsed: Value = result.structured_output.unwrap();
            assert!(
                parsed.get("answer").is_some(),
                "Structured output should have 'answer' key, got: {parsed}"
            );
            let answer = parsed["answer"].as_str().unwrap_or("");
            assert!(
                answer.to_lowercase().contains("paris"),
                "Answer should contain Paris, got: {answer}"
            );
            eprintln!("[scenario 23] Gemini OK: {parsed}");
            ran_any = true;
        } else {
            eprintln!("[scenario 23] Skipping Gemini: no API key");
        }

        assert!(
            ran_any,
            "At least one provider API key must be available for scenario 23"
        );
    }
}

// ============================================================================
// SCENARIO 24: Event capture
// ============================================================================

mod scenario_24_event_capture {
    use super::*;

    #[tokio::test]
    #[ignore = "lane:e2e-live"]
    async fn e2e_scenario_24_event_capture() {
        let Some(_api_key) = anthropic_api_key() else {
            eprintln!("Skipping scenario 24: missing ANTHROPIC_API_KEY");
            return;
        };

        let (event_tx, mut event_rx) = mpsc::channel::<AgentEvent>(256);

        let temp_dir = TempDir::new().unwrap();
        let factory = AgentFactory::new(temp_dir.path().join("sessions"));
        let config = Config::default();
        let mut build_config = AgentBuildConfig::new(smoke_model());
        build_config.event_tx = Some(event_tx);

        let mut agent = factory
            .build_agent(build_config, &config)
            .await
            .expect("Event capture agent should build");

        eprintln!("[scenario 24] Running agent with event capture...");
        let result = agent
            .run("Write one sentence about Rust programming.".into())
            .await
            .expect("Event capture run should succeed");

        // Collect all events from the channel
        let mut events = Vec::new();
        while let Ok(event) = event_rx.try_recv() {
            events.push(event);
        }
        eprintln!("[scenario 24] Captured {} events", events.len());

        // Assert at least one RunStarted event
        let has_run_started = events
            .iter()
            .any(|e| matches!(e, AgentEvent::RunStarted { .. }));
        assert!(
            has_run_started,
            "Should have at least one RunStarted event among {} captured events",
            events.len()
        );

        // Assert at least one TextDelta event
        let has_text_delta = events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { .. }));
        assert!(
            has_text_delta,
            "Should have at least one TextDelta event among {} captured events",
            events.len()
        );

        // Assert result is non-empty with at least one turn
        assert!(!result.text.is_empty(), "Result text should not be empty");
        assert!(
            result.turns >= 1,
            "Should have at least 1 turn, got {}",
            result.turns
        );

        eprintln!(
            "[scenario 24] OK: {} events, {} turns, text={}",
            events.len(),
            result.turns,
            result.text.trim()
        );
    }
}
