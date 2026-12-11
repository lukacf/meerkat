//! Selecting a Gemini image model by name.
//!
//! The planner the factory composes sends a request that names a cataloged
//! image model to that model and a request that names none to the provider's
//! default. The rows here run it with the Gemini crate's own profile and
//! client against a local stand-in for the API; no row needs a credential.

use std::sync::{Arc, Mutex};

use axum::{Json, Router, extract::State, http::Uri, routing::post};
use meerkat_core::image_generation::{
    GenerateImageRequest, ImageFormatPreference, ImageGenerationBackendKind, ImageGenerationIntent,
    ImageGenerationPlanner, ImageGenerationTargetPreference, ImageGenerationToolResult,
    ImageOperationId, ImageOperationTerminalClass, ImageQualityPreference, ImageSizePreference,
    PromptSource, PromptText, SessionModelRoutingStatus, ToolCallId,
};
use meerkat_core::lifecycle::run_primitive::ModelId;
use meerkat_core::{
    AgentToolDispatcher, BlobStore, Provider, ProviderId, Session, SessionEffect, ToolCallView,
    ToolCategoryOverride,
};
use meerkat_gemini::image_generation::{GeminiImageAspectRatio, GeminiImageSize};
use meerkat_gemini::{
    GeminiClient, GeminiImageGenerationProfile, GeminiImageOutputOptions, GeminiImageTurnPlan,
};
use meerkat_runtime::{MeerkatMachine, SessionServiceRuntimeExt};
use meerkat_store::MemoryBlobStore;
use meerkat_tools::builtin::image_generation::ImageGenerationToolRuntime;
use meerkat_tools::builtin::{BuiltinToolConfig, CompositeDispatcher, MemoryTaskStore};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::CompositeImageGenerationPlanner;

/// The image model a request selects only by naming it.
const NAMED_MODEL: &str = "gemini-nano-banana-3";
/// The Gemini image default, which a request that names no model keeps.
const DEFAULT_MODEL: &str = "gemini-nano-banana-2.1";

/// The planner as the factory composes it for a host whose one image provider
/// is Gemini.
fn gemini_planner() -> CompositeImageGenerationPlanner {
    CompositeImageGenerationPlanner::new(vec![Arc::new(GeminiImageGenerationProfile)])
}

fn generate_request(target: ImageGenerationTargetPreference) -> GenerateImageRequest {
    GenerateImageRequest::new(
        ImageGenerationIntent::Generate {
            prompt: PromptText::new("draw a cat").unwrap(),
            prompt_source: PromptSource::ModelDistilled {
                tool_call_id: ToolCallId::new("tool-call"),
            },
            reference_images: Vec::new(),
        },
        target,
        ImageSizePreference::Square1024,
        ImageQualityPreference::Auto,
        ImageFormatPreference::Png,
        std::num::NonZeroU32::MIN,
    )
    .unwrap()
}

/// A session whose own model belongs to a provider other than the image
/// provider, so that nothing but the request's target can choose the model.
fn other_provider_session() -> SessionModelRoutingStatus {
    SessionModelRoutingStatus::new(ModelId::new("gpt-5.5"), None, None, None)
        .with_session_provider(Some(Provider::OpenAI))
}

/// A request that names Nano Banana 3 is sent to that model on the native
/// route, under provider gemini and under its alias; a request that names the
/// model alone finds its provider in the catalog; a request that names no
/// model keeps the default.
#[test]
fn a_request_reaches_nano_banana_3_only_by_naming_it() {
    let planner = gemini_planner();
    let status = other_provider_session();
    let operation_id: ImageOperationId =
        serde_json::from_str("\"00000000-0000-0000-0000-000000000000\"").unwrap();

    for provider in ["gemini", "google"] {
        let plan = planner
            .resolve_image_generation_plan(
                &status,
                operation_id,
                &generate_request(ImageGenerationTargetPreference::Model {
                    provider: ProviderId::new(provider),
                    model: ModelId::new(NAMED_MODEL),
                }),
            )
            .unwrap_or_else(|reason| {
                panic!("provider {provider} with the named model must plan, got {reason:?}")
            });
        assert_eq!(plan.provider_model.as_str(), NAMED_MODEL);
        assert_eq!(plan.machine_routing_model.as_str(), NAMED_MODEL);
        assert!(!plan.machine_routing_realtime_capable);
        assert_eq!(plan.execution_plan.provider.0, "gemini");
        assert_eq!(
            plan.execution_plan.backend,
            ImageGenerationBackendKind::NativeModel
        );
        assert!(plan.execution_plan.requires_scoped_override());
        let turn_plan: GeminiImageTurnPlan =
            serde_json::from_value(plan.execution_plan.provider_plan).unwrap();
        assert_eq!(
            turn_plan.output,
            GeminiImageOutputOptions {
                aspect_ratio: GeminiImageAspectRatio::Square1x1,
                image_size: Some(GeminiImageSize::OneK),
            }
        );
    }

    assert_eq!(
        planner
            .infer_provider_for_model(NAMED_MODEL)
            .map(|provider| provider.0),
        Some("gemini".to_string()),
        "a request that names the model alone must find its provider"
    );

    let default_plan = planner
        .resolve_image_generation_plan(
            &status,
            operation_id,
            &generate_request(ImageGenerationTargetPreference::ProviderDefault {
                provider: ProviderId::new("gemini"),
            }),
        )
        .expect("provider gemini without a model must plan");
    assert_eq!(default_plan.provider_model.as_str(), DEFAULT_MODEL);
}

/// A local stand-in for the Gemini API: it answers every POST with one canned
/// image answer and records the path and the body of each request.
struct ImageStub {
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    base_url: String,
    task: tokio::task::JoinHandle<()>,
}

type ImageStubState = (Arc<Mutex<Vec<(String, Value)>>>, &'static str);

impl ImageStub {
    async fn start(image_base64: &'static str) -> Self {
        async fn reply(
            State((requests, image_base64)): State<ImageStubState>,
            uri: Uri,
            Json(body): Json<Value>,
        ) -> Json<Value> {
            requests.lock().unwrap().push((uri.path().to_owned(), body));
            Json(json!({
                "responseId": "stub-image-answer",
                "candidates": [{
                    "content": {
                        "parts": [{
                            "inlineData": {
                                "mimeType": "image/jpeg",
                                "data": image_base64
                            }
                        }]
                    },
                    "finishReason": "STOP"
                }]
            }))
        }
        let requests = Arc::new(Mutex::new(Vec::new()));
        let router = Router::new()
            .fallback(post(reply))
            .with_state((requests.clone(), image_base64));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            requests,
            base_url,
            task,
        }
    }
}

impl Drop for ImageStub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `generate_image`, asked for Nano Banana 3 through the builtin dispatcher,
/// is planned from the catalog, sent on that model's own `generateContent`
/// route, and the image bytes of the answer are the bytes the blob store
/// holds. It is the same path a live call takes, with the API stood in for.
#[tokio::test]
async fn generate_image_naming_nano_banana_3_stores_the_bytes_the_route_returns() {
    const IMAGE_BASE64: &str = "Y2FubmVkIGltYWdlIGJ5dGVzIGZvciB0aGUgbmFtZWQgbW9kZWw=";
    const PROMPT: &str = "one teal square centered on a plain white background";
    let stub = ImageStub::start(IMAGE_BASE64).await;

    let runtime = Arc::new(MeerkatMachine::ephemeral());
    let session_id = Session::new().id().clone();
    runtime
        .prepare_bindings(session_id.clone())
        .await
        .expect("runtime bindings should be prepared");
    runtime
        .configure_model_routing_baseline(&session_id, ModelId::new("gemini-3.5-flash"), false)
        .await
        .expect("the session's own text model should be configured");

    let blob_store = Arc::new(MemoryBlobStore::default());
    // The dispatcher wants a project root of its caller's; the image tool
    // touches no file under it.
    let project_root = tempfile::tempdir().expect("a project root");
    let mut dispatcher = CompositeDispatcher::new(
        Arc::new(MemoryTaskStore::new()),
        &BuiltinToolConfig::default(),
        Some(project_root.path().to_path_buf()),
        None,
        None,
        None,
    )
    .expect("builtin dispatcher should construct");
    dispatcher.register_image_generation_tool(
        ImageGenerationToolRuntime {
            session_id,
            machine: runtime,
            planner: Arc::new(gemini_planner()),
            blob_store: blob_store.clone(),
            executor: Arc::new(GeminiClient::new_with_base_url(
                "test-key".to_string(),
                stub.base_url.clone(),
            )),
        },
        ToolCategoryOverride::Enable,
    );

    let args = RawValue::from_string(
        json!({
            "request": {
                "intent": "generate",
                "prompt": PROMPT,
                "provider": "gemini",
                "model": NAMED_MODEL,
                "size": "1024x1024"
            }
        })
        .to_string(),
    )
    .expect("tool arguments should become raw json");
    let outcome = dispatcher
        .dispatch(ToolCallView {
            id: "named-model-image-call",
            name: "generate_image",
            args: &args,
        })
        .await
        .expect("generate_image dispatch should succeed");

    let data = outcome.result.content[0]
        .structured_data()
        .expect("tool result should be a structured JSON block");
    let result: ImageGenerationToolResult =
        serde_json::from_str(data.get()).expect("tool result should decode");
    assert!(
        matches!(result.terminal, ImageOperationTerminalClass::Generated),
        "the image operation should end Generated, got {:?}",
        result.terminal
    );
    assert_eq!(result.images.len(), 1);
    assert_eq!(result.images[0].media_type.as_str(), "image/jpeg");
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);

    assert_eq!(
        outcome.session_effects.len(),
        1,
        "the generated image should be appended to the session"
    );
    let SessionEffect::AppendAssistantBlocks { blocks } = &outcome.session_effects[0] else {
        panic!("expected an assistant image block effect");
    };
    assert_eq!(blocks.len(), 1);

    // The blob the result names holds exactly the bytes the route returned.
    let payload = blob_store
        .get(&result.images[0].blob_ref.blob_id)
        .await
        .expect("the committed image blob should be readable");
    assert_eq!(payload.data, IMAGE_BASE64);
    assert_eq!(payload.media_type, "image/jpeg");

    // One request went out, on the named model's own route, in the body the
    // Gemini image route sends: the prompt and a generation config of the
    // image modality and the image config alone.
    let requests = stub.requests.lock().unwrap();
    assert_eq!(requests.len(), 1, "{requests:?}");
    let (path, body) = &requests[0];
    assert_eq!(path, "/v1beta/models/gemini-nano-banana-3:generateContent");
    assert_eq!(
        body["generationConfig"],
        json!({
            "responseModalities": ["IMAGE"],
            "imageConfig": {"aspectRatio": "1:1", "imageSize": "1K"}
        })
    );
    assert_eq!(body["contents"][0]["parts"][0]["text"], PROMPT);
}
