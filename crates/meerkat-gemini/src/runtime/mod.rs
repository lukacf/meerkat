//! Google provider runtime (Gemini API, Vertex AI, Code Assist).

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
pub mod oauth;

use std::sync::Arc;

use async_trait::async_trait;

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
use meerkat_core::AuthError;
#[cfg(all(not(target_arch = "wasm32"), feature = "adc"))]
use meerkat_core::HttpAuthorizer;
use meerkat_core::{AuthLease, AuthMetadata, Provider};
#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
use serde::Deserialize;

#[cfg(not(all(not(target_arch = "wasm32"), feature = "oauth")))]
use meerkat_auth_core::resolver::interactive_login_error;
#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
use meerkat_auth_core::resolver::{
    ManagedStoreLifecycle, OAuthLoginCredentialAdmission, load_managed_store_tokens_with_lifecycle,
    prepare_managed_store_oauth_refresh_under_lock, resolve_oauth_login_credential_disposition,
};
use meerkat_auth_core::resolver::{
    finalize_auth_metadata, observe_simple_secret_readiness, resolve_external_authorizer,
    resolve_simple_secret,
};
#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
use meerkat_auth_core::{
    auth_store::PersistedAuthMode, oauth_flow::validate_oauth_target_for_auth_mode,
};
#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "adc", feature = "copilot", feature = "oauth")
))]
use meerkat_llm_core::provider_runtime::binding::DynamicLease;
use meerkat_llm_core::provider_runtime::binding::{
    NormalizedAuthMethod, NormalizedBackendKind, ResolvedConnection, ResolvedTextTarget,
    StaticLease, ValidatedBinding,
};
use meerkat_llm_core::provider_runtime::errors::{
    ProviderAuthError, ProviderBindingError, ProviderClientError,
};
use meerkat_llm_core::provider_runtime::registry::ResolverEnvironment;
use meerkat_llm_core::provider_runtime::runtime::{
    AccountModelLookup, CredentialReadiness, ProviderRuntime,
};
use meerkat_llm_core::{ImageGenerationExecutor, LlmClient};

pub use meerkat_core::provider_matrix::google::{GoogleAuthMethod, GoogleBackendKind};

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
struct ManagedGoogleOauthCredential {
    access_token: Arc<str>,
    publication: meerkat_core::auth::lifecycle::TokenLifecyclePublication,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
struct ManagedGoogleOauthAuthorizer {
    env: ResolverEnvironment,
    binding: ValidatedBinding,
    metadata: AuthMetadata,
    runtime: oauth::GoogleCodeAssistOAuthRuntime,
    cached: std::sync::Mutex<Option<ManagedGoogleOauthCredential>>,
    /// The access tokens requests were signed with, a refreshed-out one
    /// included.
    signed_tokens: meerkat_core::auth::SignedCredentials,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
impl ManagedGoogleOauthAuthorizer {
    async fn new(
        env: &ResolverEnvironment,
        binding: &ValidatedBinding,
        metadata: &AuthMetadata,
        tokens: &meerkat_core::auth::PersistedTokens,
    ) -> Result<Self, ProviderAuthError> {
        let persistence = env
            .provider_auth_persistence()
            .cloned()
            .ok_or(ProviderAuthError::Auth(AuthError::HostOwnedUnavailable))?;
        let key =
            meerkat_core::auth::TokenKey::from_credential_identity(binding.credential_identity());
        let runtime = oauth::GoogleCodeAssistOAuthRuntime::new(
            persistence,
            oauth::code_assist_endpoints("http://127.0.0.1:0/callback"),
            key,
        );
        let mut retained_env = env.clone();
        // Force is a resolution instruction, not a retained per-request policy.
        retained_env.force_refresh = false;
        let authorizer = Self {
            env: retained_env,
            binding: binding.clone(),
            metadata: metadata.clone(),
            runtime,
            cached: std::sync::Mutex::new(None),
            signed_tokens: meerkat_core::auth::SignedCredentials::new(),
        };
        let lease = authorizer.lease_key();
        // Unattended setup never waits behind an operating-system credential
        // call that holds the lease.
        let guard = meerkat_core::acquire_auth_login_lifecycle_guard_for_unattended(&lease)
            .await
            .ok_or(ProviderAuthError::Auth(AuthError::CredentialAccessPending))?;
        let (snapshot, lifecycle) =
            meerkat_auth_core::resolver::observe_existing_managed_store_lifecycle_with_guard(
                &authorizer.env,
                &authorizer.binding,
                &guard,
            )?;
        if lifecycle != ManagedStoreLifecycle::Authorized {
            return Err(ProviderAuthError::Auth(AuthError::RefreshRequired));
        }
        let cached = authorizer
            .credential_from_tokens(tokens, &snapshot)
            .map_err(ProviderAuthError::Auth)?;
        *authorizer
            .cached
            .lock()
            .map_err(|_| ProviderAuthError::Auth(AuthError::HostOwnedUnavailable))? = Some(cached);
        drop(guard);
        Ok(authorizer)
    }

    fn lease_key(&self) -> meerkat_core::handles::LeaseKey {
        meerkat_core::handles::LeaseKey::from_credential_identity(
            self.binding.credential_identity(),
        )
    }

    fn provider_error(error: ProviderAuthError) -> AuthError {
        match error {
            ProviderAuthError::Auth(error) => error,
            other => AuthError::RefreshFailed(other.to_string()),
        }
    }

    fn credential_from_tokens(
        &self,
        tokens: &meerkat_core::auth::PersistedTokens,
        snapshot: &meerkat_core::handles::AuthLeaseSnapshot,
    ) -> Result<ManagedGoogleOauthCredential, AuthError> {
        use meerkat_core::generated::auth_lease_durable_lifecycle_marker as marker;
        if marker::marker_relation_for_tokens_and_snapshot(tokens, snapshot, self.runtime.key())
            != marker::AuthLeaseDurableMarkerRelation::Matches
        {
            return Err(AuthError::StaleCredential);
        }
        // These providers select account metadata from optional ID-token claims.
        // An absent optional claim does not change the retained selected route.
        let claimed_account = tokens
            .id_token
            .as_deref()
            .and_then(|token| meerkat_auth_core::auth_oauth::jwt::decode_payload(token).ok())
            .and_then(|claims| {
                let lifted = oauth::GoogleIdClaims::lift_from_claims(&claims.raw);
                lifted.user_id.or(lifted.email)
            });
        if claimed_account.is_some() && claimed_account != self.metadata.account_id {
            return Err(AuthError::ResolveRequired(
                "managed Google OAuth credential no longer matches the selected account".into(),
            ));
        }
        let publication =
            meerkat_core::tokens_lifecycle_publication(tokens).ok_or(AuthError::StaleCredential)?;
        let access_token = tokens
            .primary_secret
            .as_deref()
            .ok_or(AuthError::MissingSecret)?;
        Ok(ManagedGoogleOauthCredential {
            access_token: Arc::from(access_token),
            publication,
        })
    }

    fn cache_matches(
        cached: &ManagedGoogleOauthCredential,
        current: &meerkat_core::handles::AuthLeaseSnapshot,
    ) -> bool {
        // The cached record's marker names the publication with the marker
        // generation the lease records for it.
        current.credential_present
            && cached.publication.generation == Some(current.marker_generation())
            && Some(cached.publication.expires_at) == current.expires_at
            && cached.publication.credential_published_at_millis
                == current.credential_published_at_millis
    }

    // The returned guard keeps the actual owner current through the caller's
    // synchronous header copy. No cache guard or lifecycle guard spans HTTP.
    async fn current_credential(
        &self,
    ) -> Result<(meerkat_core::AuthLoginLifecycleGuard, Arc<str>), AuthError> {
        let lease = self.lease_key();
        // A request never waits behind an operating-system credential call
        // that holds the lease: it answers pending at once.
        let guard = meerkat_core::acquire_auth_login_lifecycle_guard_for_unattended(&lease)
            .await
            .ok_or(AuthError::CredentialAccessPending)?;
        let (snapshot, lifecycle) =
            match meerkat_auth_core::resolver::observe_existing_managed_store_lifecycle_with_guard(
                &self.env,
                &self.binding,
                &guard,
            ) {
                Ok(current) => current,
                Err(error) => {
                    *self
                        .cached
                        .lock()
                        .map_err(|_| AuthError::HostOwnedUnavailable)? = None;
                    return Err(Self::provider_error(error));
                }
            };
        if lifecycle == ManagedStoreLifecycle::Authorized {
            let cache = self
                .cached
                .lock()
                .map_err(|_| AuthError::HostOwnedUnavailable)?;
            if let Some(cached) = cache
                .as_ref()
                .filter(|cached| Self::cache_matches(cached, &snapshot))
            {
                return Ok((guard, Arc::clone(&cached.access_token)));
            }
        }
        drop(guard);

        let mut loaded =
            meerkat_auth_core::resolver::load_existing_managed_store_tokens_with_lifecycle(
                &self.env,
                &self.binding,
            )
            .await
            .map_err(Self::provider_error)?;
        match resolve_oauth_login_credential_disposition(
            &self.env,
            &self.binding,
            loaded.tokens.primary_secret.is_some(),
        )
        .map_err(Self::provider_error)?
        {
            OAuthLoginCredentialAdmission::UseCached => {}
            OAuthLoginCredentialAdmission::BeginRefresh => {
                loaded.release_prelock_lifecycle_guard();
                let env = self.env.clone();
                let binding = self.binding.clone();
                let prepare: oauth::TokenPrepareFn = Box::new(move |fence, locked, mode| {
                    Box::pin(async move {
                        meerkat_auth_core::resolver::prepare_existing_managed_store_oauth_refresh_under_lock(
                            fence, &env, &binding, loaded, locked, mode,
                        ).await.map_err(meerkat_auth_core::resolver::refresh_error_from_provider)
                    })
                });
                self.runtime
                    .refresh_tokens_with_locked_preparation(prepare, false)
                    .await
                    .map_err(|error| {
                        Self::provider_error(google_code_assist_oauth_refresh_error(
                            error,
                            String::new(),
                        ))
                    })?;
                // A returned exchange value is not cache authority. Re-read only
                // on this cold path and bind the exact committed current owner.
                loaded =
                    meerkat_auth_core::resolver::load_existing_managed_store_tokens_with_lifecycle(
                        &self.env,
                        &self.binding,
                    )
                    .await
                    .map_err(Self::provider_error)?;
            }
        }
        let guard = loaded
            .lifecycle_guard
            .take()
            .ok_or(AuthError::LeaseAbsent)?;
        let (snapshot, lifecycle) =
            meerkat_auth_core::resolver::observe_existing_managed_store_lifecycle_with_guard(
                &self.env,
                &self.binding,
                &guard,
            )
            .map_err(Self::provider_error)?;
        if lifecycle != ManagedStoreLifecycle::Authorized {
            return Err(AuthError::RefreshRequired);
        }
        let cached = self.credential_from_tokens(&loaded.tokens, &snapshot)?;
        let access_token = Arc::clone(&cached.access_token);
        *self
            .cached
            .lock()
            .map_err(|_| AuthError::HostOwnedUnavailable)? = Some(cached);
        Ok((guard, access_token))
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
#[async_trait]
impl meerkat_core::HttpAuthorizer for ManagedGoogleOauthAuthorizer {
    async fn prepare_request(&self) -> Result<(), AuthError> {
        self.current_credential().await.map(|_| ())
    }

    async fn authorize(
        &self,
        req: &mut meerkat_core::HttpAuthorizationRequest<'_>,
    ) -> Result<(), AuthError> {
        let (_guard, access_token) = self.current_credential().await?;
        self.signed_tokens.record(&access_token);
        req.headers
            .push(("Authorization".into(), format!("Bearer {access_token}")));
        Ok(())
    }

    fn visit_signed_credentials(&self, visit: &mut dyn FnMut(&str)) {
        self.signed_tokens.visit(visit);
    }

    fn label(&self) -> &'static str {
        "managed-google-oauth"
    }

    fn persistence_authority_id(&self) -> Option<meerkat_core::auth::ProviderAuthPersistenceId> {
        self.env
            .provider_auth_persistence()
            .map(|persistence| persistence.authority_id())
    }

    fn expires_at(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        let snapshot = self
            .env
            .auth_lease_handle
            .as_ref()?
            .snapshot(&self.lease_key());
        chrono::DateTime::from_timestamp(i64::try_from(snapshot.expires_at?).ok()?, 0)
    }
}

fn configured_or_default_base_url(
    backend_kind: GoogleBackendKind,
    backend_profile: &meerkat_core::BackendProfile,
) -> Option<String> {
    backend_profile
        .base_url
        .clone()
        .filter(|u| !u.is_empty())
        .or_else(|| {
            let default = backend_kind.default_base_url();
            (!default.is_empty()).then(|| default.to_string())
        })
}

#[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
struct GeminiCopilotChatClient {
    inner: Arc<dyn LlmClient>,
}

/// The catalog capabilities a Gemini model's GitHub Copilot route client is
/// built with.
#[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
struct CopilotGeminiRouteTarget {
    supports_temperature: bool,
    supports_image_input: bool,
    supports_image_tool_results: bool,
}

/// A native-only catalog row cannot establish availability while the
/// account list is missing. A listed model uses its account endpoint.
#[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
fn optimistic_gemini_endpoint(
    model: &str,
) -> Result<meerkat_copilot::CopilotEndpoint, ProviderClientError> {
    if meerkat_models::capabilities_for(Provider::Gemini, model)
        .is_some_and(|row| !row.covers_google_backend(GoogleBackendKind::Copilot))
    {
        return Err(ProviderClientError::ClientInit(format!(
            "Copilot must list Gemini model '{model}' before it can be used"
        )));
    }
    meerkat_copilot::CopilotEndpoint::optimistic_for_provider(Provider::Gemini).ok_or_else(|| {
        ProviderClientError::ClientInit("Copilot has no optimistic Gemini route".to_string())
    })
}

/// The client that serves a Gemini model's GitHub Copilot route: the shared
/// Chat Completions client behind the Gemini adapter. `wire_model` is the id
/// the account lists the model under; it is the spec's model, the one the
/// Chat Completions client names on the wire, while requests keep the
/// session's model.
#[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
fn copilot_gemini_route_client(
    chat_factory: &dyn meerkat_copilot::CopilotChatCompletionsClientFactory,
    api_base: String,
    authorizer: Arc<dyn meerkat_core::HttpAuthorizer>,
    target: &CopilotGeminiRouteTarget,
    wire_model: &str,
) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
    let client = chat_factory.build(
        meerkat_copilot::CopilotChatCompletionsClientSpec::new(
            Provider::Gemini,
            wire_model.to_string(),
            api_base,
            authorizer,
            target.supports_temperature,
            true,
            true,
            target.supports_image_tool_results,
        )
        .with_image_input_support(target.supports_image_input),
    )?;
    Ok(Arc::new(GeminiCopilotChatClient { inner: client }))
}

#[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
impl GeminiCopilotChatClient {
    fn unsupported(field: &str) -> meerkat_llm_core::LlmError {
        meerkat_llm_core::LlmError::InvalidRequest {
            message: format!(
                "Gemini Copilot Chat Completions does not support provider parameter '{field}'"
            ),
        }
    }

    fn lower_request(
        &self,
        request: &meerkat_llm_core::LlmRequest,
    ) -> Result<meerkat_llm_core::LlmRequest, meerkat_llm_core::LlmError> {
        use meerkat_core::lifecycle::run_primitive::{
            GeminiThinkingLevel, OpenAiProviderTag, ProviderTag, ReasoningEffort,
        };

        let Some(provider_params) = request.provider_params.as_ref() else {
            return Ok(request.clone());
        };
        let ProviderTag::Gemini(tag) = provider_params else {
            return Err(Self::unsupported("non_gemini_provider_tag"));
        };
        let unsupported = [
            (tag.thinking_budget.is_some(), "thinking_budget"),
            (tag.top_k.is_some(), "top_k"),
            (tag.top_p.is_some(), "top_p"),
            (tag.google_search.is_some(), "google_search"),
            (tag.candidate_count.is_some(), "candidate_count"),
            (tag.cached_content_name.is_some(), "cached_content_name"),
            // The request-local level names a level this route's effort
            // field cannot carry; it is never resolved for this route.
            (
                tag.resolved_thinking_level.is_some(),
                "resolved_thinking_level",
            ),
        ]
        .into_iter()
        .find_map(|(present, field)| present.then_some(field));
        if let Some(field) = unsupported {
            return Err(Self::unsupported(field));
        }
        let nested_level = if let Some(thinking) = tag.thinking.as_ref() {
            if thinking.include_thoughts.is_some() {
                return Err(Self::unsupported("thinking.include_thoughts"));
            }
            if thinking.thinking_budget.is_some() {
                return Err(Self::unsupported("thinking.thinking_budget"));
            }
            thinking.thinking_level
        } else {
            None
        };
        if let (Some(nested), Some(flat)) = (nested_level, tag.thinking_level)
            && nested != flat
        {
            return Err(meerkat_llm_core::LlmError::InvalidRequest {
                message: "Gemini Copilot thinking levels disagree between typed and flat fields"
                    .to_string(),
            });
        }
        let reasoning_effort = match nested_level.or(tag.thinking_level) {
            Some(GeminiThinkingLevel::Minimal) => {
                return Err(Self::unsupported("thinking_level=minimal"));
            }
            Some(GeminiThinkingLevel::Low) => Some(ReasoningEffort::Low),
            Some(GeminiThinkingLevel::Medium) => Some(ReasoningEffort::Medium),
            Some(GeminiThinkingLevel::High) => Some(ReasoningEffort::High),
            None => None,
        };
        let mut lowered = request.clone();
        lowered.provider_params = Some(ProviderTag::OpenAi(OpenAiProviderTag {
            reasoning_effort,
            structured_output: tag.structured_output.clone(),
            supports_reasoning_override: reasoning_effort.map(|_| true),
            ..Default::default()
        }));
        Ok(lowered)
    }
}

#[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
#[async_trait]
impl LlmClient for GeminiCopilotChatClient {
    fn counts_model_requests(&self, request: &meerkat_llm_core::PreparedLlmRequest) -> bool {
        self.inner.counts_model_requests(request)
    }

    fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
        self.inner.on_reasoning_effort_unavailable()
    }

    async fn refresh_reasoning_effort_source(&self) {
        self.inner.refresh_reasoning_effort_source().await;
    }

    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        self.inner.prepare_controller_credential().await
    }

    /// This client answers for its route itself, for a projection as for
    /// [`Self::reasoning_route`]: its route does not change between two
    /// requests, and the Chat Completions client it wraps does not know it.
    fn reasoning_route_of(
        &self,
        _projection: &meerkat_llm_core::LlmReplayProjection,
    ) -> Option<meerkat_core::ReasoningRouteObservation> {
        self.reasoning_route()
    }

    /// Chat Completions on the Copilot backend of the Gemini family. This
    /// client answers for itself: the Chat Completions client it wraps is
    /// built for another family and does not know this route. The GitHub
    /// Copilot routed client adds the account's statement.
    fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
        Some(meerkat_core::ReasoningRouteObservation {
            backend: meerkat_core::ReasoningBackend::Google(GoogleBackendKind::Copilot),
            api: meerkat_core::ModelApi::ChatCompletions,
            account: meerkat_core::AccountLevelStatement::NotApplicable,
            operator_levels: None,
        })
    }

    fn stream_prepared<'a>(
        &'a self,
        request: &'a meerkat_llm_core::PreparedLlmRequest,
    ) -> meerkat_llm_core::LlmStream<'a> {
        Box::pin(async_stream::try_stream! {
            let lowered = request.with_lowered_request(self.lower_request(request.request())?);
            let mut stream = self.inner.stream_prepared(&lowered);
            while let Some(event) = futures::StreamExt::next(&mut stream).await {
                yield event?;
            }
        })
    }

    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_llm_core::LlmError> {
        self.inner.project_replay_messages(messages)
    }

    fn request_pressure(
        &self,
        request: &meerkat_llm_core::LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, meerkat_llm_core::LlmError> {
        self.inner.request_pressure(&self.lower_request(request)?)
    }

    fn authored_cache_breakpoints(
        &self,
        request: &meerkat_llm_core::LlmRequest,
        canonical_messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, meerkat_llm_core::LlmError> {
        self.inner
            .authored_cache_breakpoints(&self.lower_request(request)?, canonical_messages)
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_llm_core::LlmRequest,
    ) -> meerkat_llm_core::LlmStream<'a> {
        Box::pin(async_stream::try_stream! {
            let lowered = self.lower_request(request)?;
            let mut stream = self.inner.stream(&lowered);
            while let Some(event) = futures::StreamExt::next(&mut stream).await {
                yield event?;
            }
        })
    }

    fn provider(&self) -> Provider {
        Provider::Gemini
    }

    async fn health_check(&self) -> Result<(), meerkat_llm_core::LlmError> {
        self.inner.health_check().await
    }

    fn compile_schema(
        &self,
        output_schema: &meerkat_core::OutputSchema,
    ) -> Result<meerkat_core::CompiledSchema, meerkat_core::SchemaError> {
        self.inner.compile_schema(output_schema)
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeAssistTier {
    id: Option<String>,
    is_default: Option<bool>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoadCodeAssistResponse {
    current_tier: Option<CodeAssistTier>,
    allowed_tiers: Option<Vec<CodeAssistTier>>,
    ineligible_tiers: Option<Vec<serde_json::Value>>,
    cloudaicompanion_project: Option<String>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeAssistProjectRef {
    id: Option<String>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeAssistOnboardResponse {
    cloudaicompanion_project: Option<CodeAssistProjectRef>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeAssistOperationResponse {
    name: Option<String>,
    done: Option<bool>,
    response: Option<CodeAssistOnboardResponse>,
}

fn code_assist_project_id_from_metadata(metadata: &AuthMetadata) -> Option<String> {
    match &metadata.provider_metadata {
        Some(meerkat_core::ProviderAuthMetadata::Google(google)) => google.project_id.clone(),
        _ => None,
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
fn code_assist_method_url(base_url: &str, method: &str) -> String {
    let base_url = base_url.trim_end_matches('/');
    if base_url.ends_with("/v1internal") {
        format!("{base_url}:{method}")
    } else {
        format!("{base_url}/v1internal:{method}")
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
fn code_assist_operation_url(base_url: &str, name: &str) -> String {
    let base_url = base_url.trim_end_matches('/');
    if base_url.ends_with("/v1internal") {
        format!("{base_url}/{name}")
    } else {
        format!("{base_url}/v1internal/{name}")
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
fn code_assist_metadata(project_id: Option<&str>) -> serde_json::Value {
    let mut metadata = serde_json::Map::new();
    metadata.insert(
        "ideType".to_string(),
        serde_json::Value::String("IDE_UNSPECIFIED".into()),
    );
    metadata.insert(
        "platform".to_string(),
        serde_json::Value::String("PLATFORM_UNSPECIFIED".into()),
    );
    metadata.insert(
        "pluginType".to_string(),
        serde_json::Value::String("GEMINI".into()),
    );
    if let Some(project_id) = project_id {
        metadata.insert(
            "duetProject".to_string(),
            serde_json::Value::String(project_id.to_string()),
        );
    }
    serde_json::Value::Object(metadata)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
async fn post_code_assist_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    access_token: &str,
    url: String,
    body: serde_json::Value,
) -> Result<T, ProviderAuthError> {
    let response = http
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {access_token}"))
        .json(&body)
        .send()
        .await
        .map_err(|err| ProviderAuthError::SourceResolutionFailed(err.to_string()))?;
    let status = response.status();
    if status.is_redirection() {
        return Err(ProviderAuthError::SourceResolutionFailed(format!(
            "Google Code Assist setup request answered with a redirect (status {}); redirects are refused",
            status.as_u16(),
        )));
    }
    let mut text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        // The endpoint, or a gateway in front of it, can repeat the
        // request's bearer in its refusal.
        meerkat_core::redact::redact_credentials(&mut text, |visit| visit(access_token));
        return Err(ProviderAuthError::SourceResolutionFailed(format!(
            "Google Code Assist setup request failed: status={} body={}",
            status.as_u16(),
            text,
        )));
    }
    serde_json::from_str(&text).map_err(|err| {
        ProviderAuthError::SourceResolutionFailed(format!(
            "Google Code Assist setup response was not valid JSON: {err}"
        ))
    })
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
async fn get_code_assist_json<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    access_token: &str,
    url: String,
) -> Result<T, ProviderAuthError> {
    let response = http
        .get(&url)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {access_token}"))
        .send()
        .await
        .map_err(|err| ProviderAuthError::SourceResolutionFailed(err.to_string()))?;
    let status = response.status();
    if status.is_redirection() {
        return Err(ProviderAuthError::SourceResolutionFailed(format!(
            "Google Code Assist operation request answered with a redirect (status {}); redirects are refused",
            status.as_u16(),
        )));
    }
    let mut text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        // The endpoint, or a gateway in front of it, can repeat the
        // request's bearer in its refusal.
        meerkat_core::redact::redact_credentials(&mut text, |visit| visit(access_token));
        return Err(ProviderAuthError::SourceResolutionFailed(format!(
            "Google Code Assist operation request failed: status={} body={}",
            status.as_u16(),
            text,
        )));
    }
    serde_json::from_str(&text).map_err(|err| {
        ProviderAuthError::SourceResolutionFailed(format!(
            "Google Code Assist operation response was not valid JSON: {err}"
        ))
    })
}

/// Typed result of resolving the Google Code Assist managed project and tier.
///
/// This is the single typed owner of the loadCodeAssist/onboardUser policy
/// decision: the runtime materializes both the resolved `project_id` and the
/// `tier` it actually onboarded into [`meerkat_core::GoogleAuthMetadata`] from
/// this one owner. The tier is no longer selected-then-discarded and re-derived
/// from a separate stringly binding option. `tier` is `None` when the project
/// came from an explicit hint and onboarding never ran (no tier was selected).
#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
struct CodeAssistProjectResolution {
    project_id: String,
    tier: Option<String>,
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
async fn resolve_code_assist_user_project(
    access_token: &str,
    binding: &ValidatedBinding,
    env: &ResolverEnvironment,
    base_url: &str,
) -> Result<CodeAssistProjectResolution, ProviderAuthError> {
    let project_hint = backend_option_string(binding, "project_id")
        .or_else(|| (env.env_lookup)("GOOGLE_CLOUD_PROJECT"))
        .or_else(|| (env.env_lookup)("GCLOUD_PROJECT"))
        .or_else(|| (env.env_lookup)("CLOUDSDK_CORE_PROJECT"));
    if let Some(project_id) = project_hint.clone() {
        // Explicit project hint: no onboarding runs, so no tier is selected.
        return Ok(CodeAssistProjectResolution {
            project_id,
            tier: None,
        });
    }
    // Bearer-carrying setup requests follow no redirects, and a client
    // build failure is kept rather than replaced by a default client.
    let http = meerkat_auth_core::auth_oauth::credential_http_client()
        .map_err(|error| ProviderAuthError::SourceResolutionFailed(error.to_string()))?;
    let mut load_body = serde_json::Map::new();
    if let Some(project_id) = project_hint.as_deref() {
        load_body.insert(
            "cloudaicompanionProject".to_string(),
            serde_json::Value::String(project_id.to_string()),
        );
    }
    load_body.insert(
        "metadata".to_string(),
        code_assist_metadata(project_hint.as_deref()),
    );
    let load: LoadCodeAssistResponse = post_code_assist_json(
        &http,
        access_token,
        code_assist_method_url(base_url, "loadCodeAssist"),
        serde_json::Value::Object(load_body),
    )
    .await?;
    if let Some(project_id) = load
        .cloudaicompanion_project
        .clone()
        .or(project_hint.clone())
    {
        // loadCodeAssist returned a managed project: it also reports the
        // account's current tier; surface it as the resolved tier of record.
        let tier = load.current_tier.as_ref().and_then(|t| t.id.clone());
        return Ok(CodeAssistProjectResolution { project_id, tier });
    }
    if load.current_tier.is_some() {
        return Err(ProviderAuthError::SourceResolutionFailed(
            "Google Code Assist did not return a managed project; set backend option project_id or GOOGLE_CLOUD_PROJECT".into(),
        ));
    }
    let tier = load
        .allowed_tiers
        .as_deref()
        .and_then(|tiers| {
            tiers
                .iter()
                .find(|tier| tier.is_default.unwrap_or(false))
                .or_else(|| tiers.first())
        })
        .ok_or_else(|| {
            ProviderAuthError::SourceResolutionFailed(format!(
                "Google Code Assist account is not eligible for onboarding: {:?}",
                load.ineligible_tiers
            ))
        })?;
    let tier_id = tier.id.as_deref().unwrap_or("standard-tier");
    let mut onboard_body = serde_json::Map::new();
    onboard_body.insert(
        "tierId".to_string(),
        serde_json::Value::String(tier_id.to_string()),
    );
    if tier_id != "free-tier"
        && let Some(project_id) = project_hint.as_deref()
    {
        onboard_body.insert(
            "cloudaicompanionProject".to_string(),
            serde_json::Value::String(project_id.to_string()),
        );
    }
    onboard_body.insert(
        "metadata".to_string(),
        code_assist_metadata(if tier_id == "free-tier" {
            None
        } else {
            project_hint.as_deref()
        }),
    );
    let mut operation: CodeAssistOperationResponse = post_code_assist_json(
        &http,
        access_token,
        code_assist_method_url(base_url, "onboardUser"),
        serde_json::Value::Object(onboard_body),
    )
    .await?;
    for _ in 0..12 {
        if operation.done.unwrap_or(false) {
            break;
        }
        let Some(name) = operation.name.clone() else {
            break;
        };
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        operation = get_code_assist_json(
            &http,
            access_token,
            code_assist_operation_url(base_url, &name),
        )
        .await?;
    }
    let project_id = operation
        .response
        .and_then(|response| response.cloudaicompanion_project)
        .and_then(|project| project.id)
        .or(project_hint)
        .ok_or_else(|| {
            ProviderAuthError::SourceResolutionFailed(
                "Google Code Assist onboarding did not return a managed project".into(),
            )
        })?;
    // The tier we just onboarded is the resolved tier of record — return it
    // alongside the project rather than discarding it.
    Ok(CodeAssistProjectResolution {
        project_id,
        tier: Some(tier_id.to_string()),
    })
}

#[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
fn google_code_assist_oauth_refresh_error(
    error: oauth::GoogleCodeAssistOAuthError,
    authmachine_failure: String,
) -> ProviderAuthError {
    if matches!(
        &error,
        oauth::GoogleCodeAssistOAuthError::Refresh(
            meerkat_auth_core::RefreshError::StalePreparation
        )
    ) {
        return ProviderAuthError::Auth(AuthError::StaleCredential);
    }
    // A refused credential access is not a refresh failure.
    if let oauth::GoogleCodeAssistOAuthError::Refresh(refresh) = &error
        && let Some(access) = refresh.credential_access_error()
    {
        return ProviderAuthError::Auth(access);
    }
    let detail = if authmachine_failure.is_empty() {
        error.to_string()
    } else {
        format!("{error}{authmachine_failure}")
    };
    // AuthMachine's verdict on a refresh failure, when it issued one: a
    // failure that clears on its own is a credential source that cannot
    // answer now, one that needs a new sign-in a reauthorization. The
    // verdict is read, never derived from the provider's answer here.
    if let oauth::GoogleCodeAssistOAuthError::Refresh(refresh) = &error
        && let Some(verdict) = refresh.refresh_failure_disposition()
    {
        return ProviderAuthError::Auth(match verdict {
            meerkat_core::auth::RefreshFailureDisposition::Transient => {
                AuthError::SourceUnavailable { reason: detail }
            }
            meerkat_core::auth::RefreshFailureDisposition::ReauthRequired => {
                AuthError::UserReauthRequired
            }
        });
    }
    if authmachine_failure.is_empty() {
        match error {
            oauth::GoogleCodeAssistOAuthError::InteractiveLoginRequired
            | oauth::GoogleCodeAssistOAuthError::MissingRefreshToken => {
                return ProviderAuthError::Auth(AuthError::UserReauthRequired);
            }
            _ => {}
        }
    }
    ProviderAuthError::Auth(AuthError::RefreshFailed(detail))
}

#[derive(Default)]
pub struct GoogleProviderRuntime {
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    copilot: Option<Arc<meerkat_copilot::CopilotRuntime>>,
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    copilot_chat_completions: Option<Arc<dyn meerkat_copilot::CopilotChatCompletionsClientFactory>>,
}

#[allow(non_upper_case_globals)]
pub const GoogleProviderRuntime: GoogleProviderRuntime = GoogleProviderRuntime {
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    copilot: None,
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    copilot_chat_completions: None,
};

impl GoogleProviderRuntime {
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    pub fn with_copilot(
        copilot: Arc<meerkat_copilot::CopilotRuntime>,
        chat_completions: Arc<dyn meerkat_copilot::CopilotChatCompletionsClientFactory>,
    ) -> Self {
        Self {
            copilot: Some(copilot),
            copilot_chat_completions: Some(chat_completions),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ProviderRuntime for GoogleProviderRuntime {
    fn provider_id(&self) -> Provider {
        Provider::Gemini
    }

    /// The operator GitHub token of a Copilot route is observed read-only
    /// through the source table [`resolve_simple_secret`] resolves, without a
    /// network request. Every other method is resolved at open.
    async fn observe_credential_readiness(
        &self,
        binding: &ValidatedBinding,
        env: &ResolverEnvironment,
    ) -> Result<CredentialReadiness, ProviderAuthError> {
        match binding.auth() {
            NormalizedAuthMethod::Google(GoogleAuthMethod::GitHubCopilotToken) => Ok(
                observe_simple_secret_readiness(&binding.auth_profile().source, env, binding).await,
            ),
            NormalizedAuthMethod::Google(_) => Ok(CredentialReadiness::MaterializedAtOpen),
            _ => Err(ProviderAuthError::Binding(
                ProviderBindingError::ProviderMismatch,
            )),
        }
    }

    /// A GitHub Copilot route's account states the models it serves: the
    /// account's model list answers for a model the model registry does not
    /// define. No other backend states an account model list.
    fn account_model(&self, connection: &ResolvedConnection, model: &str) -> AccountModelLookup {
        #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
        if matches!(
            connection.backend,
            NormalizedBackendKind::Google(GoogleBackendKind::Copilot)
        ) && let Some(copilot) = self.copilot.as_ref()
        {
            return copilot.account_model(connection, model);
        }
        #[cfg(not(all(feature = "copilot", not(target_arch = "wasm32"))))]
        let _ = (connection, model);
        AccountModelLookup::NotReported
    }

    async fn resolve_binding(
        &self,
        binding: &ValidatedBinding,
        env: &ResolverEnvironment,
    ) -> Result<ResolvedConnection, ProviderAuthError> {
        if binding.provider() != Provider::Gemini {
            return Err(ProviderAuthError::Binding(
                ProviderBindingError::ProviderMismatch,
            ));
        }
        let auth_method = match binding.auth() {
            NormalizedAuthMethod::Google(m) => m,
            _ => {
                return Err(ProviderAuthError::Binding(
                    ProviderBindingError::ProviderMismatch,
                ));
            }
        };
        let backend_kind = match binding.backend() {
            NormalizedBackendKind::Google(k) => k,
            _ => {
                return Err(ProviderAuthError::Binding(
                    ProviderBindingError::ProviderMismatch,
                ));
            }
        };

        let source_label = format!("google:{}", binding.auth_profile().id);
        let lease: Arc<dyn AuthLease> = match auth_method {
            GoogleAuthMethod::ApiKey
            | GoogleAuthMethod::BearerApiKey
            | GoogleAuthMethod::ApiKeyExpress => {
                let secret =
                    resolve_simple_secret(&binding.auth_profile().source, env, binding).await?;
                let metadata = finalize_auth_metadata(binding, AuthMetadata::default())?;
                Arc::new(StaticLease::inline_secret(
                    secret,
                    metadata,
                    None,
                    source_label.clone(),
                ))
            }
            GoogleAuthMethod::ExternalAuthorizer => {
                resolve_external_authorizer(&binding.auth_profile().source, env, binding).await?
            }
            // Both Copilot methods resolve through the shared Copilot runtime,
            // which owns the device sign-in and the operator-token modes.
            GoogleAuthMethod::GitHubCopilotOauth | GoogleAuthMethod::GitHubCopilotToken => {
                #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
                {
                    let runtime = self.copilot.as_ref().ok_or_else(|| {
                        ProviderAuthError::SourceResolutionFailed(
                            "Gemini Copilot backend is not composed with CopilotRuntime"
                                .to_string(),
                        )
                    })?;
                    let resolved = runtime.resolve(binding, env).await?;
                    Arc::new(DynamicLease::from_authorizer(
                        resolved.authorizer(),
                        resolved.metadata().clone(),
                        meerkat_copilot::GITHUB_COPILOT_AUTHORIZER_LABEL,
                    ))
                }
                #[cfg(not(all(feature = "copilot", not(target_arch = "wasm32"))))]
                {
                    return Err(ProviderAuthError::SourceResolutionFailed(
                        "Gemini Copilot backend is not compiled".to_string(),
                    ));
                }
            }
            GoogleAuthMethod::Adc => {
                #[cfg(all(not(target_arch = "wasm32"), feature = "adc"))]
                {
                    let mut authorizer =
                        meerkat_auth_core::authorizers::GoogleAuthAuthorizer::with_env_lookup(
                            meerkat_auth_core::authorizers::GoogleAuthChain::Default,
                            env.env_lookup.clone(),
                        );
                    if let Some(handle) = env.auth_lease_handle.clone() {
                        authorizer = authorizer.with_auth_lease_observer(
                            handle,
                            meerkat_core::handles::LeaseKey::from_auth_binding(
                                binding.auth_binding_ref(),
                            ),
                        );
                    }
                    let authorizer: Arc<dyn HttpAuthorizer> = Arc::new(authorizer);
                    let metadata = finalize_auth_metadata(
                        binding,
                        AuthMetadata {
                            provider_metadata: Some(meerkat_core::ProviderAuthMetadata::Google(
                                meerkat_core::GoogleAuthMetadata {
                                    project_id: backend_option_string(binding, "project_id"),
                                    region: backend_option_string(binding, "region"),
                                    ..Default::default()
                                },
                            )),
                            ..Default::default()
                        },
                    )?;
                    Arc::new(DynamicLease::from_authorizer(
                        authorizer,
                        metadata,
                        source_label.clone(),
                    ))
                }
                #[cfg(any(target_arch = "wasm32", not(feature = "adc")))]
                {
                    return Err(ProviderAuthError::SourceResolutionFailed(
                        "adc requires the gemini `adc` feature on non-wasm32".into(),
                    ));
                }
            }
            GoogleAuthMethod::ComputeAdc => {
                #[cfg(all(not(target_arch = "wasm32"), feature = "adc"))]
                {
                    let mut authorizer =
                        meerkat_auth_core::authorizers::GoogleAuthAuthorizer::with_env_lookup(
                            meerkat_auth_core::authorizers::GoogleAuthChain::ComputeOnly,
                            env.env_lookup.clone(),
                        );
                    if let Some(handle) = env.auth_lease_handle.clone() {
                        authorizer = authorizer.with_auth_lease_observer(
                            handle,
                            meerkat_core::handles::LeaseKey::from_auth_binding(
                                binding.auth_binding_ref(),
                            ),
                        );
                    }
                    let authorizer: Arc<dyn HttpAuthorizer> = Arc::new(authorizer);
                    let metadata = finalize_auth_metadata(
                        binding,
                        AuthMetadata {
                            provider_metadata: Some(meerkat_core::ProviderAuthMetadata::Google(
                                meerkat_core::GoogleAuthMetadata {
                                    project_id: backend_option_string(binding, "project_id"),
                                    region: backend_option_string(binding, "region"),
                                    ..Default::default()
                                },
                            )),
                            ..Default::default()
                        },
                    )?;
                    Arc::new(DynamicLease::from_authorizer(
                        authorizer,
                        metadata,
                        source_label.clone(),
                    ))
                }
                #[cfg(any(target_arch = "wasm32", not(feature = "adc")))]
                {
                    return Err(ProviderAuthError::SourceResolutionFailed(
                        "compute_adc requires the gemini `adc` feature on non-wasm32".into(),
                    ));
                }
            }
            GoogleAuthMethod::GoogleOauth => {
                #[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
                {
                    validate_oauth_target_for_auth_mode(
                        binding.auth_profile(),
                        Provider::Gemini,
                        PersistedAuthMode::GoogleOauth,
                    )
                    .map_err(|e| ProviderAuthError::SourceResolutionFailed(e.to_string()))?;
                    let mut managed =
                        load_managed_store_tokens_with_lifecycle(env, binding).await?;
                    let persisted = managed.tokens.clone();
                    // Cached-vs-refresh disposition owned by the per-binding
                    // AuthMachine: feed the pure observations and mirror the
                    // verdict (see anthropic runtime for the full contract).
                    let effective_tokens = match resolve_oauth_login_credential_disposition(
                        env,
                        binding,
                        persisted.primary_secret.is_some(),
                    )? {
                        OAuthLoginCredentialAdmission::UseCached => {
                            managed.release_prelock_lifecycle_guard();
                            persisted
                        }
                        OAuthLoginCredentialAdmission::BeginRefresh => {
                            managed.release_prelock_lifecycle_guard();
                            let persistence = env
                                .provider_auth_persistence()
                                .cloned()
                                .ok_or_else(|| {
                                ProviderAuthError::SourceResolutionFailed(
                                    "managed_store OAuth requires provider-auth persistence authority"
                                        .into(),
                                )
                            })?;
                            let endpoints =
                                oauth::code_assist_endpoints("http://127.0.0.1:0/callback");
                            let runtime = oauth::GoogleCodeAssistOAuthRuntime::new(
                                persistence,
                                endpoints,
                                managed.key.clone(),
                            );
                            let prepare_env = env.clone();
                            let prepare_binding = binding.clone();
                            let prepare: oauth::TokenPrepareFn = Box::new(
                                move |fence, locked_baseline, mode| {
                                    Box::pin(async move {
                                        prepare_managed_store_oauth_refresh_under_lock(
                                            fence,
                                            &prepare_env,
                                            &prepare_binding,
                                            managed,
                                            locked_baseline,
                                            mode,
                                        )
                                        .await
                                        .map_err(meerkat_auth_core::resolver::refresh_error_from_provider)
                                    })
                                },
                            );
                            runtime
                                .refresh_tokens_with_locked_preparation(prepare, env.force_refresh)
                                .await
                                .map_err(|error| {
                                    google_code_assist_oauth_refresh_error(error, String::new())
                                })?
                        }
                    };
                    let access = effective_tokens
                        .primary_secret
                        .clone()
                        .ok_or(ProviderAuthError::Auth(AuthError::MissingSecret))?;
                    let code_assist_resolution =
                        if matches!(backend_kind, GoogleBackendKind::GoogleCodeAssist) {
                            let base_url = configured_or_default_base_url(
                                backend_kind,
                                binding.backend_profile(),
                            )
                            .ok_or_else(|| {
                                ProviderAuthError::SourceResolutionFailed(
                                    "google_code_assist backend requires BackendProfile.base_url"
                                        .to_string(),
                                )
                            })?;
                            Some(
                                resolve_code_assist_user_project(&access, binding, env, &base_url)
                                    .await?,
                            )
                        } else {
                            None
                        };
                    let code_assist_project_id = code_assist_resolution
                        .as_ref()
                        .map(|r| r.project_id.clone());
                    // The resolved tier of record comes from the single typed
                    // resolution owner (the onboarded/reported tier), falling
                    // back to the explicit binding option only when onboarding
                    // never ran and reported no tier.
                    let code_assist_tier = code_assist_resolution
                        .as_ref()
                        .and_then(|r| r.tier.clone())
                        .or_else(|| backend_option_string(binding, "tier"));
                    let mut google_email: Option<String> = None;
                    let mut google_user_id: Option<String> = None;
                    // Plan §4b.12: lift OIDC claims into AuthMetadata.
                    if let Some(id_token) = effective_tokens.id_token.as_deref()
                        && let Ok(claims) =
                            meerkat_auth_core::auth_oauth::jwt::decode_payload(id_token)
                    {
                        let lifted = oauth::GoogleIdClaims::lift_from_claims(&claims.raw);
                        google_email = lifted.email;
                        google_user_id = lifted.user_id;
                    }
                    let mut metadata = AuthMetadata::default();
                    if google_email.is_some()
                        || google_user_id.is_some()
                        || code_assist_project_id.is_some()
                    {
                        metadata.account_id = google_user_id.or_else(|| google_email.clone());
                        metadata.provider_metadata =
                            Some(meerkat_core::ProviderAuthMetadata::Google(
                                meerkat_core::GoogleAuthMetadata {
                                    account_email: google_email,
                                    project_id: code_assist_project_id
                                        .or_else(|| backend_option_string(binding, "project_id")),
                                    region: backend_option_string(binding, "region"),
                                    code_assist_tier,
                                },
                            ));
                    }
                    let metadata = finalize_auth_metadata(binding, metadata)?;
                    let authorizer = ManagedGoogleOauthAuthorizer::new(
                        env,
                        binding,
                        &metadata,
                        &effective_tokens,
                    )
                    .await?;
                    Arc::new(DynamicLease::from_authorizer(
                        Arc::new(authorizer),
                        metadata,
                        source_label.clone(),
                    ))
                }
                #[cfg(not(all(not(target_arch = "wasm32"), feature = "oauth")))]
                {
                    return Err(interactive_login_error(binding));
                }
            }
        };

        Ok(ResolvedConnection {
            provider: Provider::Gemini,
            backend: NormalizedBackendKind::Google(backend_kind),
            backend_profile: binding.backend_profile().clone(),
            credential_identity: binding.credential_identity().clone(),
            auth_lease: lease,
        })
    }

    fn build_client(
        &self,
        connection: ResolvedConnection,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        // ProviderRuntimeRegistry dispatches on Provider enum; non-Google
        // arms are unreachable at runtime.
        let backend_kind = match connection.backend {
            NormalizedBackendKind::Google(k) => k,
            other => unreachable!(
                "GoogleProviderRuntime received non-Google backend: {other:?} \
                 — registry dispatch invariant violated"
            ),
        };
        // Authorizer-backed path (Vertex ADC, Code Assist GoogleOauth/
        // ComputeAdc, ExternalAuthorizer-dynamic). Must run before the
        // simpler secret-extraction branch because the authorizer
        // needs backend-specific wiring (Vertex vs Code Assist base
        // URLs). Plan §6.11: read the authorizer from the auth lease
        // directly.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(authorizer) = connection.resolved_authorizer() {
            if matches!(backend_kind, GoogleBackendKind::Copilot) {
                return Err(ProviderClientError::MissingFeature("copilot-text-target"));
            }
            let base_url =
                configured_or_default_base_url(backend_kind, &connection.backend_profile)
                    .ok_or_else(|| {
                        ProviderClientError::InvalidBaseUrl(
                            "Google authorizer-backed backends require \
                             BackendProfile.base_url"
                                .to_string(),
                        )
                    })?;
            let mut client = crate::GeminiClient::new_with_base_url(String::new(), base_url)
                .with_authorizer(authorizer)
                .with_google_backend_kind(backend_kind);
            if matches!(backend_kind, GoogleBackendKind::GoogleCodeAssist) {
                client = client.with_code_assist_wire().with_code_assist_project_id(
                    code_assist_project_id_from_metadata(connection.auth_lease.metadata()),
                );
            }
            return Ok(Arc::new(client));
        }
        #[cfg(target_arch = "wasm32")]
        let secret = connection
            .resolved_secret()
            .ok_or(ProviderClientError::MissingFeature(
                "google-authorizer-backed auth not available on wasm32",
            ))?;
        #[cfg(not(target_arch = "wasm32"))]
        let secret = connection
            .resolved_secret()
            .ok_or(ProviderClientError::NoCredentialMaterial)?;
        match backend_kind {
            GoogleBackendKind::GoogleGenAi => {
                // S1-verified: GeminiClient::new returns Self (infallible).
                let client = match &connection.backend_profile.base_url {
                    Some(url) => crate::GeminiClient::new_with_base_url(secret, url.clone()),
                    None => crate::GeminiClient::new(secret),
                };
                Ok(Arc::new(client.with_google_backend_kind(backend_kind)))
            }
            GoogleBackendKind::VertexAi => {
                // VertexAi `api_key_express` + `bearer_api_key` use the
                // Vertex-region URL (per BackendProfile.base_url) with
                // the same generative-language wire as GoogleGenAi. ADC
                // + ExternalAuthorizer paths arrive via the Authorizer
                // (deleted shim path). For a raw secret, we
                // treat it as the api_key_express path.
                let base_url = connection
                    .backend_profile
                    .base_url
                    .clone()
                    .filter(|u| !u.is_empty())
                    .ok_or_else(|| {
                        ProviderClientError::InvalidBaseUrl(
                            "vertex_ai backend requires BackendProfile.base_url \
                             (e.g. https://<region>-aiplatform.googleapis.com)"
                                .to_string(),
                        )
                    })?;
                let client = crate::GeminiClient::new_with_base_url(secret, base_url)
                    .with_google_backend_kind(backend_kind);
                Ok(Arc::new(client))
            }
            GoogleBackendKind::GoogleCodeAssist => {
                // Code Assist with a pre-resolved bearer secret (e.g.
                // ExternalAuthorizer→Secret subpath, where the host
                // resolved an OAuth access token via its own flow).
                // Wire as GeminiClient with StaticBearerAuthorizer
                // pointed at the Code Assist base URL. Requires
                // BackendProfile.base_url (Code Assist endpoint varies
                // by tier — production is
                // https://cloudcode-pa.googleapis.com).
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let base_url =
                        configured_or_default_base_url(backend_kind, &connection.backend_profile)
                            .ok_or_else(|| {
                            ProviderClientError::InvalidBaseUrl(
                                "google_code_assist backend requires \
                                     BackendProfile.base_url (e.g. \
                                     https://cloudcode-pa.googleapis.com)"
                                    .to_string(),
                            )
                        })?;
                    let authorizer: std::sync::Arc<dyn meerkat_core::HttpAuthorizer> =
                        std::sync::Arc::new(
                            meerkat_auth_core::authorizers::StaticBearerAuthorizer::new(
                                secret,
                                "code-assist-bearer",
                            ),
                        );
                    let client = crate::GeminiClient::new_with_base_url(String::new(), base_url)
                        .with_authorizer(authorizer)
                        .with_google_backend_kind(backend_kind)
                        .with_code_assist_wire()
                        .with_code_assist_project_id(code_assist_project_id_from_metadata(
                            connection.auth_lease.metadata(),
                        ));
                    Ok(Arc::new(client))
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = secret;
                    Err(ProviderClientError::MissingFeature(
                        "google_code_assist backend not available on wasm32",
                    ))
                }
            }
            GoogleBackendKind::Copilot => {
                Err(ProviderClientError::MissingFeature("copilot-text-target"))
            }
        }
    }

    fn build_text_client(
        &self,
        target: ResolvedTextTarget,
    ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
        if !matches!(
            target.connection().backend,
            NormalizedBackendKind::Google(GoogleBackendKind::Copilot)
        ) {
            let (_, _, connection) = target.into_parts();
            return self.build_client(connection);
        }
        #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
        {
            let runtime = self.copilot.as_ref().ok_or_else(|| {
                ProviderClientError::ClientInit(
                    "Gemini Copilot backend is not composed with CopilotRuntime".to_string(),
                )
            })?;
            let (identity, profile, connection) = target.into_parts();
            let chat_factory = self
                .copilot_chat_completions
                .as_ref()
                .ok_or_else(|| {
                    ProviderClientError::ClientInit(
                        "Gemini Copilot backend is not composed with a Chat Completions client factory"
                            .to_string(),
                    )
                })?
                .clone();
            let model = identity.model.clone();
            let route_target = CopilotGeminiRouteTarget {
                supports_temperature: profile.profile().supports_temperature,
                supports_image_input: profile.profile().image_input,
                supports_image_tool_results: profile.profile().image_tool_results,
            };
            let factory: meerkat_copilot::CopilotRouteClientFactory =
                Arc::new(move |route, connection| {
                    let endpoint = match route.access {
                        meerkat_copilot::CopilotModelAccess::Available { endpoint } => endpoint,
                        meerkat_copilot::CopilotModelAccess::Unknown => {
                            optimistic_gemini_endpoint(&model)?
                        }
                        meerkat_copilot::CopilotModelAccess::Unavailable => {
                            return Err(ProviderClientError::ClientInit(
                                route.unavailable_message(
                                    Provider::Gemini,
                                    &model,
                                    meerkat_copilot::CopilotEndpoint::ChatCompletions,
                                ),
                            ));
                        }
                    };
                    if endpoint != meerkat_copilot::CopilotEndpoint::ChatCompletions {
                        return Err(ProviderClientError::ClientInit(route.unavailable_message(
                            Provider::Gemini,
                            &model,
                            meerkat_copilot::CopilotEndpoint::ChatCompletions,
                        )));
                    }
                    let authorizer = connection
                        .resolved_authorizer()
                        .ok_or(ProviderClientError::NoCredentialMaterial)?;
                    copilot_gemini_route_client(
                        chat_factory.as_ref(),
                        route.api_base.clone(),
                        route.bind_authorizer(authorizer),
                        &route_target,
                        route.wire_model(),
                    )
                });
            meerkat_copilot::routed_client(
                Arc::clone(runtime),
                connection,
                Provider::Gemini,
                identity.model,
                factory,
            )
        }
        #[cfg(not(all(feature = "copilot", not(target_arch = "wasm32"))))]
        {
            let _ = target;
            Err(ProviderClientError::MissingFeature("copilot"))
        }
    }

    fn build_image_generation_executor(
        &self,
        connection: ResolvedConnection,
    ) -> Result<Option<Arc<dyn ImageGenerationExecutor>>, ProviderClientError> {
        let backend_kind = match connection.backend {
            NormalizedBackendKind::Google(k) => k,
            other => unreachable!(
                "GoogleProviderRuntime received non-Google backend: {other:?} \
                 — registry dispatch invariant violated"
            ),
        };
        if matches!(backend_kind, GoogleBackendKind::Copilot) {
            return Ok(None);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(authorizer) = connection.resolved_authorizer() {
            let base_url =
                configured_or_default_base_url(backend_kind, &connection.backend_profile)
                    .ok_or_else(|| {
                        ProviderClientError::InvalidBaseUrl(
                            "Google authorizer-backed backends require BackendProfile.base_url"
                                .to_string(),
                        )
                    })?;
            let mut client = crate::GeminiClient::new_with_base_url(String::new(), base_url)
                .with_authorizer(authorizer)
                .with_google_backend_kind(backend_kind);
            if matches!(backend_kind, GoogleBackendKind::GoogleCodeAssist) {
                client = client.with_code_assist_wire().with_code_assist_project_id(
                    code_assist_project_id_from_metadata(connection.auth_lease.metadata()),
                );
            }
            return Ok(Some(Arc::new(client)));
        }
        #[cfg(target_arch = "wasm32")]
        let secret = connection
            .resolved_secret()
            .ok_or(ProviderClientError::MissingFeature(
                "google-authorizer-backed auth not available on wasm32",
            ))?;
        #[cfg(not(target_arch = "wasm32"))]
        let secret = connection
            .resolved_secret()
            .ok_or(ProviderClientError::NoCredentialMaterial)?;
        let client = match backend_kind {
            GoogleBackendKind::GoogleGenAi => match &connection.backend_profile.base_url {
                Some(url) => crate::GeminiClient::new_with_base_url(secret, url.clone()),
                None => crate::GeminiClient::new(secret),
            },
            GoogleBackendKind::VertexAi | GoogleBackendKind::GoogleCodeAssist => {
                let base_url =
                    configured_or_default_base_url(backend_kind, &connection.backend_profile)
                        .ok_or_else(|| {
                            ProviderClientError::InvalidBaseUrl(
                                "google image executor backend requires BackendProfile.base_url"
                                    .to_string(),
                            )
                        })?;
                let client = crate::GeminiClient::new_with_base_url(secret, base_url)
                    .with_google_backend_kind(backend_kind);
                if matches!(backend_kind, GoogleBackendKind::GoogleCodeAssist) {
                    client.with_code_assist_wire().with_code_assist_project_id(
                        code_assist_project_id_from_metadata(connection.auth_lease.metadata()),
                    )
                } else {
                    client
                }
            }
            GoogleBackendKind::Copilot => return Ok(None),
        };
        Ok(Some(Arc::new(
            client.with_google_backend_kind(backend_kind),
        )))
    }

    fn image_generation_profile(
        &self,
    ) -> Option<Arc<dyn meerkat_core::ImageGenerationProviderProfile>> {
        Some(Arc::new(crate::GeminiImageGenerationProfile))
    }
}

#[cfg(any(
    all(not(target_arch = "wasm32"), feature = "adc"),
    all(not(target_arch = "wasm32"), feature = "oauth")
))]
fn backend_option_string(binding: &ValidatedBinding, key: &str) -> Option<String> {
    binding
        .backend_profile()
        .options
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
}

#[cfg(all(test, feature = "copilot", not(target_arch = "wasm32")))]
mod copilot_structured_output_tests;

/// The Gemini GitHub Copilot route hands the account's id for its model to
/// the Chat Completions client, which names its spec's model on the wire
/// (pinned in `meerkat-openai`); the requests it passes on keep the
/// session's model.
#[cfg(all(test, feature = "copilot", not(target_arch = "wasm32")))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod copilot_wire_model_tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use meerkat_core::{Message, Provider, UserMessage};
    use meerkat_llm_core::provider_runtime::ProviderClientError;
    use meerkat_llm_core::{LlmClient, LlmError, LlmRequest, LlmStream};

    use super::{CopilotGeminiRouteTarget, copilot_gemini_route_client};

    #[test]
    fn an_unavailable_account_list_does_not_admit_helium() {
        assert!(matches!(
            super::optimistic_gemini_endpoint("gemini-helium"),
            Err(ProviderClientError::ClientInit(message)) if message.contains("gemini-helium")
        ));
        assert_eq!(
            super::optimistic_gemini_endpoint("gemini-4-hydrogen").expect("unchanged fallback"),
            meerkat_copilot::CopilotEndpoint::ChatCompletions
        );
    }

    /// Stands in for the shared Chat Completions client: records the model
    /// of every request it is asked to stream.
    struct RecordingChatClient {
        requested: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl LlmClient for RecordingChatClient {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            self.requested
                .lock()
                .expect("requested lock")
                .push(request.model.clone());
            Box::pin(futures::stream::empty())
        }

        fn provider(&self) -> Provider {
            Provider::Gemini
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// Records the model of every spec it is asked to build a client for.
    #[derive(Default)]
    struct RecordingFactory {
        spec_models: Mutex<Vec<String>>,
        requested: Arc<Mutex<Vec<String>>>,
    }

    impl meerkat_copilot::CopilotChatCompletionsClientFactory for RecordingFactory {
        fn build(
            &self,
            spec: meerkat_copilot::CopilotChatCompletionsClientSpec,
        ) -> Result<Arc<dyn LlmClient>, ProviderClientError> {
            let (provider, model, ..) = spec.into_parts();
            assert_eq!(provider, Provider::Gemini);
            self.spec_models.lock().expect("spec lock").push(model);
            Ok(Arc::new(RecordingChatClient {
                requested: Arc::clone(&self.requested),
            }))
        }
    }

    struct NoopAuthorizer;

    #[async_trait]
    impl meerkat_core::HttpAuthorizer for NoopAuthorizer {
        async fn authorize(
            &self,
            _request: &mut meerkat_core::HttpAuthorizationRequest<'_>,
        ) -> Result<(), meerkat_core::AuthError> {
            Ok(())
        }

        fn label(&self) -> &str {
            meerkat_copilot::GITHUB_COPILOT_AUTHORIZER_LABEL
        }
    }

    #[tokio::test]
    async fn the_gemini_copilot_route_hands_the_accounts_id_to_the_chat_client() {
        const MODEL: &str = "gemini-3.8-flash";
        for account_id in [MODEL, "gemini-3-8-flash"] {
            let factory = RecordingFactory::default();
            let client = copilot_gemini_route_client(
                &factory,
                "https://copilot.example.test".to_string(),
                Arc::new(NoopAuthorizer),
                &CopilotGeminiRouteTarget {
                    supports_temperature: true,
                    supports_image_input: true,
                    supports_image_tool_results: true,
                },
                account_id,
            )
            .expect("the Gemini Copilot route client builds");
            assert_eq!(
                *factory.spec_models.lock().expect("spec lock"),
                [account_id.to_string()],
                "the spec's model is the account's id"
            );

            let request = LlmRequest::new(MODEL, vec![Message::User(UserMessage::text("hello"))]);
            let mut stream = client.stream(&request);
            while let Some(event) = futures::StreamExt::next(&mut stream).await {
                event.expect("lowered stream");
            }
            assert_eq!(
                *factory.requested.lock().expect("requested lock"),
                [MODEL.to_string()],
                "the request keeps the session's model"
            );
        }
    }

    /// Signs nothing and names the persistence the runtime keys the account
    /// by.
    struct SeatedAuthorizer {
        persistence_id: meerkat_core::auth::ProviderAuthPersistenceId,
    }

    #[async_trait]
    impl meerkat_core::HttpAuthorizer for SeatedAuthorizer {
        async fn authorize(
            &self,
            _request: &mut meerkat_core::HttpAuthorizationRequest<'_>,
        ) -> Result<(), meerkat_core::AuthError> {
            Ok(())
        }

        fn label(&self) -> &str {
            meerkat_copilot::GITHUB_COPILOT_AUTHORIZER_LABEL
        }

        fn persistence_authority_id(
            &self,
        ) -> Option<meerkat_core::auth::ProviderAuthPersistenceId> {
            Some(self.persistence_id)
        }
    }

    /// The whole route, as an agent build composes it: the provider runtime
    /// builds the session's text client on a Copilot runtime whose account
    /// lists the model under another spelling, and the Chat Completions
    /// client the route asks its factory for is the one for the account's
    /// id (that client names its spec's model in the request body, pinned in
    /// `meerkat-openai`). Only the account's model list and the Chat
    /// Completions client are stand-ins; the route closure, the routed
    /// client and the Gemini adapter are the real ones.
    #[tokio::test]
    async fn a_session_on_the_gemini_copilot_route_asks_for_the_accounts_id() {
        use meerkat_core::{
            AuthBindingRef, AuthCredentialIdentity, AuthMetadata, BackendProfile, BindingId,
            BindingOrigin, Config, CredentialAccountId, CredentialAccountRef, ModelRegistry,
            RealmId, SessionLlmIdentity,
        };
        use meerkat_llm_core::PreparedLlmRequest;
        use meerkat_llm_core::provider_runtime::binding::{
            DynamicLease, NormalizedBackendKind, ResolvedConnection, ResolvedTextTarget,
        };
        use meerkat_llm_core::provider_runtime::runtime::ProviderRuntime;

        const MODEL: &str = "gemini-3.8-flash";
        const ACCOUNT_ID: &str = "gemini-3-8-flash";

        let persistence_id = meerkat_core::auth::ProviderAuthPersistence::new(
            Arc::new(meerkat_auth_core::auth_store::EphemeralTokenStore::new()),
            Arc::new(meerkat_auth_core::auth_store::InMemoryCoordinator::new()),
        )
        .authority_id();
        let account = AuthCredentialIdentity::Account(CredentialAccountRef {
            realm: RealmId::global(),
            account: CredentialAccountId::parse("github_copilot").expect("valid account"),
        });
        let copilot = Arc::new(meerkat_copilot::CopilotRuntime::new());
        let listed: meerkat_copilot::CopilotModelsEnvelope =
            serde_json::from_value(serde_json::json!({
                "data": [{
                    "id": ACCOUNT_ID,
                    "supported_endpoints": ["/chat/completions"],
                    "capabilities": {"supports": {"reasoning_effort": ["low", "medium", "high"]}}
                }]
            }))
            .expect("the account's list");
        let _seated = copilot
            .seat_account_for_tests(
                persistence_id,
                &account,
                "https://copilot.example.test",
                listed.data,
            )
            .expect("the account is seated");

        let identity = SessionLlmIdentity {
            model: MODEL.to_string(),
            provider: Provider::Gemini,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: Some(AuthBindingRef {
                realm: RealmId::global(),
                binding: BindingId::parse("copilot_gemini").expect("valid binding"),
                profile: None,
                origin: BindingOrigin::Configured,
            }),
        };
        let profile = ModelRegistry::from_config(&Config::default(), meerkat_models::canonical())
            .expect("registry")
            .profile_witness_for_provider(Provider::Gemini, MODEL)
            .expect("a catalog row");
        let connection = ResolvedConnection {
            provider: Provider::Gemini,
            backend: NormalizedBackendKind::Google(super::GoogleBackendKind::Copilot),
            backend_profile: Arc::new(BackendProfile {
                id: "copilot_gemini".to_string(),
                provider: Provider::Gemini,
                backend_kind: "copilot".to_string(),
                base_url: None,
                options: serde_json::Value::Null,
                server: None,
            }),
            credential_identity: account,
            auth_lease: Arc::new(DynamicLease::from_authorizer(
                Arc::new(SeatedAuthorizer { persistence_id }),
                AuthMetadata::default(),
                meerkat_copilot::GITHUB_COPILOT_AUTHORIZER_LABEL,
            )),
        };
        let factory = Arc::new(RecordingFactory::default());
        let client = super::GoogleProviderRuntime::with_copilot(copilot, factory.clone())
            .build_text_client(
                ResolvedTextTarget::new(identity, profile, connection)
                    .expect("the target names one provider"),
            )
            .expect("the session's text client builds on the Copilot route");
        assert_eq!(
            *factory.spec_models.lock().expect("spec lock"),
            [ACCOUNT_ID.to_string()],
            "the route asks for the Chat Completions client of the account's id"
        );
        // The session's client reports the route the account's list gives
        // the model, with the levels the entry it resolved states.
        {
            use meerkat_core::model_profile::capabilities::EffortLevel;
            assert_eq!(
                client.reasoning_route(),
                Some(meerkat_core::ReasoningRouteObservation {
                    backend: meerkat_core::ReasoningBackend::Google(
                        super::GoogleBackendKind::Copilot
                    ),
                    api: meerkat_core::ModelApi::ChatCompletions,
                    account: meerkat_core::AccountLevelStatement::Stated(vec![
                        EffortLevel::Low,
                        EffortLevel::Medium,
                        EffortLevel::High,
                    ]),
                    operator_levels: None,
                })
            );
        }

        let messages = vec![Message::User(UserMessage::text("hello"))];
        let projection = client
            .project_replay_request(&messages)
            .expect("the route projects the request");
        let prepared =
            PreparedLlmRequest::from_projection(LlmRequest::new(MODEL, messages), projection);
        let mut stream = client.stream_prepared(&prepared);
        while let Some(event) = futures::StreamExt::next(&mut stream).await {
            event.expect("the turn streams");
        }
        drop(stream);
        assert_eq!(
            *factory.requested.lock().expect("requested lock"),
            [MODEL.to_string()],
            "the request keeps the session's model"
        );
        assert_eq!(
            factory.spec_models.lock().expect("spec lock").len(),
            1,
            "the route's client was not built again"
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
    mod redirect_fixture {
        #![allow(clippy::unwrap_used)]
        /// A credential endpoint that answers every request with a `302` to a
        /// second listener, which counts the requests that reach it. The
        /// `Location` and the body carry canaries that must never be rendered.
        pub(super) const LOCATION_CANARY: &str = "redirect-location-secret-canary";
        pub(super) const BODY_CANARY: &str = "redirect-body-secret-canary";

        pub(super) async fn spawn_redirecting_endpoint()
        -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
            use std::sync::Arc;
            use std::sync::atomic::{AtomicUsize, Ordering};
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio::net::TcpListener;

            async fn read_request(stream: &mut tokio::net::TcpStream) {
                let mut buffer = Vec::new();
                let mut chunk = [0_u8; 4096];
                loop {
                    let Ok(read) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    let text = String::from_utf8_lossy(&buffer);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text[..end]
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if buffer.len() >= end + 4 + length {
                            return;
                        }
                    }
                }
            }

            let hits = Arc::new(AtomicUsize::new(0));
            let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let target_addr = target.local_addr().unwrap();
            let counted = Arc::clone(&hits);
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = target.accept().await {
                    counted.fetch_add(1, Ordering::SeqCst);
                    read_request(&mut stream).await;
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
                        )
                        .await;
                }
            });
            let endpoint = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint_addr = endpoint.local_addr().unwrap();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = endpoint.accept().await {
                    read_request(&mut stream).await;
                    let response = format!(
                        "HTTP/1.1 302 Found\r\nlocation: http://{target_addr}/token?leak={LOCATION_CANARY}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{BODY_CANARY}",
                        BODY_CANARY.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                }
            });
            (format!("http://{endpoint_addr}/token"), hits)
        }
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
    #[tokio::test]
    #[allow(clippy::unwrap_used, clippy::panic)]
    async fn code_assist_setup_never_follows_a_redirect() {
        use redirect_fixture::{BODY_CANARY, LOCATION_CANARY, spawn_redirecting_endpoint};
        let (url, target_hits) = spawn_redirecting_endpoint().await;
        let http = meerkat_auth_core::auth_oauth::credential_http_client().unwrap();
        let error = match post_code_assist_json::<serde_json::Value>(
            &http,
            "bearer-secret",
            url,
            serde_json::json!({}),
        )
        .await
        {
            Err(error) => error,
            Ok(_) => panic!("a redirect was not refused"),
        };
        let rendered = format!("{error} {error:?}");
        assert!(rendered.contains("redirect"), "{rendered}");
        assert!(!rendered.contains(LOCATION_CANARY) && !rendered.contains(BODY_CANARY));
        assert!(!rendered.contains("bearer-secret"));
        assert_eq!(target_hits.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// A Code Assist setup endpoint, or a gateway in front of it, that
    /// refuses a request with a body repeating the request's access token
    /// (the bare value, the header as sent) is reported by status and body
    /// without the token, for the setup request and for the operation poll.
    #[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
    #[tokio::test]
    #[allow(clippy::unwrap_used, clippy::panic)]
    async fn code_assist_setup_refusal_carries_no_access_token() {
        let token = format!("codeassist-{}", "madeupaccesstoken".repeat(3));
        let app = axum::Router::new().fallback(|headers: axum::http::HeaderMap| async move {
            let authorization = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            let bare = authorization
                .strip_prefix("Bearer ")
                .unwrap_or(authorization);
            (
                axum::http::StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({
                    "error": {
                        "code": 400,
                        "message": format!(
                            "upstream echo: credential {bare} was refused; header \
                             authorization: {authorization}"
                        ),
                        "status": "INVALID_ARGUMENT",
                    },
                })),
            )
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let http = meerkat_auth_core::auth_oauth::credential_http_client().unwrap();
        let url = format!("http://{addr}/v1internal:loadCodeAssist");
        let posted = post_code_assist_json::<serde_json::Value>(
            &http,
            &token,
            url.clone(),
            serde_json::json!({}),
        )
        .await;
        let polled = get_code_assist_json::<serde_json::Value>(&http, &token, url).await;
        server.abort();
        for (request, result) in [("setup request", posted), ("operation poll", polled)] {
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("{request}: a refusal is an error"),
            };
            let rendered = format!("{error} {error:?}");
            assert!(
                !rendered.contains(&token),
                "{request}: the error leaked the access token: {rendered}"
            );
            assert!(
                rendered.contains("status=400") && rendered.contains("upstream echo"),
                "{request}: the refusal is reported by status and body: {rendered}"
            );
        }
    }
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    use std::sync::Mutex;

    /// T16: the operator GitHub token of a Copilot route reports readiness
    /// from its source, with no network request: missing without any of its
    /// variables, ready with one.
    #[tokio::test]
    async fn github_copilot_token_readiness_reads_its_source() {
        let auth_binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::global(),
            binding: meerkat_core::BindingId::parse("copilot_gemini").expect("valid binding"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let binding = ProviderRuntimeCatalog::validate_binding(
            &auth_binding,
            &BackendProfile {
                id: "copilot_gemini".into(),
                provider: Provider::Gemini,
                backend_kind: "copilot".into(),
                base_url: None,
                options: serde_json::Value::Null,
                server: None,
            },
            &meerkat_core::AuthProfile {
                id: "copilot_gemini".into(),
                provider: Provider::Gemini,
                auth_method: "github_copilot_token".into(),
                source: meerkat_core::CredentialSourceSpec::Env {
                    env: "COPILOT_GITHUB_TOKEN".into(),
                    fallback: vec!["GH_TOKEN".into(), "GITHUB_TOKEN".into()],
                },
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
            &meerkat_core::BindingPolicy::default(),
        )
        .expect("a valid Copilot token route");

        assert_eq!(
            GoogleProviderRuntime
                .observe_credential_readiness(&binding, &ResolverEnvironment::testing())
                .await
                .expect("readiness"),
            CredentialReadiness::Missing
        );
        let present = ResolverEnvironment::testing().with_env_lookup(|name| {
            (name == "RKAT_GITHUB_TOKEN").then(|| "github_pat_ready".to_string())
        });
        assert_eq!(
            GoogleProviderRuntime
                .observe_credential_readiness(&binding, &present)
                .await
                .expect("readiness"),
            CredentialReadiness::Ready
        );
    }

    use meerkat_core::{BackendProfile, HttpAuthorizationRequest, HttpAuthorizer};
    use meerkat_llm_core::provider_runtime::ProviderRuntimeCatalog;

    #[cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
    mod managed_authorizer_controls {
        use super::*;
        use meerkat_auth_core::{EphemeralTokenStore, InMemoryCoordinator};
        use meerkat_core::auth::{
            PersistedTokens, ProviderAuthPersistence, TokenKey, TokenStore, TokenStoreError,
        };
        use meerkat_core::handles::{GeneratedAuthLeaseHandle, LeaseKey};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingStore {
            inner: EphemeralTokenStore,
            calls: AtomicUsize,
        }

        #[async_trait::async_trait]
        impl TokenStore for CountingStore {
            async fn load(
                &self,
                key: &TokenKey,
            ) -> Result<Option<PersistedTokens>, TokenStoreError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.inner.load(key).await
            }
            async fn save(
                &self,
                fence: &meerkat_core::AdmissionGuard,
                key: &TokenKey,
                tokens: &PersistedTokens,
            ) -> Result<(), TokenStoreError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.inner.save(fence, key, tokens).await
            }
            async fn clear(
                &self,
                fence: &meerkat_core::AdmissionGuard,
                key: &TokenKey,
            ) -> Result<(), TokenStoreError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.inner.clear(fence, key).await
            }
            async fn list(&self) -> Result<Vec<TokenKey>, TokenStoreError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                self.inner.list().await
            }
            fn backend_name(&self) -> &'static str {
                self.inner.backend_name()
            }
        }

        pub(super) struct Fixture {
            pub(super) authorizer: ManagedGoogleOauthAuthorizer,
            persistence: ProviderAuthPersistence,
            owner: GeneratedAuthLeaseHandle,
            identity: meerkat_core::AuthCredentialIdentity,
            lease: LeaseKey,
            store: Arc<CountingStore>,
            tokens: PersistedTokens,
        }

        pub(super) async fn fixture(name: &str, account: Option<&str>) -> Fixture {
            let reference = meerkat_core::AuthBindingRef {
                realm: meerkat_core::RealmId::parse("gemini-authorizer-controls").unwrap(),
                binding: meerkat_core::BindingId::parse(name).unwrap(),
                profile: None,
                origin: meerkat_core::BindingOrigin::Configured,
            };
            let binding = ProviderRuntimeCatalog::validate_binding(
                &reference,
                &meerkat_core::BackendProfile {
                    id: "managed-control".into(),
                    provider: Provider::Gemini,
                    backend_kind: "google_code_assist".into(),
                    base_url: Some("http://127.0.0.1:9".into()),
                    options: serde_json::Value::Null,
                    server: None,
                },
                &meerkat_core::AuthProfile {
                    id: "managed-control".into(),
                    provider: Provider::Gemini,
                    auth_method: "google_oauth".into(),
                    source: meerkat_core::CredentialSourceSpec::ManagedStore,
                    constraints: Default::default(),
                    metadata_defaults: Default::default(),
                },
                &meerkat_core::BindingPolicy::default(),
            )
            .unwrap();
            let identity = binding.credential_identity().clone();
            let key = TokenKey::from_credential_identity(&identity);
            let lease = LeaseKey::from_credential_identity(&identity);
            let owner = meerkat_runtime::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
                Arc::new(meerkat_runtime::RuntimeAuthLeaseHandle::new()),
            ).unwrap();
            let store = Arc::new(CountingStore {
                inner: EphemeralTokenStore::new(),
                calls: AtomicUsize::new(0),
            });
            let token_store: Arc<dyn TokenStore> = store.clone();
            let persistence = ProviderAuthPersistence::new(
                token_store.clone(),
                Arc::new(InMemoryCoordinator::new()),
            );
            let now = chrono::Utc::now();
            let expiry = now + chrono::Duration::hours(1);
            let tokens = PersistedTokens {
                auth_mode: PersistedAuthMode::GoogleOauth,
                primary_secret: Some("tok-control".into()),
                refresh_token: Some("refresh-control".into()),
                id_token: account.map(|_| "header.eyJzdWIiOiJzYW1lLWFjY291bnQifQ.signature".into()),
                expires_at: Some(expiry),
                last_refresh: Some(now),
                scopes: Vec::new(),
                // These providers project account metadata from optional ID-token claims.
                account_id: Some("stored-account-is-not-the-selected-claim".into()),
                metadata: serde_json::Value::Null,
            };
            let guard = meerkat_core::acquire_auth_login_lifecycle_guard(&lease).await;
            let transition = owner
                .acquire_lease(&lease, expiry.timestamp() as u64)
                .unwrap();
            let tokens = meerkat_core::mark_tokens_lifecycle_published_for_transition(
                &key,
                &tokens,
                &transition,
            )
            .unwrap();
            token_store
                .save(&meerkat_core::AdmissionGuard::none(), &key, &tokens)
                .await
                .unwrap();
            drop(guard);
            let mut env = ResolverEnvironment::testing()
                .with_provider_auth_persistence(persistence.clone())
                .with_auth_lease_handle(owner.clone());
            env.now = Arc::new(move || now);
            env.force_refresh = true;
            let metadata = AuthMetadata {
                account_id: account.map(str::to_string),
                ..Default::default()
            };
            let mut authorizer =
                ManagedGoogleOauthAuthorizer::new(&env, &binding, &metadata, &tokens)
                    .await
                    .unwrap();
            // Bound even an erroneous refresh attempt to a local endpoint, without global env.
            let mut endpoints = oauth::code_assist_endpoints("http://127.0.0.1:0/callback");
            endpoints.token_url = "http://127.0.0.1:9/token".into();
            authorizer.runtime =
                oauth::GoogleCodeAssistOAuthRuntime::new(persistence.clone(), endpoints, key);
            Fixture {
                authorizer,
                persistence,
                owner,
                identity,
                lease,
                store,
                tokens,
            }
        }

        #[tokio::test]
        async fn prepare_uses_current_cache_and_refuses_released_owner_without_store_io() {
            let fixture = fixture("prepare", None).await;
            assert!(!fixture.authorizer.env.force_refresh);
            let before = fixture.owner.snapshot(&fixture.lease);
            let calls = fixture.store.calls.load(Ordering::SeqCst);
            assert!(
                calls > 0,
                "the counter observed the actual initial token save"
            );
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                fixture.authorizer.prepare_request(),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(fixture.store.calls.load(Ordering::SeqCst), calls);
            assert_eq!(fixture.owner.snapshot(&fixture.lease), before);
            meerkat_core::clear_tokens_and_publish_lifecycle_released_coordinated_for_identity(
                fixture.persistence.clone(),
                fixture.owner.clone(),
                fixture.identity.clone(),
            )
            .await
            .unwrap();
            let released = fixture.owner.snapshot(&fixture.lease);
            assert!(!released.credential_present);
            let calls = fixture.store.calls.load(Ordering::SeqCst);
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                fixture.authorizer.prepare_request(),
            )
            .await
            .unwrap();
            assert!(matches!(result, Err(AuthError::LeaseAbsent)));
            let mut headers = Vec::new();
            let mut request = meerkat_core::HttpAuthorizationRequest {
                method: "POST",
                url: "http://127.0.0.1:9/model",
                headers: &mut headers,
            };
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                fixture.authorizer.authorize(&mut request),
            )
            .await
            .unwrap();
            assert!(matches!(result, Err(AuthError::LeaseAbsent)));
            assert!(headers.is_empty());
            assert_eq!(fixture.store.calls.load(Ordering::SeqCst), calls);
            assert_eq!(fixture.owner.snapshot(&fixture.lease), released);
        }

        #[tokio::test]
        async fn redacts_the_access_token_it_signed_with() {
            use meerkat_core::HttpAuthorizer as _;
            let fixture = fixture("echo", None).await;
            let mut headers = Vec::new();
            let mut request = meerkat_core::HttpAuthorizationRequest {
                method: "POST",
                url: "http://127.0.0.1:9/model",
                headers: &mut headers,
            };
            fixture.authorizer.authorize(&mut request).await.unwrap();
            let bearer = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                .map(|(_, value)| value.clone())
                .unwrap();
            let token = bearer.strip_prefix("Bearer ").unwrap();
            assert!(!token.is_empty());
            // A response that repeats the access token (its header as sent,
            // the bare value, a URL carrying it) loses it in the
            // authorizer's redaction.
            for echo in [
                format!("upstream echo: rejected request with header authorization: {bearer}"),
                format!("upstream echo: value {bearer} was refused"),
                format!("upstream echo: credential {token} was refused"),
                format!(
                    "upstream echo: GET http://upstream.invalid/v1/models?session={token}&page=2"
                ),
            ] {
                let mut diagnostic = echo;
                fixture
                    .authorizer
                    .redact_response_diagnostic(&mut diagnostic);
                assert!(
                    !diagnostic.contains(token),
                    "a credential is left in: {diagnostic}"
                );
                assert!(
                    diagnostic.contains("upstream echo"),
                    "the text around the credential is kept: {diagnostic}"
                );
            }
        }

        #[tokio::test]
        async fn optional_account_claim_may_be_absent_but_cannot_repin_the_authorizer() {
            let fixture = fixture("claims", Some("same-account")).await;
            let snapshot = fixture.owner.snapshot(&fixture.lease);
            assert!(
                fixture
                    .authorizer
                    .credential_from_tokens(&fixture.tokens, &snapshot)
                    .is_ok()
            );
            let mut absent = fixture.tokens.clone();
            absent.id_token = None;
            assert!(
                fixture
                    .authorizer
                    .credential_from_tokens(&absent, &snapshot)
                    .is_ok()
            );
            let mut conflict = fixture.tokens.clone();
            conflict.id_token = Some("header.eyJzdWIiOiJvdGhlci1hY2NvdW50In0.signature".into());
            assert!(matches!(
                fixture
                    .authorizer
                    .credential_from_tokens(&conflict, &snapshot),
                Err(AuthError::ResolveRequired(_))
            ));
            assert_eq!(
                fixture.authorizer.metadata.account_id.as_deref(),
                Some("same-account")
            );
            assert_eq!(fixture.owner.snapshot(&fixture.lease), snapshot);
        }
    }

    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    struct CapturingCopilotChatClient {
        diagnostic_calls: Arc<std::sync::atomic::AtomicUsize>,
        source_refreshes: Arc<std::sync::atomic::AtomicUsize>,
        seen_provider_params:
            Arc<Mutex<Option<meerkat_core::lifecycle::run_primitive::ProviderTag>>>,
    }

    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    #[async_trait]
    impl LlmClient for CapturingCopilotChatClient {
        fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
            self.diagnostic_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut facts = meerkat_core::ReasoningEffortUnavailable::default();
            facts.cause = Some(meerkat_core::ReasoningEffortCause::from_name(
                "fixture_unavailable",
            ));
            facts.not_before = Some(
                "2020-01-02T03:04:05Z"
                    .parse()
                    .expect("absolute fixture time"),
            );
            facts
        }

        async fn refresh_reasoning_effort_source(&self) {
            self.source_refreshes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_llm_core::LlmError> {
            Ok(messages.to_vec())
        }

        fn request_pressure(
            &self,
            request: &meerkat_llm_core::LlmRequest,
        ) -> Result<Option<meerkat_core::ProviderRequestPressure>, meerkat_llm_core::LlmError>
        {
            *self.seen_provider_params.lock().expect("capture lock") =
                request.provider_params.clone();
            Ok(None)
        }

        fn stream<'a>(
            &'a self,
            _request: &'a meerkat_llm_core::LlmRequest,
        ) -> meerkat_llm_core::LlmStream<'a> {
            Box::pin(futures::stream::empty())
        }

        fn provider(&self) -> Provider {
            Provider::Gemini
        }

        async fn health_check(&self) -> Result<(), meerkat_llm_core::LlmError> {
            Ok(())
        }
    }

    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    #[test]
    fn copilot_chat_lowers_gemini_structured_output_for_response_format() {
        use meerkat_core::lifecycle::run_primitive::{
            GeminiProviderTag, GeminiThinkingLevel, ProviderTag, ReasoningEffort,
        };

        let seen = Arc::new(Mutex::new(None));
        let client = GeminiCopilotChatClient {
            inner: Arc::new(CapturingCopilotChatClient {
                diagnostic_calls: Arc::default(),
                source_refreshes: Arc::default(),
                seen_provider_params: Arc::clone(&seen),
            }),
        };
        let output_schema = meerkat_core::OutputSchema::new(serde_json::json!({
            "type": "object",
            "properties": {"answer": {"type": "string"}},
            "required": ["answer"]
        }))
        .expect("valid output schema");
        let mut request = meerkat_llm_core::LlmRequest::new("gemini-test", Vec::new());
        request.provider_params = Some(ProviderTag::Gemini(GeminiProviderTag {
            thinking_level: Some(GeminiThinkingLevel::High),
            structured_output: Some(output_schema),
            ..Default::default()
        }));

        client
            .request_pressure(&request)
            .expect("Gemini Copilot request lowers");

        let captured = seen.lock().expect("capture lock").clone();
        let Some(ProviderTag::OpenAi(tag)) = captured else {
            panic!("Gemini Copilot must lower into the Chat Completions wire tag");
        };
        assert!(tag.structured_output.is_some());
        assert_eq!(tag.reasoning_effort, Some(ReasoningEffort::High));
    }

    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    #[test]
    fn copilot_chat_rejects_unrepresentable_gemini_parameters() {
        use meerkat_core::lifecycle::run_primitive::{GeminiProviderTag, ProviderTag};

        let client = GeminiCopilotChatClient {
            inner: Arc::new(CapturingCopilotChatClient {
                diagnostic_calls: Arc::default(),
                source_refreshes: Arc::default(),
                seen_provider_params: Arc::new(Mutex::new(None)),
            }),
        };
        let mut request = meerkat_llm_core::LlmRequest::new("gemini-test", Vec::new());
        request.provider_params = Some(ProviderTag::Gemini(GeminiProviderTag {
            top_p: Some(0.5),
            ..Default::default()
        }));

        assert!(matches!(
            client.request_pressure(&request),
            Err(meerkat_llm_core::LlmError::InvalidRequest { message })
                if message.contains("top_p")
        ));
    }

    /// The Gemini family's Copilot client serves Chat Completions on
    /// the Copilot backend. It answers for itself: the Chat Completions
    /// client it wraps is another family's and reports no route here. The
    /// account's statement is the routed client's to add.
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    #[test]
    fn every_adapter_reports_its_route() {
        let inner = Arc::new(CapturingCopilotChatClient {
            diagnostic_calls: Arc::default(),
            source_refreshes: Arc::default(),
            seen_provider_params: Arc::new(Mutex::new(None)),
        });
        assert_eq!(inner.reasoning_route(), None);
        let calls = Arc::clone(&inner.diagnostic_calls);
        let refreshes = Arc::clone(&inner.source_refreshes);
        let client = GeminiCopilotChatClient { inner };
        assert_eq!(
            client.reasoning_route(),
            Some(meerkat_core::ReasoningRouteObservation {
                backend: meerkat_core::ReasoningBackend::Google(GoogleBackendKind::Copilot),
                api: meerkat_core::ModelApi::ChatCompletions,
                account: meerkat_core::AccountLevelStatement::NotApplicable,
                operator_levels: None,
            })
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        for expected in 1..=2 {
            let facts = client.on_reasoning_effort_unavailable();
            assert_eq!(
                facts
                    .cause
                    .as_ref()
                    .map(meerkat_core::ReasoningEffortCause::as_str),
                Some("fixture_unavailable")
            );
            assert_eq!(
                facts.not_before,
                Some(
                    "2020-01-02T03:04:05Z"
                        .parse::<chrono::DateTime<chrono::Utc>>()
                        .unwrap()
                )
            );
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), expected);
        }
        // Asked to bring the level source up to date, it asks the Chat
        // Completions client it wraps, once each time.
        for expected in 1..=2 {
            futures::executor::block_on(client.refresh_reasoning_effort_source());
            assert_eq!(
                refreshes.load(std::sync::atomic::Ordering::SeqCst),
                expected
            );
        }
    }

    /// The Gemini family's Copilot client serves one route and answers for
    /// it itself, for a projection as without one: the route of a
    /// projection is the route it reports.
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    #[test]
    fn the_route_of_a_projection_is_the_route_the_client_reports() {
        let client = GeminiCopilotChatClient {
            inner: Arc::new(CapturingCopilotChatClient {
                diagnostic_calls: Arc::default(),
                source_refreshes: Arc::default(),
                seen_provider_params: Arc::new(Mutex::new(None)),
            }),
        };
        let projection = meerkat_llm_core::LlmReplayProjection::new(Vec::new());
        assert!(client.reasoning_route().is_some());
        assert_eq!(
            client.reasoning_route_of(&projection),
            client.reasoning_route()
        );
    }

    /// Chat Completions for the Gemini family on Copilot: the level
    /// Core writes on the Gemini tag (`thinking_level`) is handed to the
    /// Chat Completions client as its typed effort, which that client writes
    /// as `reasoning_effort` and `reasoning.effort` (pinned in
    /// `meerkat-openai`).
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    #[test]
    fn translated_level_reaches_the_wire() {
        use meerkat_core::lifecycle::run_primitive::{
            GeminiProviderTag, GeminiThinkingLevel, ProviderTag, ReasoningEffort,
        };

        for (level, effort) in [
            (GeminiThinkingLevel::Low, ReasoningEffort::Low),
            (GeminiThinkingLevel::Medium, ReasoningEffort::Medium),
            (GeminiThinkingLevel::High, ReasoningEffort::High),
        ] {
            let seen = Arc::new(Mutex::new(None));
            let client = GeminiCopilotChatClient {
                inner: Arc::new(CapturingCopilotChatClient {
                    diagnostic_calls: Arc::default(),
                    source_refreshes: Arc::default(),
                    seen_provider_params: Arc::clone(&seen),
                }),
            };
            let mut request = meerkat_llm_core::LlmRequest::new("gemini-test", Vec::new());
            request.provider_params = Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking_level: Some(level),
                ..Default::default()
            }));
            client
                .request_pressure(&request)
                .expect("Gemini Copilot request lowers");
            let captured = seen.lock().expect("capture lock").clone();
            let Some(ProviderTag::OpenAi(tag)) = captured else {
                panic!("Gemini Copilot must lower into the Chat Completions wire tag");
            };
            assert_eq!(tag.reasoning_effort, Some(effort), "{level:?}");
            assert_eq!(tag.supports_reasoning_override, Some(true), "{level:?}");
        }
    }

    /// The Gemini tag's request-local level names a level the Chat
    /// Completions effort field of this route cannot carry. It is never
    /// resolved for the route, so a copy that carries it is refused typed,
    /// with or without a thinking level beside it, and nothing is handed to
    /// the Chat Completions client.
    #[cfg(all(feature = "copilot", not(target_arch = "wasm32")))]
    #[test]
    fn the_request_local_thinking_level_is_refused_on_copilot() {
        use meerkat_core::lifecycle::run_primitive::{
            GeminiProviderTag, GeminiResolvedThinkingLevel, GeminiThinkingLevel, ProviderTag,
        };

        for thinking_level in [None, Some(GeminiThinkingLevel::High)] {
            let seen = Arc::new(Mutex::new(None));
            let client = GeminiCopilotChatClient {
                inner: Arc::new(CapturingCopilotChatClient {
                    diagnostic_calls: Arc::default(),
                    source_refreshes: Arc::default(),
                    seen_provider_params: Arc::clone(&seen),
                }),
            };
            let mut request = meerkat_llm_core::LlmRequest::new("gemini-test", Vec::new());
            request.provider_params = Some(ProviderTag::Gemini(GeminiProviderTag {
                thinking_level,
                resolved_thinking_level: Some(GeminiResolvedThinkingLevel::Xhigh),
                ..Default::default()
            }));
            match client.request_pressure(&request) {
                Err(meerkat_llm_core::LlmError::InvalidRequest { message }) => assert!(
                    message.contains("resolved_thinking_level"),
                    "{thinking_level:?}: {message}"
                ),
                Err(other) => panic!("{thinking_level:?}: expected a typed refusal, got {other}"),
                Ok(_) => panic!("{thinking_level:?}: the request must be refused"),
            }
            assert!(
                seen.lock().expect("capture lock").is_none(),
                "{thinking_level:?}: nothing reaches the Chat Completions client"
            );
        }
    }

    #[test]
    fn typed_catalog_covers_three_backends() {
        assert!(ProviderRuntimeCatalog::supports(
            NormalizedBackendKind::Google(GoogleBackendKind::GoogleGenAi),
            NormalizedAuthMethod::Google(GoogleAuthMethod::ApiKey),
        ));
        assert!(ProviderRuntimeCatalog::supports(
            NormalizedBackendKind::Google(GoogleBackendKind::VertexAi),
            NormalizedAuthMethod::Google(GoogleAuthMethod::Adc),
        ));
        assert!(ProviderRuntimeCatalog::supports(
            NormalizedBackendKind::Google(GoogleBackendKind::GoogleCodeAssist),
            NormalizedAuthMethod::Google(GoogleAuthMethod::GoogleOauth),
        ));
    }

    #[test]
    fn provider_id_is_gemini() {
        assert_eq!(GoogleProviderRuntime.provider_id(), Provider::Gemini);
    }

    #[test]
    fn code_assist_missing_base_url_resolves_to_cloudcode_default() {
        let backend = BackendProfile {
            id: "google_code_assist".into(),
            provider: Provider::Gemini,
            backend_kind: GoogleBackendKind::GoogleCodeAssist.as_str().into(),
            base_url: None,
            options: serde_json::Value::Null,
            server: None,
        };

        assert_eq!(
            configured_or_default_base_url(GoogleBackendKind::GoogleCodeAssist, &backend)
                .as_deref(),
            Some("https://cloudcode-pa.googleapis.com")
        );
        assert!(
            configured_or_default_base_url(GoogleBackendKind::VertexAi, &backend).is_none(),
            "Vertex remains region-specific and must still be configured"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    struct NoopAuthorizer;

    #[cfg(not(target_arch = "wasm32"))]
    #[async_trait::async_trait]
    impl HttpAuthorizer for NoopAuthorizer {
        async fn authorize(
            &self,
            _req: &mut HttpAuthorizationRequest<'_>,
        ) -> Result<(), meerkat_core::AuthError> {
            Ok(())
        }

        fn label(&self) -> &'static str {
            "noop"
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn code_assist_dynamic_authorizer_builds_client_without_configured_base_url() {
        let backend = Arc::new(BackendProfile {
            id: "google_code_assist".into(),
            provider: Provider::Gemini,
            backend_kind: GoogleBackendKind::GoogleCodeAssist.as_str().into(),
            base_url: None,
            options: serde_json::Value::Null,
            server: None,
        });
        let authorizer: Arc<dyn HttpAuthorizer> = Arc::new(NoopAuthorizer);
        let lease: Arc<dyn AuthLease> = Arc::new(
            meerkat_llm_core::provider_runtime::binding::DynamicLease::from_authorizer(
                authorizer,
                AuthMetadata::default(),
                "test-google-oauth",
            ),
        );
        let connection = ResolvedConnection {
            provider: Provider::Gemini,
            backend: NormalizedBackendKind::Google(GoogleBackendKind::GoogleCodeAssist),
            backend_profile: backend,
            credential_identity: meerkat_core::AuthCredentialIdentity::from_auth_binding(
                &meerkat_core::AuthBindingRef {
                    realm: meerkat_core::RealmId::parse("dev").expect("valid realm"),
                    binding: meerkat_core::BindingId::parse("google").expect("valid binding"),
                    profile: None,
                    origin: meerkat_core::BindingOrigin::Configured,
                },
            ),
            auth_lease: lease,
        };

        GoogleProviderRuntime
            .build_client(connection)
            .expect("Google OAuth Code Assist should use the default cloudcode base URL");
    }

    /// Structural pin for credential clients built inside a function (the
    /// refresh and setup paths): the production part of this file builds no
    /// HTTP client other than `credential_http_client`, so a revert to a
    /// default client fails here.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn production_code_builds_only_the_redirect_free_credential_client() {
        let source = include_str!("mod.rs");
        let production = &source[..source.find("\nmod tests {").unwrap()];
        for forbidden in [
            concat!("Client", "::new()"),
            concat!("Client", "::default()"),
            concat!("Client", "::builder()"),
        ] {
            assert!(!production.contains(forbidden), "{forbidden}");
        }
        assert!(production.contains("credential_http_client()"));
    }
}

#[cfg(all(test, not(target_arch = "wasm32"), feature = "oauth"))]
#[test]
fn ce_stale_refresh_remains_stale_credential() {
    let result = google_code_assist_oauth_refresh_error(
        oauth::GoogleCodeAssistOAuthError::Refresh(
            meerkat_auth_core::RefreshError::StalePreparation,
        ),
        String::new(),
    );
    assert!(matches!(
        result,
        ProviderAuthError::Auth(AuthError::StaleCredential)
    ));
}

#[cfg(all(test, feature = "oauth", not(target_arch = "wasm32")))]
#[path = "managed_lifetime_tests.rs"]
mod managed_lifetime_tests;
