#![cfg(all(not(target_arch = "wasm32"), feature = "oauth"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods
)]

// The test crate and runtime depend on the SAME normal auth-core library.
// Keeping these cases in lib-test would duplicate its OAuth trait identity.
use async_trait::async_trait;
use chrono::Utc;
use meerkat_auth_core::auth_oauth::OAuthTokenResult;
use meerkat_auth_core::auth_store::{
    PersistedAuthMode, PersistedTokens, ProviderAuthPersistence, TokenKey, TokenStore,
};
use meerkat_auth_core::connector_oauth::{
    ConnectorAccountObservation, ConnectorOAuthDescriptor, ConnectorOAuthRefusal,
    OAuthBrowserActionRef,
};
use meerkat_auth_core::mcp_oauth::{
    MCP_INTERACTIVE_LOGIN_TIMEOUT, MCP_OAUTH_CALLBACK_PATH, McpOAuthAccountStrategy,
    McpOAuthAttemptCleanup, McpOAuthAuthority, McpOAuthBrowserLaunch, McpOAuthCallback,
    McpOAuthCeremonyContext, McpOAuthClientAuthMethod, McpOAuthClientProfile,
    McpOAuthClientProfileRefusal, McpOAuthClientSecret, McpOAuthError, McpOAuthListenerCleanup,
    McpOAuthLoginComplete, McpOAuthLoginDisposition, McpOAuthLoginStart, McpOAuthLoopbackBegin,
    McpOAuthPendingLogin, McpOAuthRegisteredCallback, McpRegisteredRedirectBase, McpServerIdentity,
    McpStoredCredentialPhase, OAuthStartAdmission,
};
use meerkat_auth_core::oauth_flow::OAuthFlowError;
use meerkat_core::generated::auth_lease_durable_lifecycle_marker as durable_marker;
use meerkat_core::handles::{AUTH_LEASE_TTL_REFRESH_WINDOW_SECS, GeneratedAuthLeaseHandle};
use meerkat_runtime::handles::RuntimeOAuthFlowHandle;
use reqwest::Client;
use std::sync::Arc;
use std::time::Duration;

// This fixture retains existing native handles; it defines no auth state,
// terminal-owner marker, alternate registry, or production API.
/// Test-side browser. Production hosts own the browser; the native authority
/// no longer opens one.
#[async_trait]
trait TestBrowser: Send + Sync {
    async fn open(&self, url: &str) -> Result<(), McpOAuthError>;
}

/// Retires an abandoned attempt if the host's wait is cancelled or fails.
struct PendingLoginGuard<'a> {
    authority: &'a McpOAuthAuthority,
    target: &'a McpServerIdentity,
    start: Option<McpOAuthLoginStart>,
}

impl Drop for PendingLoginGuard<'_> {
    fn drop(&mut self) {
        if let Some(start) = self.start.take() {
            let _ = self.authority.login_cancel(self.target, &start);
        }
    }
}

/// The host role for the split seam: own the loopback listener and browser,
/// admit through `login_start`, deliver the callback to `login_complete`.
async fn host_login(
    authority: &McpOAuthAuthority,
    browser: &dyn TestBrowser,
    target: &McpServerIdentity,
    www_authenticate: Option<&str>,
) -> Result<String, McpOAuthError> {
    let exchange_failed = |reason: String| McpOAuthError::TokenExchangeFailed {
        server_name: target.server_name().to_owned(),
        reason,
    };
    let binding = meerkat_auth_core::auth_oauth::bind_loopback_callback(MCP_OAUTH_CALLBACK_PATH)
        .await
        .map_err(|error| exchange_failed(error.to_string()))?;
    let start = match authority
        .login_start(target, &binding.redirect_url, www_authenticate)
        .await
    {
        Ok(start) => start,
        Err(error) => {
            let _ = binding.cancel().await;
            return Err(error);
        }
    };
    let mut guard = PendingLoginGuard {
        authority,
        target,
        start: Some(start.clone()),
    };
    let callback = binding.expect_state(start.state.clone());
    if let Err(error) = browser.open(&start.authorize_url).await {
        let _ = callback.cancel().await;
        return Err(error);
    }
    let outcome = callback
        .wait(MCP_INTERACTIVE_LOGIN_TIMEOUT)
        .await
        .map_err(|error| exchange_failed(error.to_string()))?;
    guard.start = None;
    authority
        .login_complete(
            target,
            McpOAuthCallback {
                redirect_uri: start.redirect_uri,
                state: outcome.state,
                code: outcome.code,
            },
        )
        .await?;
    authority.require_stored_bearer_token(target).await
}

#[derive(Clone)]
struct FixtureAuthority {
    native: McpOAuthAuthority,
    auth_lease: GeneratedAuthLeaseHandle,
    flows: Arc<RuntimeOAuthFlowHandle>,
    browser: Arc<dyn TestBrowser>,
}

impl std::ops::Deref for FixtureAuthority {
    type Target = McpOAuthAuthority;
    fn deref(&self) -> &Self::Target {
        &self.native
    }
}

impl FixtureAuthority {
    fn with_fixture_http(
        persistence: ProviderAuthPersistence,
        browser: Arc<dyn TestBrowser>,
        http: Client,
        owner: TestAuthAuthority,
    ) -> Self {
        let flows = Arc::new(RuntimeOAuthFlowHandle::new_with_auth_lease(
            MCP_INTERACTIVE_LOGIN_TIMEOUT,
            owner.lifecycle,
        ));
        let native = McpOAuthAuthority::with_http(persistence, http, owner.generated.clone())
            .with_interactive_strategy(flows.clone(), Arc::new(FixtureAccountStrategy))
            .expect("fixture uses the actual matched runtime flow owner");
        Self {
            native,
            auth_lease: owner.generated,
            flows,
            browser,
        }
    }

    async fn interactive_login(
        &self,
        target: &McpServerIdentity,
        www_authenticate: Option<&str>,
    ) -> Result<String, McpOAuthError> {
        host_login(
            &self.native,
            self.browser.as_ref(),
            target,
            www_authenticate,
        )
        .await
    }

    fn with_test_http(
        token_store: Arc<EphemeralTokenStore>,
        browser: Arc<dyn TestBrowser>,
        http: Client,
        owner: TestAuthAuthority,
    ) -> Self {
        Self::with_fixture_http(
            ProviderAuthPersistence::new(token_store, Arc::new(InMemoryCoordinator::new())),
            browser,
            http,
            owner,
        )
    }

    fn publish_login_tokens_via_lease(
        &self,
        target: &McpServerIdentity,
        key: &TokenKey,
        tokens: &PersistedTokens,
    ) -> Result<PersistedTokens, McpOAuthError> {
        let lease_key = target.lease_key()?;
        let lifecycle_err =
            |error: meerkat_core::handles::DslTransitionError| McpOAuthError::AuthLifecycle {
                server_name: target.server_name().to_string(),
                reason: error.to_string(),
            };
        // Clear the credential side before publishing the freshly minted
        // credential. This transition is fallible and therefore participates
        // in the caller's snapshot-backed transaction; it is never ignored.
        self.auth_lease
            .release_credential_lifecycle(&lease_key)
            .map_err(lifecycle_err)?;
        let expires_at = meerkat_core::persisted_token_expires_at_epoch_secs(tokens);
        let transition = self
            .auth_lease
            .acquire_lease(&lease_key, expires_at)
            .map_err(lifecycle_err)?;
        meerkat_core::mark_tokens_lifecycle_published_for_transition(key, tokens, &transition)
            .map_err(|error| McpOAuthError::AuthLifecycle {
                server_name: target.server_name().to_string(),
                reason: error.to_string(),
            })
    }
}

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use meerkat_auth_core::{EphemeralTokenStore, InMemoryCoordinator};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::net::TcpListener;
use tokio::sync::Notify;

/// A certified `AuthMachine` lease handle for tests. `meerkat-runtime` is a
/// dev-dependency, so tests can mint the same generated lease the CLI
/// injects in production (the lib cannot, to avoid a dep cycle).
#[derive(Clone)]
struct TestAuthAuthority {
    lifecycle: Arc<meerkat_runtime::RuntimeAuthLeaseHandle>,
    generated: GeneratedAuthLeaseHandle,
}
impl std::ops::Deref for TestAuthAuthority {
    type Target = GeneratedAuthLeaseHandle;
    fn deref(&self) -> &Self::Target {
        &self.generated
    }
}
fn test_auth_lease() -> TestAuthAuthority {
    let lifecycle = Arc::new(meerkat_runtime::RuntimeAuthLeaseHandle::new());
    let generated =
        meerkat_runtime::protocol_auth_lease_lifecycle_publication::generated_auth_lease_handle(
            lifecycle.clone(),
        )
        .unwrap();
    TestAuthAuthority {
        lifecycle,
        generated,
    }
}

struct FixtureAccountStrategy;
#[async_trait]
impl McpOAuthAccountStrategy for FixtureAccountStrategy {
    fn descriptor(
        &self,
        _target: &McpServerIdentity,
        context: &McpOAuthCeremonyContext<'_>,
    ) -> Result<ConnectorOAuthDescriptor, ConnectorOAuthRefusal> {
        meerkat_auth_core::connector_oauth::ConnectorOAuthParameters {
            issuer: context.issuer.to_owned(),
            client: context.client.to_owned(),
            resource: context.resource.to_owned(),
            redirect_uri: context.redirect_uri.to_owned(),
            scopes: ["mcp.read".to_owned()].into(),
            expected_account: "fixture-account-42".into(),
            strategy_id: "test-provider-authenticated-evidence".into(),
            client_auth_profile: None,
            protocol: None,
        }
        .try_into()
    }
    async fn observe_account(
        &self,
        _descriptor: &ConnectorOAuthDescriptor,
        tokens: &OAuthTokenResult,
    ) -> Result<ConnectorAccountObservation, ConnectorOAuthRefusal> {
        // This is fixture-provider evidence, not a general issuer strategy.
        // The exact token and scope must be produced by its real HTTP flow.
        if tokens.access_token != "access-token" || tokens.scope.as_deref() != Some("mcp.read") {
            return Err(ConnectorOAuthRefusal::VerificationUnavailable);
        }
        Ok(ConnectorAccountObservation {
            account: "fixture-account-42".into(),
            granted_scopes: ["mcp.read".to_owned()].into(),
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
enum AuthorizeOutcome {
    #[default]
    Success,
    StateMismatch,
    Denied,
    NoCallback,
}

#[derive(Default)]
struct TestState {
    opened_url: Mutex<Option<String>>,
    redirect_uri: Mutex<Option<String>>,
    registration_requests: Mutex<Vec<Value>>,
    token_requests: Mutex<Vec<Value>>,
    token_error_responses: Mutex<Vec<Value>>,
    include_registration_endpoint: Mutex<bool>,
    omit_token_endpoint_auth_method: Mutex<bool>,
    resource_override: Mutex<Option<String>>,
    issuer_override: Mutex<Option<String>>,
    authorize_outcome: Mutex<AuthorizeOutcome>,
    token_fails: Mutex<bool>,
    token_transiently_fails: Mutex<bool>,
    /// The refresh is refused with a body that echoes secrets (a
    /// non-conforming authorization server).
    token_refresh_echoes_secrets: Mutex<bool>,
    token_scope_override: Mutex<Option<String>>,
    userinfo_sub: Mutex<Option<String>>,
    omit_userinfo_endpoint: Mutex<bool>,
    userinfo_endpoint_override: Mutex<Option<String>>,
    request_paths: Mutex<Vec<String>>,
    redirect_authorization_metadata: AtomicBool,
    redirect_token: AtomicBool,
    userinfo_requests: Mutex<Vec<Option<String>>>,
    pause_refresh: AtomicBool,
    refresh_started: Notify,
    refresh_release: Notify,
    /// Hold the authorization-code exchange until released.
    pause_code_exchange: AtomicBool,
    code_exchange_started: Notify,
    code_exchange_release: Notify,
    /// `scopes_supported` the authorization-server metadata advertises.
    authorization_scopes_supported: Mutex<Option<Vec<String>>>,
    /// Serve the authorization-server metadata only through OpenID Connect
    /// discovery: the RFC 8414 well-known path is absent.
    authorization_metadata_via_openid_configuration: AtomicBool,
    /// The `token_endpoint_auth_method` dynamic registration answers with,
    /// in place of `none`.
    token_endpoint_auth_method_override: Mutex<Option<String>>,
    /// The authorization-server metadata advertises
    /// `authorization_response_iss_parameter_supported` (RFC 9207).
    iss_parameter_supported: AtomicBool,
    /// Paths whose requests are accepted and never answered (the connection
    /// stays open).
    stalled_paths: Mutex<Vec<String>>,
    /// Signalled when a request to a stalled path has arrived.
    stalled: Notify,
    /// Every answer is delayed by this long.
    answer_delay: Mutex<Option<Duration>>,
    /// The `Authorization` header of each token request, in the order of
    /// `token_requests`.
    token_authorizations: Mutex<Vec<Option<String>>>,
    /// When set, the token endpoint authenticates this confidential client
    /// and answers `401 invalid_client` to any other request.
    required_client_auth: Mutex<Option<RequiredClientAuth>>,
    /// Each token response issues a new refresh token, and a refresh must
    /// present the newest one issued (single-use refresh tokens).
    rotate_refresh_tokens: AtomicBool,
    /// The refresh tokens issued while `rotate_refresh_tokens` is set.
    issued_refresh_tokens: Mutex<Vec<String>>,
    /// The server publishes no protected resource metadata: the well-known
    /// document is absent.
    protected_resource_absent: AtomicBool,
    /// The protected resource metadata URL answers with this status and no
    /// document (a redirection status answers a redirect).
    protected_resource_answer: Mutex<Option<StatusCode>>,
    /// The protected resource metadata location under the server's own
    /// endpoint path answers with this status and no document, in place of
    /// `404` (a `401` carries a challenge that names no resource metadata).
    endpoint_path_resource_answer: Mutex<Option<StatusCode>>,
    /// The protected resource metadata location at the origin root, without
    /// the server's path, answers with this status and no document, in
    /// place of `404`.
    origin_root_resource_answer: Mutex<Option<StatusCode>>,
    /// The `401` of the location under the endpoint path carries a
    /// challenge that names resource metadata.
    endpoint_path_challenge_names_resource_metadata: AtomicBool,
    /// The `401` of the location under the endpoint path carries exactly
    /// this challenge.
    endpoint_path_challenge: Mutex<Option<&'static str>>,
    /// The origin-root location without the server's path serves a
    /// protected resource metadata document that names this authorization
    /// server.
    origin_root_resource_authorization_server: Mutex<Option<String>>,
    /// The server publishes no authorization-server metadata: the RFC 8414
    /// and the OpenID Connect discovery documents are both absent.
    authorization_metadata_absent: AtomicBool,
    /// The authorization server the protected resource metadata names, in
    /// place of the fixture's own origin.
    authorization_server_override: Mutex<Option<String>>,
}

/// The pre-registered client a token endpoint authenticates (for a public
/// one, `secret` is unused: it must send no secret and no Basic header).
#[derive(Clone)]
struct RequiredClientAuth {
    method: McpOAuthClientAuthMethod,
    client_id: String,
    secret: String,
}

impl RequiredClientAuth {
    /// Whether a token request authenticates exactly this client by exactly
    /// its method (RFC 6749 section 2.3.1).
    fn authenticates(&self, authorization: Option<&str>, body: &HashMap<String, String>) -> bool {
        match self.method {
            McpOAuthClientAuthMethod::ClientSecretBasic => {
                authorization.and_then(basic_credentials)
                    == Some((self.client_id.clone(), self.secret.clone()))
                    && !body.contains_key("client_secret")
            }
            McpOAuthClientAuthMethod::ClientSecretPost => {
                authorization.is_none()
                    && body.get("client_id") == Some(&self.client_id)
                    && body.get("client_secret") == Some(&self.secret)
            }
            McpOAuthClientAuthMethod::None => {
                authorization.is_none()
                    && body.get("client_id") == Some(&self.client_id)
                    && !body.contains_key("client_secret")
            }
            _ => false,
        }
    }
}

/// The client id and secret of a Basic header, decoded as an authorization
/// server does (RFC 6749 section 2.3.1: each part form-encoded, then joined
/// by `:`).
fn basic_credentials(header: &str) -> Option<(String, String)> {
    use base64::Engine as _;
    let encoded = header.strip_prefix("Basic ")?;
    let decoded = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?,
    )
    .ok()?;
    let (client_id, secret) = decoded.split_once(':')?;
    Some((
        urlencoding::decode(client_id).ok()?.into_owned(),
        urlencoding::decode(secret).ok()?.into_owned(),
    ))
}

struct RecordingBrowser {
    state: Arc<TestState>,
    http: Client,
}

#[async_trait]
impl TestBrowser for RecordingBrowser {
    async fn open(&self, url: &str) -> Result<(), McpOAuthError> {
        *self.state.opened_url.lock() = Some(url.to_string());
        let _response = self.http.get(url).send().await.unwrap();
        Ok(())
    }
}

struct NoCallbackBrowser {
    state: Arc<TestState>,
}

struct FailNextSaveStore {
    inner: Arc<EphemeralTokenStore>,
    fail_next_save: AtomicBool,
}

#[cfg(feature = "file-lock")]
struct FailNextSaveDynStore {
    inner: Arc<dyn TokenStore>,
    fail_next_save: AtomicBool,
}

struct FailClearStore {
    inner: Arc<EphemeralTokenStore>,
}

#[async_trait]
impl TokenStore for FailClearStore {
    async fn load(
        &self,
        key: &TokenKey,
    ) -> Result<Option<PersistedTokens>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.load(key).await
    }

    async fn save(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
        tokens: &PersistedTokens,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.save(fence, key, tokens).await
    }

    async fn clear(
        &self,
        _fence: &meerkat_core::AdmissionGuard,
        _key: &TokenKey,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        Err(meerkat_auth_core::auth_store::TokenStoreError::Io(
            "injected clear failure".to_string(),
        ))
    }

    async fn list(&self) -> Result<Vec<TokenKey>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.list().await
    }

    fn backend_name(&self) -> &'static str {
        "fail-clear"
    }
}

#[cfg(feature = "file-lock")]
#[async_trait]
impl TokenStore for FailNextSaveDynStore {
    async fn load(
        &self,
        key: &TokenKey,
    ) -> Result<Option<PersistedTokens>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.load(key).await
    }

    async fn save(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
        tokens: &PersistedTokens,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        if self.fail_next_save.swap(false, Ordering::SeqCst) {
            return Err(meerkat_auth_core::auth_store::TokenStoreError::Io(
                "injected save failure".to_string(),
            ));
        }
        self.inner.save(fence, key, tokens).await
    }

    async fn clear(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.clear(fence, key).await
    }

    async fn list(&self) -> Result<Vec<TokenKey>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.list().await
    }

    fn backend_name(&self) -> &'static str {
        "fail-next-save-dyn"
    }
}

#[async_trait]
impl TokenStore for FailNextSaveStore {
    async fn load(
        &self,
        key: &TokenKey,
    ) -> Result<Option<PersistedTokens>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.load(key).await
    }

    async fn save(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
        tokens: &PersistedTokens,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        if self.fail_next_save.swap(false, Ordering::SeqCst) {
            return Err(meerkat_auth_core::auth_store::TokenStoreError::Io(
                "injected save failure".to_string(),
            ));
        }
        self.inner.save(fence, key, tokens).await
    }

    async fn clear(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.clear(fence, key).await
    }

    async fn list(&self) -> Result<Vec<TokenKey>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.list().await
    }

    fn backend_name(&self) -> &'static str {
        "fail-next-save"
    }
}

#[async_trait]
impl TestBrowser for NoCallbackBrowser {
    async fn open(&self, url: &str) -> Result<(), McpOAuthError> {
        *self.state.opened_url.lock() = Some(url.to_string());
        // All real discovery and DCR I/O already completed. Only now pause
        // Tokio so the unchanged native 300-second callback timer can elapse.
        // No callback result is substituted, and AuthMachine remains real.
        tokio::time::pause();
        Ok(())
    }
}

async fn spawn_oauth_fixture() -> (String, Arc<TestState>) {
    let state = Arc::new(TestState {
        include_registration_endpoint: Mutex::new(true),
        ..TestState::default()
    });
    let app = Router::new()
        .route("/mcp", post(mcp_endpoint))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource),
        )
        .route(
            "/mcp/.well-known/oauth-protected-resource",
            get(endpoint_path_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource",
            get(origin_root_resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_metadata),
        )
        .route("/register", post(register_client))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route(
            "/.well-known/openid-configuration",
            get(openid_configuration),
        )
        .route("/userinfo", get(userinfo))
        .route("/redirected", get(redirected).post(redirected))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&state),
            record_request,
        ))
        .with_state(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), state)
}

async fn record_request(
    State(state): State<Arc<TestState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = request.uri().path().to_owned();
    state.request_paths.lock().push(path.clone());
    let stalled = state.stalled_paths.lock().contains(&path);
    if stalled {
        // Accepted, never answered.
        state.stalled.notify_one();
        std::future::pending::<()>().await;
    }
    let delay = *state.answer_delay.lock();
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
    next.run(request).await
}

async fn redirected() -> impl IntoResponse {
    (StatusCode::OK, "redirect target must never be reached")
}

async fn mcp_endpoint(headers: HeaderMap) -> impl IntoResponse {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some("Bearer access-token")
    {
        return (
            StatusCode::OK,
            Json(serde_json::json!({"jsonrpc":"2.0","id":1,"result":{}})),
        )
            .into_response();
    }
    (
        StatusCode::UNAUTHORIZED,
        [(
            "www-authenticate",
            r#"Bearer error="invalid_request", resource_metadata="/.well-known/oauth-protected-resource/mcp""#,
        )],
        "",
    )
        .into_response()
}

/// The answer of a protected resource metadata location that serves no
/// document: `status`, or `404` when none is set.
fn documentless_answer(status: Option<StatusCode>) -> axum::response::Response {
    match status {
        None => StatusCode::NOT_FOUND.into_response(),
        Some(status) if status.is_redirection() => {
            Redirect::temporary("/redirected").into_response()
        }
        Some(StatusCode::UNAUTHORIZED) => (
            StatusCode::UNAUTHORIZED,
            [(
                "www-authenticate",
                r#"Bearer realm="OAuth", error="invalid_token""#,
            )],
            "",
        )
            .into_response(),
        Some(status) => status.into_response(),
    }
}

async fn endpoint_path_resource(State(state): State<Arc<TestState>>) -> axum::response::Response {
    let answer = *state.endpoint_path_resource_answer.lock();
    if answer == Some(StatusCode::UNAUTHORIZED)
        && let Some(challenge) = *state.endpoint_path_challenge.lock()
    {
        return (
            StatusCode::UNAUTHORIZED,
            [("www-authenticate", challenge)],
            "",
        )
            .into_response();
    }
    if answer == Some(StatusCode::UNAUTHORIZED)
        && state
            .endpoint_path_challenge_names_resource_metadata
            .load(Ordering::SeqCst)
    {
        return (
            StatusCode::UNAUTHORIZED,
            [(
                "www-authenticate",
                r#"Bearer error="invalid_token", resource_metadata="/guarded/resource-metadata""#,
            )],
            "",
        )
            .into_response();
    }
    documentless_answer(answer)
}

async fn origin_root_resource(
    State(state): State<Arc<TestState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if let Some(authorization_server) = state
        .origin_root_resource_authorization_server
        .lock()
        .clone()
    {
        let host = headers
            .get("host")
            .and_then(|value| value.to_str().ok())
            .unwrap();
        return Json(serde_json::json!({
            "resource": format!("http://{host}/mcp"),
            "authorization_servers": [authorization_server],
        }))
        .into_response();
    }
    documentless_answer(*state.origin_root_resource_answer.lock())
}

async fn protected_resource(
    State(state): State<Arc<TestState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if state.protected_resource_absent.load(Ordering::SeqCst) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(status) = *state.protected_resource_answer.lock() {
        if status.is_redirection() {
            return Redirect::temporary("/redirected").into_response();
        }
        return status.into_response();
    }
    let host = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .unwrap();
    let resource = state
        .resource_override
        .lock()
        .clone()
        .unwrap_or_else(|| format!("http://{host}/mcp"));
    let authorization_server = state
        .authorization_server_override
        .lock()
        .clone()
        .unwrap_or_else(|| format!("http://{host}"));
    Json(serde_json::json!({
        "resource": resource,
        "authorization_servers": [authorization_server],
        "scopes_supported": ["mcp.read"]
    }))
    .into_response()
}

async fn authorization_metadata(
    State(state): State<Arc<TestState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if state.redirect_authorization_metadata.load(Ordering::SeqCst) {
        return Redirect::temporary("/redirected").into_response();
    }
    if state
        .authorization_metadata_via_openid_configuration
        .load(Ordering::SeqCst)
        || state.authorization_metadata_absent.load(Ordering::SeqCst)
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let host = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .unwrap();
    Json(authorization_server_document(&state, host)).into_response()
}

fn authorization_server_document(state: &TestState, host: &str) -> Value {
    let issuer = state
        .issuer_override
        .lock()
        .clone()
        .unwrap_or_else(|| format!("http://{host}"));
    let mut body = serde_json::json!({
        "issuer": issuer,
        "code_challenge_methods_supported": ["S256"],
        "authorization_endpoint": "/authorize",
        "token_endpoint": "/token",
    });
    if *state.include_registration_endpoint.lock() {
        body["registration_endpoint"] = serde_json::json!("/register");
    }
    if let Some(scopes) = state.authorization_scopes_supported.lock().clone() {
        body["scopes_supported"] = serde_json::json!(scopes);
    }
    if state.iss_parameter_supported.load(Ordering::SeqCst) {
        body["authorization_response_iss_parameter_supported"] = serde_json::json!(true);
    }
    body
}

async fn register_client(
    State(state): State<Arc<TestState>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let redirect_uri = body["redirect_uris"][0].as_str().unwrap().to_string();
    state.registration_requests.lock().push(body);
    *state.redirect_uri.lock() = Some(redirect_uri);
    Json(serde_json::json!({
        "client_id": "client-123",
        "client_secret": "ignored-secret-for-public-client",
        "token_endpoint_auth_method": if *state.omit_token_endpoint_auth_method.lock() {
            Value::Null
        } else {
            Value::String(
                state
                    .token_endpoint_auth_method_override
                    .lock()
                    .clone()
                    .unwrap_or_else(|| "none".to_string()),
            )
        }
    }))
}

async fn authorize(
    State(state): State<Arc<TestState>>,
    Query(params): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    // The authorize request names its loopback redirect; a reconnect reuses
    // the registered client with a new loopback port (RFC 8252 section 7.3).
    let redirect_uri = params
        .get("redirect_uri")
        .cloned()
        .or_else(|| state.redirect_uri.lock().clone())
        .unwrap();
    let state_param = params.get("state").unwrap();
    match *state.authorize_outcome.lock() {
        AuthorizeOutcome::Success => Redirect::temporary(&format!(
            "{redirect_uri}?code=fixture-code&state={state_param}"
        ))
        .into_response(),
        AuthorizeOutcome::StateMismatch => {
            Redirect::temporary(&format!("{redirect_uri}?code=fixture-code&state=wrong"))
                .into_response()
        }
        AuthorizeOutcome::Denied => Redirect::temporary(&format!(
            "{redirect_uri}?error=access_denied&state={state_param}"
        ))
        .into_response(),
        AuthorizeOutcome::NoCallback => {
            (StatusCode::OK, "authorization left pending").into_response()
        }
    }
}

const TOKEN_EXCHANGE_ERROR_CANARY: &str = "synthetic-provider-error-secret-canary";
const REFRESH_ERROR_BODY_CANARY: &str = "synthetic-refresh-error-body-secret-canary";

async fn token(
    State(state): State<Arc<TestState>>,
    headers: HeaderMap,
    Form(body): Form<HashMap<String, String>>,
) -> impl IntoResponse {
    state
        .token_requests
        .lock()
        .push(serde_json::to_value(&body).unwrap());
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    state
        .token_authorizations
        .lock()
        .push(authorization.clone());
    if state.redirect_token.load(Ordering::SeqCst) {
        return Redirect::temporary("/redirected").into_response();
    }
    if body.get("grant_type").map(String::as_str) == Some("refresh_token")
        && state.pause_refresh.load(Ordering::SeqCst)
    {
        state.refresh_started.notify_one();
        state.refresh_release.notified().await;
    }
    if body.get("grant_type").map(String::as_str) == Some("authorization_code")
        && state.pause_code_exchange.load(Ordering::SeqCst)
    {
        state.code_exchange_started.notify_one();
        state.code_exchange_release.notified().await;
    }
    let required = state.required_client_auth.lock().clone();
    if let Some(required) = required
        && !required.authenticates(authorization.as_deref(), &body)
    {
        // A non-conforming server that echoes the presented secret: it must
        // never reach an error's text.
        let body = serde_json::json!({
            "error": "invalid_client",
            "error_description": body.get("client_secret"),
        });
        state.token_error_responses.lock().push(serde_json::json!({
            "status": StatusCode::UNAUTHORIZED.as_u16(),
            "body": body,
        }));
        return (StatusCode::UNAUTHORIZED, Json(body)).into_response();
    }
    if *state.token_fails.lock() {
        // RFC 6749 §5.2 error response: a JSON body carrying the typed
        // `error` code. The refresh-failure classifier parses this `error`
        // field to decide reauth-vs-retry.
        let body = serde_json::json!({
            "error": "invalid_grant",
            "error_description": TOKEN_EXCHANGE_ERROR_CANARY,
        });
        state.token_error_responses.lock().push(serde_json::json!({
            "status": StatusCode::BAD_REQUEST.as_u16(),
            "body": body,
        }));
        return (StatusCode::BAD_REQUEST, Json(body)).into_response();
    }
    if *state.token_refresh_echoes_secrets.lock() {
        let body = serde_json::json!({
            // Not a well-formed RFC 6749 code: never rendered either.
            "error": format!("server_error {REFRESH_ERROR_BODY_CANARY}"),
            "error_description": REFRESH_ERROR_BODY_CANARY,
            "echoed_grant": body.get("refresh_token"),
        });
        state.token_error_responses.lock().push(serde_json::json!({
            "status": StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
            "body": body,
        }));
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(body)).into_response();
    }
    if *state.token_transiently_fails.lock() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "temporarily_unavailable" })),
        )
            .into_response();
    }
    let scope = state
        .token_scope_override
        .lock()
        .clone()
        .unwrap_or_else(|| "mcp.read".to_owned());
    let refresh_token = if state.rotate_refresh_tokens.load(Ordering::SeqCst) {
        let mut issued = state.issued_refresh_tokens.lock();
        // A refresh token is single-use: a refresh presents the newest one.
        if body.get("grant_type").map(String::as_str) == Some("refresh_token")
            && body.get("refresh_token") != issued.last()
        {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "invalid_grant" })),
            )
                .into_response();
        }
        let next = format!("refresh-token-{}", issued.len() + 1);
        issued.push(next.clone());
        next
    } else {
        "refresh-token".to_owned()
    };
    Json(serde_json::json!({
        "access_token": "access-token",
        "refresh_token": refresh_token,
        "expires_in": 3600,
        "scope": scope
    }))
    .into_response()
}

async fn openid_configuration(
    State(state): State<Arc<TestState>>,
    headers: HeaderMap,
) -> axum::response::Response {
    if state.authorization_metadata_absent.load(Ordering::SeqCst) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let host = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .unwrap();
    let mut body = if state
        .authorization_metadata_via_openid_configuration
        .load(Ordering::SeqCst)
    {
        // OpenID Connect discovery carries the authorization-server facts
        // when the RFC 8414 document is absent.
        authorization_server_document(&state, host)
    } else {
        serde_json::json!({ "issuer": format!("http://{host}") })
    };
    if !*state.omit_userinfo_endpoint.lock() {
        let endpoint = state
            .userinfo_endpoint_override
            .lock()
            .clone()
            .unwrap_or_else(|| format!("http://{host}/userinfo"));
        body["userinfo_endpoint"] = serde_json::json!(endpoint);
    }
    Json(body).into_response()
}

async fn userinfo(State(state): State<Arc<TestState>>, headers: HeaderMap) -> impl IntoResponse {
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    state.userinfo_requests.lock().push(authorization.clone());
    if authorization.as_deref() != Some("Bearer access-token") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let sub = state
        .userinfo_sub
        .lock()
        .clone()
        .unwrap_or_else(|| "oidc-subject-7".to_owned());
    Json(serde_json::json!({ "sub": sub })).into_response()
}

#[tokio::test]
async fn interactive_login_token_write_is_lease_published() {
    // Row #349 gate (2): the post-login durable token write carries the
    // AuthMachine lease lifecycle marker — the credential write is owned by
    // a committed lease transition, not a bare store.save.
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let auth_lease = test_auth_lease();
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), auth_lease.clone());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    authority
        .interactive_login(&target, None)
        .await
        .expect("login succeeds");

    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(
        meerkat_core::tokens_lifecycle_published(&stored),
        "post-login token write must be wrapped in an AuthMachine lease transition"
    );
    // The pre-existing MCP metadata survives alongside the marker.
    assert_eq!(stored.metadata["client"]["client_id"], "client-123");
}

#[tokio::test]
async fn refreshed_token_write_is_lease_published() {
    // The refresh-success persist mirrors the login path: refreshed
    // tokens carry the AuthMachine lease lifecycle marker stamped at the
    // refreshed credential's own expiry — never a bare store.save that
    // drops the lifecycle-published marker.
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    authority
        .interactive_login(&target, None)
        .await
        .expect("initial login succeeds");
    let key = target.token_key().unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;

    let token = authority
        .stored_bearer_token(&target)
        .await
        .expect("expired token refreshes")
        .expect("refresh yields a bearer token");
    assert_eq!(token, "access-token");

    let refreshed = store.load(&key).await.unwrap().unwrap();
    assert!(
        meerkat_core::tokens_lifecycle_published(&refreshed),
        "post-refresh token write must be wrapped in an AuthMachine lease transition"
    );
    // The marker is stamped against the refreshed credential's expiry.
    let publication = meerkat_core::tokens_lifecycle_publication(&refreshed)
        .expect("refreshed tokens carry a lifecycle publication");
    assert_eq!(
        publication.expires_at,
        meerkat_core::persisted_token_expires_at_epoch_secs(&refreshed),
        "lifecycle marker expiry must match the refreshed token expiry"
    );
    // MCP metadata survives the refresh publish.
    assert_eq!(refreshed.metadata["client"]["client_id"], "client-123");
}

#[tokio::test]
async fn unmarked_non_expiring_stored_token_is_dead_data() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        auth_lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    authority.interactive_login(&target, None).await.unwrap();
    let key = target.token_key().unwrap();
    let mut stored = store.load(&key).await.unwrap().unwrap();
    // Rebuild only the original MCP metadata fields. This deliberately drops
    // the lifecycle publication, exactly as the old private-struct roundtrip.
    assert_eq!(stored.metadata["server_name"], target.server_name());
    assert_eq!(stored.metadata["server_url"], target.server_url());
    let metadata = serde_json::json!({
        "server_name": stored.metadata["server_name"],
        "server_url": stored.metadata["server_url"],
        "discovery": stored.metadata["discovery"],
        "client": stored.metadata["client"],
    });
    stored.expires_at = None;
    stored.metadata = metadata;
    store
        .save(&meerkat_core::AdmissionGuard::none(), &key, &stored)
        .await
        .unwrap();
    auth_lease
        .release_lease(&target.lease_key().unwrap())
        .unwrap();

    let error = authority
        .stored_bearer_token(&target)
        .await
        .expect_err("unmarked persisted bytes must never be admitted");
    assert!(matches!(error, McpOAuthError::ReauthRequired { .. }));
    assert_eq!(
        state.token_requests.lock().len(),
        1,
        "dead stored bytes must not reach the refresh endpoint"
    );
}

#[tokio::test]
async fn marked_non_expiring_stored_token_restores_and_is_admitted() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        auth_lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    authority.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = None;
    })
    .await;
    let lease_key = target.lease_key().unwrap();
    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(durable_marker::marker_payload_valid_for_tokens(
        &stored,
        &target.token_key().unwrap()
    ));
    let restored_auth_lease = test_auth_lease();
    let restored_authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        restored_auth_lease.clone(),
    );

    let token = restored_authority
        .stored_bearer_token(&target)
        .await
        .unwrap()
        .expect("marked token is present");
    assert_eq!(token, "access-token");
    let snapshot = restored_auth_lease.snapshot(&lease_key);
    assert_eq!(
        snapshot.phase,
        Some(meerkat_core::handles::AuthLeasePhase::Valid)
    );
    assert!(snapshot.credential_present);
    assert_eq!(state.token_requests.lock().len(), 1);
}

#[tokio::test]
async fn concurrent_expired_reads_share_one_refresh_transaction() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;

    let mut reads = Vec::new();
    for _ in 0..8 {
        let authority = authority.clone();
        let target = target.clone();
        reads.push(tokio::spawn(async move {
            authority.stored_bearer_token(&target).await
        }));
    }
    for read in reads {
        assert_eq!(
            read.await.unwrap().unwrap().as_deref(),
            Some("access-token")
        );
    }
    let requests = state.token_requests.lock();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request["grant_type"] == "refresh_token")
            .count(),
        1,
        "same-key readers must share one OAuth refresh"
    );
}

#[cfg(feature = "file-lock")]
#[tokio::test]
async fn interactive_login_commit_waits_for_cross_process_refresh_transaction() {
    use meerkat_auth_core::auth_store::{FileLockCoordinator, FileTokenStore};

    let (base, state) = spawn_oauth_fixture().await;
    let temp = tempfile::tempdir().unwrap();
    // One credential root: the coordinators fence the store's writes from
    // their lock directory's parent.
    let lock_dir = temp.path().join("credentials").join("refresh-locks");
    let store: Arc<dyn TokenStore> = Arc::new(FileTokenStore::new(temp.path().join("credentials")));
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let seed = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(
            Arc::clone(&store),
            Arc::new(FileLockCoordinator::new(lock_dir.clone())),
        ),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    seed.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens_under(
        &covering_target(&temp.path().join("credentials"), &target),
        &seed,
        store.as_ref(),
        &target,
        |tokens| {
            tokens.primary_secret = Some("stale-access-token".to_string());
            tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
        },
    )
    .await;

    state.pause_refresh.store(true, Ordering::SeqCst);
    let refresh = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(
            Arc::clone(&store),
            Arc::new(FileLockCoordinator::new(lock_dir.clone())),
        ),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    let refresh_target = target.clone();
    let refresh_task =
        tokio::spawn(async move { refresh.stored_bearer_token(&refresh_target).await });
    state.refresh_started.notified().await;

    let login_lease = test_auth_lease();
    let login = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(
            Arc::clone(&store),
            Arc::new(FileLockCoordinator::new(lock_dir)),
        ),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        login_lease.clone(),
    );
    let login_target = target.clone();
    let mut login_task =
        tokio::spawn(async move { login.interactive_login(&login_target, None).await });
    wait_for_token_grant_count(&state, "authorization_code", 2).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut login_task)
            .await
            .is_err(),
        "login commit must wait behind the refresh mutation lock"
    );

    state.refresh_release.notify_one();
    assert_eq!(
        refresh_task.await.unwrap().unwrap().as_deref(),
        Some("access-token")
    );
    assert_eq!(login_task.await.unwrap().unwrap(), "access-token");

    let key = target.token_key().unwrap();
    let committed = store.load(&key).await.unwrap().unwrap();
    assert_eq!(committed.primary_secret.as_deref(), Some("access-token"));
    assert_eq!(
        durable_marker::marker_relation_for_tokens_and_snapshot(
            &committed,
            &login_lease.snapshot(&target.lease_key().unwrap()),
            &key,
        ),
        durable_marker::AuthLeaseDurableMarkerRelation::Matches
    );
}

#[cfg(feature = "file-lock")]
#[tokio::test]
async fn failed_login_after_paused_refresh_restores_refresh_winner() {
    use meerkat_auth_core::auth_store::{FileLockCoordinator, FileTokenStore};

    let (base, state) = spawn_oauth_fixture().await;
    let temp = tempfile::tempdir().unwrap();
    let lock_dir = temp.path().join("credentials").join("refresh-locks");
    let durable_store: Arc<dyn TokenStore> =
        Arc::new(FileTokenStore::new(temp.path().join("credentials")));
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let seed = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(
            Arc::clone(&durable_store),
            Arc::new(FileLockCoordinator::new(lock_dir.clone())),
        ),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    seed.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens_under(
        &covering_target(&temp.path().join("credentials"), &target),
        &seed,
        durable_store.as_ref(),
        &target,
        |tokens| {
            tokens.primary_secret = Some("stale-access-token".to_string());
            tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
        },
    )
    .await;

    state.pause_refresh.store(true, Ordering::SeqCst);
    let refresh = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(
            Arc::clone(&durable_store),
            Arc::new(FileLockCoordinator::new(lock_dir.clone())),
        ),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    let refresh_target = target.clone();
    let refresh_task =
        tokio::spawn(async move { refresh.stored_bearer_token(&refresh_target).await });
    state.refresh_started.notified().await;

    let failing_store = Arc::new(FailNextSaveDynStore {
        inner: Arc::clone(&durable_store),
        fail_next_save: AtomicBool::new(true),
    });
    let login_lease = test_auth_lease();
    let login = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(
            failing_store.clone(),
            Arc::new(FileLockCoordinator::new(lock_dir)),
        ),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        login_lease.clone(),
    );
    let login_target = target.clone();
    let mut login_task =
        tokio::spawn(async move { login.interactive_login(&login_target, None).await });
    wait_for_token_grant_count(&state, "authorization_code", 2).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut login_task)
            .await
            .is_err(),
        "failed login transaction must still wait behind refresh"
    );

    state.refresh_release.notify_one();
    assert_eq!(
        refresh_task.await.unwrap().unwrap().as_deref(),
        Some("access-token")
    );
    let error = login_task
        .await
        .unwrap()
        .expect_err("injected login commit must fail");
    assert_compensated_save_failure(&error, &target);
    assert!(
        !failing_store.fail_next_save.load(Ordering::SeqCst),
        "the actual injected store failure must have been consumed"
    );

    let key = target.token_key().unwrap();
    let restored = durable_store.load(&key).await.unwrap().unwrap();
    assert_eq!(
        restored.primary_secret.as_deref(),
        Some("access-token"),
        "login rollback must not restore the stale pre-refresh credential"
    );
    assert_eq!(
        durable_marker::marker_relation_for_tokens_and_snapshot(
            &restored,
            &login_lease.snapshot(&target.lease_key().unwrap()),
            &key,
        ),
        durable_marker::AuthLeaseDurableMarkerRelation::Matches
    );
}

#[tokio::test]
async fn refresh_save_failure_restores_previous_token_and_machine_snapshot() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let store = Arc::new(FailNextSaveStore {
        inner: Arc::clone(&inner),
        fail_next_save: AtomicBool::new(false),
    });
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        auth_lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    let previous = republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    store.fail_next_save.store(true, Ordering::SeqCst);

    let error = authority
        .stored_bearer_token(&target)
        .await
        .expect_err("injected refresh commit failure must surface");
    // A local store failure is infrastructure, not an upstream refresh report.
    assert!(
        matches!(error, McpOAuthError::AuthLifecycle { .. }),
        "{error:?}"
    );
    assert!(!error.is_refusal());
    let key = target.token_key().unwrap();
    let restored = inner.load(&key).await.unwrap().unwrap();
    assert_eq!(restored.primary_secret, previous.primary_secret);
    assert_eq!(restored.expires_at, previous.expires_at);
    let snapshot = auth_lease.snapshot(&target.lease_key().unwrap());
    assert_ne!(
        snapshot.phase,
        Some(meerkat_core::handles::AuthLeasePhase::Refreshing),
        "failed persistence must not strand AuthMachine in Refreshing"
    );
    assert_eq!(
        durable_marker::marker_relation_for_tokens_and_snapshot(&restored, &snapshot, &key),
        durable_marker::AuthLeaseDurableMarkerRelation::Matches,
        "compensation must restore token and machine as one lifecycle publication"
    );
}

#[tokio::test]
async fn interactive_relogin_save_failure_restores_previous_token_and_machine_snapshot() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let store = Arc::new(FailNextSaveStore {
        inner: Arc::clone(&inner),
        fail_next_save: AtomicBool::new(false),
    });
    let seed_authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    seed_authority
        .interactive_login(&target, None)
        .await
        .unwrap();
    let previous = republish_stored_tokens(&seed_authority, store.as_ref(), &target, |tokens| {
        tokens.primary_secret = Some("previous-access-token".to_string());
        tokens.refresh_token = Some("previous-refresh-token".to_string());
    })
    .await;
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        auth_lease.clone(),
    );
    store.fail_next_save.store(true, Ordering::SeqCst);

    let error = authority
        .interactive_login(&target, None)
        .await
        .expect_err("injected relogin commit failure must surface");
    assert_compensated_save_failure(&error, &target);
    assert!(
        !store.fail_next_save.load(Ordering::SeqCst),
        "the actual injected store failure must have been consumed"
    );

    let key = target.token_key().unwrap();
    let restored = inner.load(&key).await.unwrap().unwrap();
    assert_eq!(restored.primary_secret, previous.primary_secret);
    assert_eq!(restored.refresh_token, previous.refresh_token);
    assert_eq!(restored.expires_at, previous.expires_at);
    assert_eq!(restored.metadata["client"], previous.metadata["client"]);
    let snapshot = auth_lease.snapshot(&target.lease_key().unwrap());
    assert_eq!(
        durable_marker::marker_relation_for_tokens_and_snapshot(&restored, &snapshot, &key),
        durable_marker::AuthLeaseDurableMarkerRelation::Matches,
        "failed relogin must restore one admitted token/lifecycle publication"
    );
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("previous-access-token"),
        "the previously usable credential must remain usable after rollback"
    );
}

// The shared terminal browser transaction reports the compensated operation
// through AuthLifecycle. Do not accept an arbitrary lifecycle failure: require
// this exact injected store cause and completed compensation, then independently
// inspect the restored durable credential and native lifecycle below.
fn assert_compensated_save_failure(error: &McpOAuthError, target: &McpServerIdentity) {
    let McpOAuthError::AuthLifecycle {
        server_name,
        reason,
    } = error
    else {
        panic!("expected the coordinated login failure classification");
    };
    assert_eq!(server_name, target.server_name());
    assert_eq!(
        reason,
        "TokenStore save failed after OAuth consume: io error: injected save failure; acquired lease rolled back"
    );
}

fn recording_browser(state: Arc<TestState>) -> Arc<dyn TestBrowser> {
    Arc::new(RecordingBrowser {
        state,
        http: Client::builder()
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()
            .unwrap(),
    })
}

#[cfg(feature = "file-lock")]
async fn wait_for_token_grant_count(state: &TestState, grant_type: &str, expected: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let observed = state
                .token_requests
                .lock()
                .iter()
                .filter(|request| request["grant_type"] == grant_type)
                .count();
            if observed >= expected {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("expected OAuth token request was not observed");
}

async fn republish_stored_tokens(
    authority: &FixtureAuthority,
    store: &dyn TokenStore,
    target: &McpServerIdentity,
    mutate: impl FnOnce(&mut PersistedTokens),
) -> PersistedTokens {
    republish_stored_tokens_under(
        &meerkat_core::AdmissionGuard::none(),
        authority,
        store,
        target,
        mutate,
    )
    .await
}

/// [`republish_stored_tokens`] for a persisted store: the seeding write
/// takes `fence`, a guard over the target's credential fence.
async fn republish_stored_tokens_under(
    fence: &meerkat_core::AdmissionGuard,
    authority: &FixtureAuthority,
    store: &dyn TokenStore,
    target: &McpServerIdentity,
    mutate: impl FnOnce(&mut PersistedTokens),
) -> PersistedTokens {
    let key = target.token_key().unwrap();
    let mut tokens = store.load(&key).await.unwrap().unwrap();
    mutate(&mut tokens);
    let published = authority
        .publish_login_tokens_via_lease(target, &key, &tokens)
        .unwrap();
    store.save(fence, &key, &published).await.unwrap();
    published
}

/// A guard over the credential fence of `target`'s realm under `root`.
fn covering_target(
    root: &std::path::Path,
    target: &McpServerIdentity,
) -> Arc<meerkat_core::AdmissionGuard> {
    let key = target.token_key().unwrap();
    meerkat_core::AdmissionGuard::try_acquire(vec![
        meerkat_core::AdmissionFence::credentials(root, key.realm()).unwrap(),
    ])
    .unwrap()
}

async fn assert_login_fails_closed(
    state: Arc<TestState>,
    store: Arc<EphemeralTokenStore>,
    target: &McpServerIdentity,
    result: Result<String, McpOAuthError>,
    expected_reason: &str,
) {
    let err = result.expect_err("login should fail");
    assert!(
        err.to_string().contains(expected_reason),
        "expected {expected_reason:?} in error, got {err}"
    );
    assert!(
        store
            .load(&target.token_key().unwrap())
            .await
            .unwrap()
            .is_none(),
        "failed login must not persist MCP OAuth tokens"
    );
    assert!(
        state.token_requests.lock().len() <= 1,
        "failed login should not retry token exchange unexpectedly"
    );
}

#[tokio::test]
async fn interactive_login_discovers_registers_exchanges_and_stores_token() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let token = authority
        .interactive_login(
            &target,
            Some(r#"Bearer resource_metadata="/.well-known/oauth-protected-resource/mcp""#),
        )
        .await
        .expect("login succeeds");
    assert_eq!(token, "access-token");
    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.auth_mode, PersistedAuthMode::McpOauth);
    assert_eq!(stored.primary_secret.as_deref(), Some("access-token"));
    assert_eq!(stored.account_id.as_deref(), Some("fixture-account-42"));
    assert_eq!(stored.scopes, vec!["mcp.read".to_owned()]);
    assert_eq!(stored.metadata["client"]["client_id"], "client-123");
    assert!(
        stored.metadata["client"].get("client_secret").is_none(),
        "MCP DCR requests a public PKCE client and must not persist a DCR secret"
    );
    assert_eq!(
        stored.metadata["client"]["token_endpoint_auth_method"],
        "none"
    );
    assert_eq!(
        stored.metadata["discovery"]["resource"],
        format!("{base}/mcp")
    );

    let opened_url = state.opened_url.lock().clone().unwrap();
    assert!(
        opened_url.contains("resource="),
        "authorize URL should carry an OAuth resource indicator"
    );
    assert!(
        opened_url.contains("scope=mcp.read"),
        "MCP OAuth requests the explicit host-declared scope"
    );
    let registration = state.registration_requests.lock();
    assert_eq!(
        registration[0]["token_endpoint_auth_method"], "none",
        "DCR should explicitly request a public token endpoint auth method"
    );
    let token_requests = state.token_requests.lock();
    assert_eq!(
        token_requests[0]["resource"],
        format!("{base}/mcp"),
        "authorization-code exchange should carry the MCP resource indicator"
    );
    assert!(
        token_requests[0].get("client_secret").is_none(),
        "public-client token exchange must not send a DCR secret"
    );
    assert!(
        token_requests[0].get("scope").is_none(),
        "authorization-code exchange should not request every advertised supported scope"
    );
}

#[tokio::test]
async fn interactive_login_uses_well_known_fallback_without_challenge_header() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let token = authority
        .interactive_login(&target, None)
        .await
        .expect("well-known discovery fallback should login");

    assert_eq!(token, "access-token");
    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.metadata["discovery"]["resource_metadata_url"],
        format!("{base}/.well-known/oauth-protected-resource/mcp")
    );
}

#[tokio::test]
async fn stored_token_refresh_uses_resource_and_invalid_grant_requires_reauth() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let auth_lease = test_auth_lease();
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), auth_lease.clone());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    authority
        .interactive_login(&target, None)
        .await
        .expect("initial login succeeds");
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    *state.token_fails.lock() = true;

    let error = authority
        .stored_bearer_token(&target)
        .await
        .expect_err("invalid refresh grant should require reauth");

    assert!(matches!(error, McpOAuthError::ReauthRequired { .. }));
    assert_eq!(
        auth_lease.snapshot(&target.lease_key().unwrap()).phase,
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "invalid_grant must close Refreshing through AuthRefreshFailed"
    );
    assert!(
        store
            .load(&target.token_key().unwrap())
            .await
            .unwrap()
            .is_none(),
        "permanently rejected credentials must remain dead across processes"
    );
    let requests_before_restart = {
        let token_requests = state.token_requests.lock();
        assert_eq!(
            token_requests.last().unwrap()["grant_type"],
            "refresh_token"
        );
        assert_eq!(
            token_requests.last().unwrap()["resource"],
            format!("{base}/mcp"),
            "refresh exchange should carry the MCP resource indicator"
        );
        token_requests.len()
    };
    let restarted = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    assert!(
        restarted
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        state.token_requests.lock().len(),
        requests_before_restart,
        "a restarted authority must not retry a durably cleared permanent credential"
    );
}

#[tokio::test]
async fn permanent_refresh_clear_failure_is_typed_and_closes_machine() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let store = Arc::new(FailClearStore {
        inner: Arc::clone(&inner),
    });
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        auth_lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    *state.token_fails.lock() = true;

    let error = authority
        .stored_bearer_token(&target)
        .await
        .expect_err("durable clear failure must surface");
    assert!(matches!(&error, McpOAuthError::TokenStore(_)));
    assert!(error.to_string().contains("injected clear failure"));
    assert_eq!(
        auth_lease.snapshot(&target.lease_key().unwrap()).phase,
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
        "even a failed durable clear must close the begun refresh"
    );
    assert!(
        inner
            .load(&target.token_key().unwrap())
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn durable_clear_crash_point_reconciles_stranded_refreshing_lifecycle() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(state),
        Client::new(),
        auth_lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    let lease_key = target.lease_key().unwrap();
    auth_lease
        .observe_credential_freshness(
            &lease_key,
            u64::try_from(Utc::now().timestamp())
                .expect("fixture timestamp is after the Unix epoch"),
            AUTH_LEASE_TTL_REFRESH_WINDOW_SECS,
        )
        .unwrap();
    auth_lease.begin_refresh(&lease_key).unwrap();
    store
        .clear(
            &meerkat_core::AdmissionGuard::none(),
            &target.token_key().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        auth_lease.snapshot(&lease_key).phase,
        Some(meerkat_core::handles::AuthLeasePhase::Refreshing)
    );

    assert!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .is_none()
    );
    let reconciled = auth_lease.snapshot(&lease_key);
    assert!(
        reconciled.phase.is_none(),
        "released lifecycle projects no active phase"
    );
    assert!(!reconciled.credential_present);
}

#[tokio::test]
async fn transient_refresh_failure_closes_machine_back_to_expiring() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        auth_lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    *state.token_transiently_fails.lock() = true;

    let error = authority
        .stored_bearer_token(&target)
        .await
        .expect_err("transient refresh failure must surface");
    assert!(matches!(error, McpOAuthError::RefreshFailed { .. }));
    assert_eq!(
        auth_lease.snapshot(&target.lease_key().unwrap()).phase,
        Some(meerkat_core::handles::AuthLeasePhase::Expiring),
        "transient boundary evidence must close Refreshing through AuthRefreshFailed"
    );
}

/// A refresh refused with a body that echoes secrets (the grant itself and a
/// canary, including inside a malformed `error` code) yields a typed
/// `RefreshFailed` whose text and Debug never carry that body. That text is
/// what becomes the agent-visible MCP connection failure and its notice.
#[tokio::test]
async fn refused_refresh_never_renders_the_token_endpoint_body() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    *state.token_refresh_echoes_secrets.lock() = true;

    let error = authority
        .stored_bearer_token(&target)
        .await
        .expect_err("a refused refresh must surface");
    // Positive control: the endpoint really answered with the secrets.
    let responses = state.token_error_responses.lock().clone();
    let echoed = responses.last().expect("the refresh reached the endpoint");
    assert_eq!(
        echoed["body"]["error_description"],
        REFRESH_ERROR_BODY_CANARY
    );
    assert_eq!(echoed["body"]["echoed_grant"], "refresh-token");

    assert!(
        matches!(error, McpOAuthError::RefreshFailed { .. }),
        "{error}"
    );
    let rendered = format!("{error} {error:?}");
    for secret in [REFRESH_ERROR_BODY_CANARY, "refresh-token", "echoed_grant"] {
        assert!(
            !rendered.contains(secret),
            "refresh failure text carries `{secret}`: {rendered}"
        );
    }
    assert!(rendered.contains("status=500"), "{rendered}");
}

#[tokio::test]
async fn stored_token_metadata_must_match_requested_target() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let original = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let other = McpServerIdentity::from_server_config("glean", format!("{base}/other-mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    authority
        .interactive_login(&original, None)
        .await
        .expect("initial login succeeds");
    let stored = store
        .load(&original.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    store
        .save(
            &meerkat_core::AdmissionGuard::none(),
            &other.token_key().unwrap(),
            &stored,
        )
        .await
        .unwrap();

    let error = authority
        .stored_bearer_token(&other)
        .await
        .expect_err("mismatched stored metadata should not be trusted");

    assert!(matches!(error, McpOAuthError::ReauthRequired { .. }));
}

#[tokio::test]
async fn interactive_login_missing_dcr_fails_closed() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.include_registration_endpoint.lock() = false;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "registration_endpoint",
    )
    .await;
    assert!(
        state.opened_url.lock().is_none(),
        "browser should not open when discovery cannot find DCR"
    );
}

#[tokio::test]
async fn interactive_login_missing_dcr_auth_method_fails_closed() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.omit_token_endpoint_auth_method.lock() = true;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "token_endpoint_auth_method missing",
    )
    .await;
    assert!(
        state.opened_url.lock().is_none(),
        "browser should not open when DCR does not explicitly confirm public-client auth"
    );
}

#[tokio::test]
async fn interactive_login_rejects_mismatched_protected_resource_metadata() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.resource_override.lock() = Some(format!("{base}/other-mcp"));
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "does not match MCP server",
    )
    .await;
    assert!(
        state.opened_url.lock().is_none(),
        "browser should not open when protected resource metadata is mismatched"
    );
}

#[tokio::test]
async fn interactive_login_rejects_relative_protected_resource_metadata() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.resource_override.lock() = Some("/mcp".to_string());
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "does not match MCP server",
    )
    .await;
}

#[tokio::test]
async fn interactive_login_rejects_remote_http_protected_resource() {
    let (_base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", "http://mcp.example.test/mcp")
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "MCP protected resource must use https",
    )
    .await;
    assert!(
        state.opened_url.lock().is_none(),
        "browser should not open for remote HTTP protected resources"
    );
}

#[tokio::test]
async fn interactive_login_rejects_mismatched_authorization_server_issuer() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.issuer_override.lock() = Some("https://issuer.example.invalid".to_string());
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "does not match discovered issuer",
    )
    .await;
    assert!(
        state.opened_url.lock().is_none(),
        "browser should not open when authorization-server metadata is mismatched"
    );
}

#[tokio::test]
async fn interactive_login_rejects_issuer_without_exact_codepoint_match() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.issuer_override.lock() = Some(format!("{base}/"));
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "does not match discovered issuer",
    )
    .await;
}

#[tokio::test]
async fn interactive_login_token_exchange_failure_fails_closed() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_fails.lock() = true;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    let error = result
        .as_ref()
        .expect_err("the real token endpoint rejected the code");
    assert!(matches!(
        error,
        McpOAuthError::TokenExchangeFailed { server_name, reason }
            if server_name == target.server_name()
                && reason == "authorization-code exchange failed"
    ));
    let display = error.to_string();
    let debug = format!("{error:?}");
    for private_detail in [TOKEN_EXCHANGE_ERROR_CANARY, "invalid_grant", "fixture-code"] {
        assert!(!display.contains(private_detail));
        assert!(!debug.contains(private_detail));
    }
    // These are observations from the actual /token handler, not a mock error
    // supplied to the caller. Keep endpoint failure distinct from any earlier
    // discovery, account-verification, callback or persistence refusal.
    {
        let requests = state.token_requests.lock();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["grant_type"], "authorization_code");
        assert_eq!(requests[0]["code"], "fixture-code");
        let responses = state.token_error_responses.lock();
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0]["status"], StatusCode::BAD_REQUEST.as_u16());
        assert_eq!(responses[0]["body"]["error"], "invalid_grant");
        assert_eq!(
            responses[0]["body"]["error_description"],
            TOKEN_EXCHANGE_ERROR_CANARY
        );
    }
    assert_login_fails_closed(
        Arc::clone(&state),
        store,
        &target,
        result,
        "authorization-code exchange failed",
    )
    .await;
}

#[tokio::test]
async fn interactive_login_state_mismatch_fails_closed() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.authorize_outcome.lock() = AuthorizeOutcome::StateMismatch;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(Arc::clone(&state), store, &target, result, "state mismatch").await;
}

#[tokio::test]
async fn interactive_login_denied_auth_fails_closed() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.authorize_outcome.lock() = AuthorizeOutcome::Denied;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser = recording_browser(Arc::clone(&state));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;

    assert_login_fails_closed(Arc::clone(&state), store, &target, result, "user denied").await;
}

#[tokio::test]
async fn interactive_login_timeout_fails_closed() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.authorize_outcome.lock() = AuthorizeOutcome::NoCallback;
    let store = Arc::new(EphemeralTokenStore::new());
    let browser: Arc<dyn TestBrowser> = Arc::new(NoCallbackBrowser {
        state: Arc::clone(&state),
    });
    assert_eq!(MCP_INTERACTIVE_LOGIN_TIMEOUT, Duration::from_mins(5));
    let authority =
        FixtureAuthority::with_test_http(store.clone(), browser, Client::new(), test_auth_lease());
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();

    let result = authority.interactive_login(&target, None).await;
    tokio::time::resume();

    assert_login_fails_closed(Arc::clone(&state), store, &target, result, "timeout").await;
    assert!(
        state.opened_url.lock().is_some(),
        "timeout test should still reach the browser-open boundary"
    );
}
struct NeverOpenBrowser;
#[async_trait]
impl TestBrowser for NeverOpenBrowser {
    async fn open(&self, _url: &str) -> Result<(), McpOAuthError> {
        panic!("missing strategy must fail before browser work")
    }
}

#[tokio::test]
async fn absent_account_strategy_refuses_before_discovery_or_browser() {
    let store = Arc::new(EphemeralTokenStore::new());
    let owner = test_auth_lease();
    let authority = McpOAuthAuthority::new(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        owner.generated,
    );
    let target = McpServerIdentity::from_server_config("untrusted-label", "not-even-a-url")
        .with_expected_account("fixture-account-42")
        .unwrap();
    assert!(matches!(
        host_login(&authority, &NeverOpenBrowser, &target, None).await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::VerificationUnavailable
        ))
    ));
    assert!(store.list().await.unwrap().is_empty());
}

struct MismatchedAccountStrategy {
    missing_scopes: bool,
}
#[async_trait]
impl McpOAuthAccountStrategy for MismatchedAccountStrategy {
    fn descriptor(
        &self,
        target: &McpServerIdentity,
        context: &McpOAuthCeremonyContext<'_>,
    ) -> Result<ConnectorOAuthDescriptor, ConnectorOAuthRefusal> {
        FixtureAccountStrategy.descriptor(target, context)
    }
    async fn observe_account(
        &self,
        descriptor: &ConnectorOAuthDescriptor,
        tokens: &OAuthTokenResult,
    ) -> Result<ConnectorAccountObservation, ConnectorOAuthRefusal> {
        let mut actual = FixtureAccountStrategy
            .observe_account(descriptor, tokens)
            .await?;
        if self.missing_scopes {
            actual.granted_scopes.clear();
        } else {
            actual.account = "different-actual-account".into();
        }
        Ok(actual)
    }
}

#[tokio::test]
async fn actual_mcp_exchange_refuses_crossed_account_and_scope_downgrade_and_retires_owner() {
    for missing_scopes in [false, true] {
        let (base, state) = spawn_oauth_fixture().await;
        let store = Arc::new(EphemeralTokenStore::new());
        let mut authority = FixtureAuthority::with_test_http(
            store.clone(),
            recording_browser(state.clone()),
            Client::new(),
            test_auth_lease(),
        );
        let owner = authority.flows.clone();
        authority.native = authority
            .native
            .with_interactive_strategy(
                owner.clone(),
                Arc::new(MismatchedAccountStrategy { missing_scopes }),
            )
            .unwrap();
        let target =
            McpServerIdentity::from_server_config("label-is-not-an-account", format!("{base}/mcp"))
                .with_expected_account("fixture-account-42")
                .unwrap();
        let expected = if missing_scopes {
            ConnectorOAuthRefusal::MissingScopes
        } else {
            ConnectorOAuthRefusal::AccountMismatch
        };
        assert!(
            matches!(authority.interactive_login(&target, None).await, Err(McpOAuthError::Verification(error)) if error == expected)
        );
        assert!(
            store
                .load(&target.token_key().unwrap())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            state.token_requests.lock().len(),
            1,
            "the native HTTP exchange must actually be reached"
        );
        let opened = state.opened_url.lock().clone().unwrap();
        let url = reqwest::Url::parse(&opened).unwrap();
        let flow_state = url
            .query_pairs()
            .find(|(name, _)| name == "state")
            .unwrap()
            .1
            .into_owned();
        let redirect = state.redirect_uri.lock().clone().unwrap();
        let descriptor = FixtureAccountStrategy
            .descriptor(
                &target,
                &McpOAuthCeremonyContext {
                    issuer: &base,
                    client: "client-123",
                    resource: target.server_url(),
                    redirect_uri: &redirect,
                    account: &meerkat_auth_core::connector_oauth::AccountSelection::Known(
                        "fixture-account-42".into(),
                    ),
                },
            )
            .unwrap();
        assert!(
            owner
                .verify(
                    &flow_state,
                    &target.auth_binding_ref().unwrap().into(),
                    descriptor,
                    &redirect
                )
                .is_err(),
            "rejected completion must retire its canonical attempt"
        );
    }
}

#[tokio::test]
async fn oauth_expiry_cancelling_actual_mcp_login_erases_persisted_attempt_without_tokens() {
    use meerkat_auth_core::oauth_flow::OAuthFlowRegistrySnapshot;
    use meerkat_runtime::store::{RuntimeStore, memory::InMemoryRuntimeStore};

    // Exercise host cancellation (`login_cancel` from the host's drop guard)
    // while the callback wait is still pending. This browser reports the URL
    // only to the driver.
    struct PendingBrowser(tokio::sync::mpsc::UnboundedSender<String>);
    #[async_trait]
    impl TestBrowser for PendingBrowser {
        async fn open(&self, url: &str) -> Result<(), McpOAuthError> {
            self.0.send(url.to_owned()).unwrap();
            Ok(())
        }
    }

    let (base, state) = spawn_oauth_fixture().await;
    let tokens = Arc::new(EphemeralTokenStore::new());
    // SQLite erasure/reopen is covered in the runtime owner tests. Here the
    // injected store makes persisted-row observation independent of the owner.
    let runtime_store: Arc<dyn RuntimeStore> = Arc::new(InMemoryRuntimeStore::new());
    let auth = test_auth_lease();
    let flows = Arc::new(
        RuntimeOAuthFlowHandle::new_with_persistent_store_and_auth_lease(
            Duration::from_millis(500),
            auth.lifecycle,
            &runtime_store,
        ),
    );
    let (opened, mut launches) = tokio::sync::mpsc::unbounded_channel();
    let native = McpOAuthAuthority::with_http(
        ProviderAuthPersistence::new(tokens.clone(), Arc::new(InMemoryCoordinator::new())),
        Client::new(),
        auth.generated,
    )
    .with_interactive_strategy(flows, Arc::new(FixtureAccountStrategy))
    .unwrap();
    let browser = PendingBrowser(opened);
    let target = McpServerIdentity::from_server_config("expiry-cancel", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let login_target = target.clone();
    let login =
        tokio::spawn(async move { host_login(&native, &browser, &login_target, None).await });
    let _opened = tokio::time::timeout(Duration::from_secs(5), launches.recv())
        .await
        .unwrap()
        .unwrap();
    let pending: OAuthFlowRegistrySnapshot = serde_json::from_slice(
        &runtime_store
            .load_auth_oauth_flow_snapshot()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(pending.browser.len(), 1);
    assert!(pending.device.is_empty());
    tokio::time::sleep(Duration::from_millis(550)).await;
    assert!(
        !login.is_finished(),
        "the real callback wait must still be pending"
    );
    login.abort();
    assert!(login.await.unwrap_err().is_cancelled());

    // Read storage directly before any verify/reopen could perform cleanup.
    let retired: OAuthFlowRegistrySnapshot = serde_json::from_slice(
        &runtime_store
            .load_auth_oauth_flow_snapshot()
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert!(
        retired.browser.is_empty(),
        "cancellation after expiry must erase the persisted private attempt"
    );
    assert!(retired.device.is_empty());
    assert!(
        tokens
            .load(&target.token_key().unwrap())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        state.token_requests.lock().is_empty(),
        "cancelled login must not reach code exchange"
    );
}

#[test]
fn selected_account_partitions_token_and_lifecycle_identity_without_debug_disclosure() {
    let legacy = McpServerIdentity::from_server_config("same-server", "https://example.test/mcp");
    let a = legacy
        .clone()
        .with_expected_account("subject-a-private")
        .unwrap();
    let a_again = legacy
        .clone()
        .with_expected_account("subject-a-private")
        .unwrap();
    let b = legacy
        .clone()
        .with_expected_account("subject-b-private")
        .unwrap();
    assert_eq!(a, a_again);
    assert_eq!(a.token_key().unwrap(), a_again.token_key().unwrap());
    assert_eq!(a.lease_key().unwrap(), a_again.lease_key().unwrap());
    assert_ne!(a.token_key().unwrap(), b.token_key().unwrap());
    assert_ne!(a.lease_key().unwrap(), b.lease_key().unwrap());
    assert_ne!(a.auth_binding_ref().unwrap(), b.auth_binding_ref().unwrap());
    assert_ne!(a.token_key().unwrap(), legacy.token_key().unwrap());
    assert_ne!(a.lease_key().unwrap(), legacy.lease_key().unwrap());
    assert_eq!(legacy.expected_account(), None);
    assert_eq!(a.expected_account(), Some("subject-a-private"));
    let diagnostic = format!("{a:?} {a:#?} {:?}", a.token_key().unwrap());
    assert!(!diagnostic.contains("subject-a-private"));
    assert!(!diagnostic.contains("subject-b-private"));
    assert!(diagnostic.contains("account_selection"));
    assert!(diagnostic.contains("known"));
}

#[test]
fn selected_account_validation_rejects_empty_and_control_values_without_normalizing_subject() {
    for account in ["", "  ", "subject\nother", "subject\0other"] {
        let result = McpServerIdentity::from_server_config("server", "https://example.test/mcp")
            .with_expected_account(account);
        assert!(matches!(
            result,
            Err(McpOAuthError::InvalidAccountSelection)
        ));
    }
    assert!(matches!(
        McpServerIdentity::from_server_config("server", "https://example.test/mcp")
            .with_expected_account("x".repeat(4097)),
        Err(McpOAuthError::InvalidAccountSelection)
    ));
    let padded = McpServerIdentity::from_server_config("server", "https://example.test/mcp")
        .with_expected_account(" subject ")
        .unwrap();
    let plain = McpServerIdentity::from_server_config("server", "https://example.test/mcp")
        .with_expected_account("subject")
        .unwrap();
    assert_eq!(padded.expected_account(), Some(" subject "));
    assert_ne!(padded.token_key().unwrap(), plain.token_key().unwrap());
}

#[tokio::test]
async fn missing_explicit_account_refuses_before_discovery_browser_or_stored_use() {
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        Arc::new(NeverOpenBrowser),
        Client::new(),
        test_auth_lease(),
    );
    // Deliberately unselected. The unusable URL discriminates local selection
    // refusal from reaching discovery; the browser panics if it is entered.
    let target = McpServerIdentity::from_server_config("fixture-account-42", "not-even-a-url");
    assert!(matches!(
        authority.interactive_login(&target, None).await,
        Err(McpOAuthError::AccountSelectionRequired)
    ));
    assert!(matches!(
        authority.stored_bearer_token(&target).await,
        Err(McpOAuthError::AccountSelectionRequired)
    ));
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn descriptor_account_must_match_explicit_target_before_browser_or_exchange() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        Arc::new(NeverOpenBrowser),
        Client::new(),
        test_auth_lease(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("different-selected-account")
        .unwrap();
    assert!(matches!(
        authority.interactive_login(&target, None).await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::AccountMismatch
        ))
    ));
    assert_eq!(
        state.registration_requests.lock().len(),
        1,
        "the provider-derived descriptor must actually have been reached"
    );
    assert!(state.token_requests.lock().is_empty());
    assert!(state.opened_url.lock().is_none());
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn selected_account_never_falls_back_to_admissible_legacy_credentials() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(state.clone()),
        Client::new(),
        test_auth_lease(),
    );
    let selected = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&selected, None).await.unwrap();
    let selected_key = selected.token_key().unwrap();
    let tokens = store.load(&selected_key).await.unwrap().unwrap();
    // Preserve an intentionally unselected old identity, with a valid native
    // lifecycle marker for its own key. This is a positive legacy-use control.
    let legacy = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"));
    let legacy_key = legacy.token_key().unwrap();
    let legacy_tokens = authority
        .publish_login_tokens_via_lease(&legacy, &legacy_key, &tokens)
        .unwrap();
    store
        .save(
            &meerkat_core::AdmissionGuard::none(),
            &legacy_key,
            &legacy_tokens,
        )
        .await
        .unwrap();
    store
        .clear(&meerkat_core::AdmissionGuard::none(), &selected_key)
        .await
        .unwrap();
    let legacy_only = McpOAuthAuthority::new(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        authority.auth_lease.clone(),
    );
    assert_eq!(
        legacy_only
            .stored_bearer_token(&legacy)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
    assert_eq!(
        authority.stored_bearer_token(&selected).await.unwrap(),
        None
    );
    assert!(matches!(
        authority.stored_bearer_token(&legacy).await,
        Err(McpOAuthError::AccountSelectionRequired)
    ));
    assert_eq!(store.load(&legacy_key).await.unwrap(), Some(legacy_tokens));
    assert_eq!(
        state.token_requests.lock().len(),
        1,
        "missing selected credentials must not refresh or reopen the browser"
    );
}

#[tokio::test]
async fn selected_account_refuses_wrong_or_missing_persisted_subject_without_mutation() {
    for account in [None, Some("different-account")] {
        for expired in [false, true] {
            let (base, state) = spawn_oauth_fixture().await;
            let store = Arc::new(EphemeralTokenStore::new());
            let owner = test_auth_lease();
            let authority = FixtureAuthority::with_test_http(
                store.clone(),
                recording_browser(state.clone()),
                Client::new(),
                owner.clone(),
            );
            let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
                .with_expected_account("fixture-account-42")
                .unwrap();
            authority.interactive_login(&target, None).await.unwrap();
            let rejected = republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
                tokens.account_id = account.map(str::to_owned);
                if expired {
                    tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
                }
            })
            .await;
            let key = target.token_key().unwrap();
            assert!(
                durable_marker::marker_payload_valid_for_tokens(&rejected, &key),
                "the negative must reach subject admission, not invalid-marker refusal"
            );
            let phase = owner.snapshot(&target.lease_key().unwrap()).phase;
            assert!(matches!(
                authority.stored_bearer_token(&target).await,
                Err(McpOAuthError::Verification(
                    ConnectorOAuthRefusal::AccountMismatch
                ))
            ));
            assert_eq!(owner.snapshot(&target.lease_key().unwrap()).phase, phase);
            assert_eq!(store.load(&key).await.unwrap(), Some(rejected));
            assert_eq!(
                state.token_requests.lock().len(),
                1,
                "subject mismatch must not refresh or revoke another account"
            );
        }
    }
}

// An adversarial durable-store change precisely at the second native load.
// The same fixture covers rehydration and reload under the real coordinator.
struct ReplaceOnSecondLoadStore {
    inner: Arc<EphemeralTokenStore>,
    loads: std::sync::atomic::AtomicUsize,
    replacement: Mutex<Option<(TokenKey, PersistedTokens)>>,
}
#[async_trait]
impl TokenStore for ReplaceOnSecondLoadStore {
    async fn load(
        &self,
        key: &TokenKey,
    ) -> Result<Option<PersistedTokens>, meerkat_auth_core::auth_store::TokenStoreError> {
        let replacement = if self.loads.fetch_add(1, Ordering::SeqCst) == 1 {
            self.replacement.lock().take()
        } else {
            None
        };
        if let Some((expected, tokens)) = replacement {
            assert_eq!(
                key, &expected,
                "replacement must meet the exact selected key"
            );
            self.inner
                .save(&meerkat_core::AdmissionGuard::none(), key, &tokens)
                .await?;
        }
        self.inner.load(key).await
    }
    async fn save(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
        tokens: &PersistedTokens,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.save(fence, key, tokens).await
    }
    async fn clear(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.clear(fence, key).await
    }
    async fn list(&self) -> Result<Vec<TokenKey>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.list().await
    }
    fn backend_name(&self) -> &'static str {
        "replace-on-second-load"
    }
}

#[tokio::test]
async fn selected_subject_is_rechecked_after_rehydrate_and_inside_refresh_coordinator() {
    for reopened in [false, true] {
        let (base, state) = spawn_oauth_fixture().await;
        let store = Arc::new(ReplaceOnSecondLoadStore {
            inner: Arc::new(EphemeralTokenStore::new()),
            loads: std::sync::atomic::AtomicUsize::new(0),
            replacement: Mutex::new(None),
        });
        let authority = FixtureAuthority::with_fixture_http(
            ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
            recording_browser(state.clone()),
            Client::new(),
            test_auth_lease(),
        );
        let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
            .with_expected_account("fixture-account-42")
            .unwrap();
        authority.interactive_login(&target, None).await.unwrap();
        let mut replacement =
            republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
                if !reopened {
                    tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
                }
            })
            .await;
        replacement.account_id = Some("other-account-at-reload".into());
        let key = target.token_key().unwrap();
        assert!(durable_marker::marker_payload_valid_for_tokens(
            &replacement,
            &key
        ));
        let reader = if reopened {
            FixtureAuthority::with_fixture_http(
                ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
                Arc::new(NeverOpenBrowser),
                Client::new(),
                test_auth_lease(),
            )
        } else {
            authority
        };
        *store.replacement.lock() = Some((key.clone(), replacement.clone()));
        store.loads.store(0, Ordering::SeqCst);
        let result = reader.stored_bearer_token(&target).await;
        assert!(
            matches!(
                result,
                Err(McpOAuthError::Verification(
                    ConnectorOAuthRefusal::AccountMismatch
                ))
            ),
            "both native reload boundaries must retain typed account refusal"
        );
        assert_eq!(
            store.loads.load(Ordering::SeqCst),
            2,
            "the test must reach exactly the intended native reload"
        );
        assert!(store.replacement.lock().is_none());
        assert_eq!(store.inner.load(&key).await.unwrap(), Some(replacement));
        assert_eq!(
            state.token_requests.lock().len(),
            1,
            "reload mismatch must refuse before refresh HTTP effects"
        );
    }
}

struct SubstituteRefreshResultCoordinator {
    inner: InMemoryCoordinator,
    substitute: AtomicBool,
}
#[async_trait]
impl meerkat_auth_core::auth_store::RefreshCoordinator for SubstituteRefreshResultCoordinator {
    async fn with_exclusive_mutation(
        &self,
        key: TokenKey,
        mutation_fn: meerkat_auth_core::auth_store::CredentialMutationFn,
    ) -> Result<
        meerkat_auth_core::auth_store::CredentialMutationOutcome,
        meerkat_auth_core::auth_store::CredentialMutationError,
    > {
        self.inner.with_exclusive_mutation(key, mutation_fn).await
    }
    async fn with_refresh(
        &self,
        key: TokenKey,
        refresh_fn: meerkat_auth_core::auth_store::RefreshFn,
    ) -> Result<PersistedTokens, meerkat_auth_core::auth_store::RefreshError> {
        let mut returned = self.inner.with_refresh(key, refresh_fn).await?;
        if self.substitute.swap(false, Ordering::SeqCst) {
            // Simulate an incorrectly coalesced return value after the real
            // native refresh committed. The durable correct row is untouched.
            returned.account_id = Some("other-coordinator-waiter".into());
        }
        Ok(returned)
    }
}

#[tokio::test]
async fn selected_subject_is_checked_on_exact_coordinator_return_without_revoking_committed_row() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let coordinator = Arc::new(SubstituteRefreshResultCoordinator {
        inner: InMemoryCoordinator::new(),
        substitute: AtomicBool::new(false),
    });
    let owner = test_auth_lease();
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), coordinator.clone()),
        recording_browser(state.clone()),
        Client::new(),
        owner.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    coordinator.substitute.store(true, Ordering::SeqCst);
    assert!(matches!(
        authority.stored_bearer_token(&target).await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::AccountMismatch
        ))
    ));
    assert!(
        !coordinator.substitute.load(Ordering::SeqCst),
        "the substituted coordinator result must actually have been returned"
    );
    assert_eq!(
        state.token_requests.lock().len(),
        2,
        "login and the real successful refresh must both occur"
    );
    let committed = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(committed.account_id.as_deref(), Some("fixture-account-42"));
    assert_eq!(
        owner.snapshot(&target.lease_key().unwrap()).phase,
        Some(meerkat_core::handles::AuthLeasePhase::Valid)
    );
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
    assert_eq!(
        state.token_requests.lock().len(),
        2,
        "refusing one wrong return value must not revoke or refresh the correct row"
    );
}

// --- Host start/complete split -------------------------------------------

/// A host-chosen loopback redirect. The split never binds it: the host owns
/// the listener, so these tests deliver the callback directly.
const SPLIT_REDIRECT: &str = "http://127.0.0.1:9/mcp/oauth/callback";

fn split_authority(state: &Arc<TestState>, store: Arc<EphemeralTokenStore>) -> FixtureAuthority {
    FixtureAuthority::with_test_http(
        store,
        recording_browser(Arc::clone(state)),
        no_redirect_client(),
        test_auth_lease(),
    )
}

fn split_target(base: &str, name: &str) -> McpServerIdentity {
    McpServerIdentity::from_server_config(name, format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap()
}

fn split_callback(start: &McpOAuthLoginStart, state: &str) -> McpOAuthCallback {
    McpOAuthCallback {
        redirect_uri: start.redirect_uri.clone(),
        state: state.to_owned(),
        code: "fixture-code".to_owned(),
    }
}

#[tokio::test]
async fn split_start_is_host_only_and_completion_summary_is_secret_free() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "split-success");

    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .expect("admission succeeds");
    assert_eq!(start.target, target);
    assert_eq!(start.redirect_uri, SPLIT_REDIRECT);
    assert!(
        start
            .authorize_url
            .starts_with(&format!("{base}/authorize?"))
    );
    assert!(
        start
            .authorize_url
            .contains(&format!("state={}", start.state))
    );
    assert!(start.authorize_url.contains("code_challenge_method=S256"));
    assert!(
        state.token_requests.lock().is_empty(),
        "start performs no token request"
    );
    assert!(
        store.list().await.unwrap().is_empty(),
        "start persists no credential"
    );

    let start_debug = format!("{start:?}");
    assert!(
        !start_debug.contains(&start.state),
        "Debug must redact state"
    );
    assert!(
        !start_debug.contains("code_challenge"),
        "Debug must redact the authorize URL"
    );
    let callback = split_callback(&start, &start.state);
    let callback_debug = format!("{callback:?}");
    assert!(!callback_debug.contains(&start.state));
    assert!(!callback_debug.contains("fixture-code"));

    let complete = authority
        .login_complete(&target, callback)
        .await
        .expect("completion succeeds");
    assert_eq!(complete.target, target);
    assert_eq!(complete.account_id.as_deref(), Some("fixture-account-42"));
    assert!(complete.has_refresh_token);
    assert_eq!(complete.scopes, vec!["mcp.read".to_owned()]);
    assert!(complete.expires_at.is_some());
    let complete_debug = format!("{complete:?}");
    for secret in [
        "access-token",
        "refresh-token",
        "fixture-code",
        start.state.as_str(),
    ] {
        assert!(
            !complete_debug.contains(secret),
            "completion summary leaked {secret:?}"
        );
    }

    let token_requests = state.token_requests.lock().clone();
    assert_eq!(token_requests.len(), 1);
    assert_eq!(token_requests[0]["grant_type"], "authorization_code");
    assert_eq!(token_requests[0]["redirect_uri"], SPLIT_REDIRECT);
    assert!(
        token_requests[0]["code_verifier"]
            .as_str()
            .is_some_and(|v| !v.is_empty()),
        "exchange uses the verifier retained by the flow owner"
    );
    assert!(token_requests[0].get("client_secret").is_none());
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
}

#[tokio::test]
async fn split_completion_cannot_be_replayed() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "split-replay");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .unwrap();
    let replay = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await;
    assert!(
        matches!(replay, Err(McpOAuthError::Flow(_))),
        "consumed attempt must refuse replay, got {replay:?}"
    );
    assert_eq!(
        state.token_requests.lock().len(),
        1,
        "replay must not reach the token endpoint"
    );
}

#[tokio::test]
async fn split_completion_refuses_unknown_state_before_exchange() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "split-forged-state");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let forged = authority
        .login_complete(&target, split_callback(&start, "forged-state"))
        .await;
    assert!(
        matches!(forged, Err(McpOAuthError::Flow(_))),
        "got {forged:?}"
    );
    assert!(state.token_requests.lock().is_empty());
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn split_completion_refuses_substituted_echo_before_exchange() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "split-substituted");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();

    let mut other_redirect = split_callback(&start, &start.state);
    other_redirect.redirect_uri = "http://127.0.0.1:10/mcp/oauth/callback".to_owned();
    let other_target = split_target(&base, "some-other-server");
    for (target, callback) in [
        (&target, other_redirect),
        (&other_target, split_callback(&start, &start.state)),
    ] {
        let result = authority.login_complete(target, callback).await;
        assert!(result.is_err(), "substituted completion must be refused");
    }
    assert!(
        state.token_requests.lock().is_empty(),
        "no substituted completion may reach the token endpoint"
    );
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn split_completion_refuses_issuer_drift_after_start() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "split-drift");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    *state.issuer_override.lock() = Some(format!("{base}/drifted"));
    let drifted = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await;
    assert!(
        matches!(drifted, Err(McpOAuthError::DiscoveryFailed { .. })),
        "issuer drift must be refused, got {drifted:?}"
    );
    assert!(state.token_requests.lock().is_empty());
    assert!(store.list().await.unwrap().is_empty());
    *state.issuer_override.lock() = None;
    assert_attempt_retired(&authority, &target, &start).await;
}

#[tokio::test]
async fn split_cancel_retires_the_admitted_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "split-cancel");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    authority.login_cancel(&target, &start).unwrap();
    let late = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await;
    assert!(matches!(late, Err(McpOAuthError::Flow(_))), "got {late:?}");
    assert!(state.token_requests.lock().is_empty());
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn split_start_requires_strategy_and_selected_account() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let without_strategy = McpOAuthAuthority::new(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        test_auth_lease().generated,
    );
    assert!(matches!(
        without_strategy
            .login_start(&split_target(&base, "no-strategy"), SPLIT_REDIRECT, None)
            .await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::VerificationUnavailable
        ))
    ));
    let authority = split_authority(&state, store.clone());
    let unselected = McpServerIdentity::from_server_config("no-account", format!("{base}/mcp"));
    assert!(matches!(
        authority
            .login_start(&unselected, SPLIT_REDIRECT, None)
            .await,
        Err(McpOAuthError::AccountSelectionRequired)
    ));
    assert!(state.registration_requests.lock().is_empty());
}

// --- Production OIDC UserInfo account strategy --------------------------

fn oidc_authority(store: Arc<EphemeralTokenStore>) -> McpOAuthAuthority {
    let owner = test_auth_lease();
    let flows = Arc::new(RuntimeOAuthFlowHandle::new_with_auth_lease(
        MCP_INTERACTIVE_LOGIN_TIMEOUT,
        owner.lifecycle,
    ));
    McpOAuthAuthority::with_http(
        ProviderAuthPersistence::new(store, Arc::new(InMemoryCoordinator::new())),
        Client::new(),
        owner.generated,
    )
    .with_interactive_strategy(
        flows,
        Arc::new(meerkat_auth_core::mcp_oauth::OidcUserInfoAccountStrategy::new()),
    )
    .unwrap()
}

fn oidc_target(base: &str, account: &str) -> McpServerIdentity {
    McpServerIdentity::from_server_config("oidc", format!("{base}/mcp"))
        .with_expected_account(account)
        .unwrap()
}

/// The `scope` query parameter of an authorize URL, as a set.
fn authorize_scopes(url: &str) -> std::collections::BTreeSet<String> {
    reqwest::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(name, _)| name == "scope")
        .map(|(_, scope)| scope.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

fn scope_set(scopes: &[&str]) -> std::collections::BTreeSet<String> {
    scopes.iter().map(|scope| (*scope).to_owned()).collect()
}

#[tokio::test]
async fn oidc_userinfo_strategy_binds_subject_and_requests_openid() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store.clone());
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    // The strategy's `openid` evidence scope plus the resource's
    // `scopes_supported` from its protected resource metadata.
    assert_eq!(
        authorize_scopes(&start.authorize_url),
        scope_set(&["mcp.read", "openid"])
    );
    let complete = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("OIDC subject matches the selected account");
    assert_eq!(complete.account_id.as_deref(), Some("oidc-subject-7"));
    assert_eq!(
        complete.scopes,
        vec!["mcp.read".to_owned(), "openid".to_owned()]
    );
    assert_eq!(
        state.userinfo_requests.lock().clone(),
        vec![Some("Bearer access-token".to_owned())]
    );
}

#[tokio::test]
async fn oidc_userinfo_strategy_refuses_other_subject_without_persisting() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    *state.userinfo_sub.lock() = Some("someone-else".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store.clone());
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let refused = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await;
    assert!(
        matches!(
            refused,
            Err(McpOAuthError::Verification(
                ConnectorOAuthRefusal::AccountMismatch
            ))
        ),
        "got {refused:?}"
    );
    assert!(store.list().await.unwrap().is_empty());
    // The failed completion retired the attempt.
    assert!(matches!(
        authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::Flow(_))
    ));
}

#[tokio::test]
async fn oidc_userinfo_strategy_refuses_a_grant_missing_a_required_scope() {
    // `openid` is the strategy's evidence scope and `mcp.read` the
    // resource's advertised scope; each is required.
    for scope in ["mcp.read", "openid"] {
        let (base, state) = spawn_oauth_fixture().await;
        *state.token_scope_override.lock() = Some(scope.to_owned());
        let store = Arc::new(EphemeralTokenStore::new());
        let authority = oidc_authority(store.clone());
        let target = oidc_target(&base, "oidc-subject-7");
        let start = authority
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap();
        let refused = authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await;
        assert!(
            matches!(
                refused,
                Err(McpOAuthError::Verification(
                    ConnectorOAuthRefusal::MissingScopes
                ))
            ),
            "granted only {scope}: got {refused:?}"
        );
        assert!(store.list().await.unwrap().is_empty());
    }
}

/// G2a: the account strategy's prerequisites are checked when the attempt
/// starts, before client registration and before any human consent, so an
/// issuer that cannot prove the account is refused up front.
#[tokio::test]
async fn oidc_start_refuses_an_unverifiable_issuer_before_registration() {
    for case in ["no userinfo endpoint", "remote http userinfo endpoint"] {
        let (base, state) = spawn_oauth_fixture().await;
        match case {
            "no userinfo endpoint" => *state.omit_userinfo_endpoint.lock() = true,
            _ => {
                *state.userinfo_endpoint_override.lock() =
                    Some("http://userinfo.example/userinfo".into());
            }
        }
        let store = Arc::new(EphemeralTokenStore::new());
        let authority = oidc_authority(store.clone());
        let target = oidc_target(&base, "oidc-subject-7");
        let refused = authority.login_start(&target, SPLIT_REDIRECT, None).await;
        assert!(
            matches!(
                refused,
                Err(McpOAuthError::Verification(
                    ConnectorOAuthRefusal::VerificationUnavailable
                ))
            ),
            "{case}: got {refused:?}"
        );
        assert!(
            state.registration_requests.lock().is_empty(),
            "{case}: no client registration before account evidence is available"
        );
        assert!(state.userinfo_requests.lock().is_empty(), "{case}");
        assert!(store.list().await.unwrap().is_empty(), "{case}");
        // Nothing was admitted: once the issuer is fixed, a start admits a
        // fresh attempt rather than joining a stale one.
        *state.omit_userinfo_endpoint.lock() = false;
        *state.userinfo_endpoint_override.lock() = None;
        let start = authority
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap();
        assert_eq!(
            start.disposition,
            McpOAuthLoginDisposition::Started,
            "{case}"
        );
    }
}

/// MCP authorization (2026-07-28): the `scope` of the 401 challenge wins
/// over the resource's `scopes_supported` when the caller observed one.
#[tokio::test]
async fn login_requests_the_challenge_scope_over_resource_metadata_scopes() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store);
    let target = oidc_target(&base, "oidc-subject-7");
    let challenge = r#"Bearer error="invalid_token", resource_metadata="/.well-known/oauth-protected-resource/mcp", scope="mcp.write mcp.tools""#;
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, Some(challenge))
        .await
        .unwrap();
    assert_eq!(
        authorize_scopes(&start.authorize_url),
        scope_set(&["mcp.tools", "mcp.write", "openid"])
    );
    *state.token_scope_override.lock() = Some("openid mcp.write".to_owned());
    assert!(
        matches!(
            authority
                .login_complete(&target, split_callback(&start, &start.state))
                .await,
            Err(McpOAuthError::Verification(
                ConnectorOAuthRefusal::MissingScopes
            ))
        ),
        "every challenged scope is required"
    );
}

/// `offline_access` is requested when the authorization server advertises
/// it, but a grant without it still completes: refresh capability is the
/// server's choice, not an access requirement. A joined projection requests
/// the same scopes.
#[tokio::test]
async fn login_requests_offline_access_when_advertised_without_requiring_it() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.authorization_scopes_supported.lock() = Some(vec![
        "openid".to_owned(),
        "mcp.read".to_owned(),
        "offline_access".to_owned(),
    ]);
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store);
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let requested = scope_set(&["mcp.read", "offline_access", "openid"]);
    assert_eq!(authorize_scopes(&start.authorize_url), requested);
    let joined = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert_eq!(joined.disposition, McpOAuthLoginDisposition::Joined);
    assert_eq!(authorize_scopes(&joined.authorize_url), requested);
    let complete = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("a grant without offline_access still completes");
    assert_eq!(
        complete.scopes,
        vec!["mcp.read".to_owned(), "openid".to_owned()]
    );
}

/// MCP authorization (2026-07-28): dynamic registration declares the
/// application type, `native` for a loopback redirect.
#[tokio::test]
async fn dynamic_registration_declares_a_native_application_type() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "application-type");
    authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let registrations = state.registration_requests.lock().clone();
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0]["application_type"], "native");
    assert_eq!(registrations[0]["redirect_uris"][0], SPLIT_REDIRECT);
}

/// MCP authorization (2026-07-28): authorization-server metadata comes from
/// RFC 8414 or, when that document is absent, OpenID Connect discovery.
#[tokio::test]
async fn authorization_server_metadata_falls_back_to_openid_connect_discovery() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .authorization_metadata_via_openid_configuration
        .store(true, Ordering::SeqCst);
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store);
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .expect("OpenID Connect discovery supplies the authorization server");
    assert!(
        start
            .authorize_url
            .starts_with(&format!("{base}/authorize?"))
    );
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("completion re-reads the same discovery document");
    let paths = state.request_paths.lock().clone();
    let rfc8414 = paths
        .iter()
        .position(|path| path == "/.well-known/oauth-authorization-server")
        .expect("RFC 8414 is tried first");
    let oidc = paths
        .iter()
        .position(|path| path == "/.well-known/openid-configuration")
        .expect("OpenID Connect discovery is the fallback");
    assert!(rfc8414 < oidc, "{paths:?}");
}

/// #1808 item 5 at the MCP level: an attempt admitted before a process
/// restart is restored by the durable flow owner and commits exactly once;
/// the replayed completion is refused without a second code exchange.
#[tokio::test]
async fn restored_attempt_completes_once_after_flow_owner_restart() {
    use meerkat_runtime::store::{RuntimeStore, sqlite::SqliteRuntimeStore};

    let (base, state) = spawn_oauth_fixture().await;
    let tokens = Arc::new(EphemeralTokenStore::new());
    let persistence =
        ProviderAuthPersistence::new(tokens.clone(), Arc::new(InMemoryCoordinator::new()));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite");
    let target = split_target(&base, "restart");
    let native_over = |store: &Arc<dyn RuntimeStore>| {
        let owner = test_auth_lease();
        let flows = Arc::new(
            RuntimeOAuthFlowHandle::new_with_persistent_store_and_auth_lease(
                MCP_INTERACTIVE_LOGIN_TIMEOUT,
                owner.lifecycle,
                store,
            ),
        );
        McpOAuthAuthority::with_http(persistence.clone(), no_redirect_client(), owner.generated)
            .with_interactive_strategy(flows, Arc::new(FixtureAccountStrategy))
            .unwrap()
    };

    let start = {
        let store: Arc<dyn RuntimeStore> = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
        let before = native_over(&store);
        before
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap()
        // The process ends here with the attempt pending.
    };

    let reopened: Arc<dyn RuntimeStore> = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
    let after = native_over(&reopened);
    assert_eq!(
        after
            .pending_attempt(&target)
            .unwrap()
            .expect("the restored attempt is reported")
            .attempt_ref,
        OAuthBrowserActionRef::project(&start.state)
    );
    let complete = after
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("the restored attempt commits");
    assert_eq!(complete.account_id.as_deref(), Some("fixture-account-42"));
    assert_eq!(after.pending_attempt(&target).unwrap(), None);
    assert_eq!(state.token_requests.lock().len(), 1);
    assert!(matches!(
        after
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::Flow(_))
    ));
    assert_eq!(
        state.token_requests.lock().len(),
        1,
        "a replayed completion never reaches the token endpoint"
    );
}

// --- Join, typed cancel and advisory launch -------------------------------

async fn follow_authorize(url: &str) {
    Client::builder()
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .unwrap()
        .get(url)
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn split_second_start_joins_the_pending_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "split-join");
    let first = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert_eq!(first.disposition, McpOAuthLoginDisposition::Started);
    let joined = authority
        .login_start(&target, "http://127.0.0.1:10/mcp/oauth/callback", None)
        .await
        .unwrap();
    assert_eq!(joined.disposition, McpOAuthLoginDisposition::Joined);
    assert_eq!(joined.state, first.state);
    assert_eq!(joined.authorize_url, first.authorize_url);
    assert_eq!(joined.redirect_uri, first.redirect_uri);
    assert_eq!(
        state.registration_requests.lock().len(),
        1,
        "a join registers no second client"
    );
    authority
        .login_complete(&target, split_callback(&joined, &joined.state))
        .await
        .expect("the joined projection completes the single attempt");
    let next = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert_eq!(
        next.disposition,
        McpOAuthLoginDisposition::Started,
        "a consumed attempt is not joined"
    );
    assert_ne!(next.state, first.state);
}

#[tokio::test]
async fn split_start_after_cancel_admits_a_fresh_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "split-cancel-restart");
    let first = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    authority.login_cancel(&target, &first).unwrap();
    let second = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert_eq!(second.disposition, McpOAuthLoginDisposition::Started);
    assert_ne!(second.state, first.state);
}

#[tokio::test]
async fn pending_loopback_cancel_retires_binding_and_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "loopback-cancel");
    let McpOAuthLoopbackBegin::Started(pending) =
        authority.begin_loopback_login(&target, None).await.unwrap()
    else {
        panic!("first loopback login admits the attempt");
    };
    let start = pending.start().clone();
    pending.cancel().await.unwrap();

    assert!(
        Client::new()
            .get(format!(
                "{}?code=x&state={}",
                start.redirect_uri, start.state
            ))
            .send()
            .await
            .is_err(),
        "the callback binding is retired"
    );
    assert!(matches!(
        authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::Flow(_))
    ));
    assert!(state.token_requests.lock().is_empty());
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn dropping_a_pending_loopback_login_retires_the_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "loopback-drop");
    let McpOAuthLoopbackBegin::Started(pending) =
        authority.begin_loopback_login(&target, None).await.unwrap()
    else {
        panic!("first loopback login admits the attempt");
    };
    let start = pending.start().clone();
    drop(pending);
    assert!(matches!(
        authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::Flow(_))
    ));
}

#[tokio::test]
async fn second_loopback_login_joins_without_a_second_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "loopback-join");
    let McpOAuthLoopbackBegin::Started(pending) =
        authority.begin_loopback_login(&target, None).await.unwrap()
    else {
        panic!("first loopback login admits the attempt");
    };
    let McpOAuthLoopbackBegin::Joined(joined) =
        authority.begin_loopback_login(&target, None).await.unwrap()
    else {
        panic!("second loopback login joins");
    };
    assert_eq!(joined.state, pending.start().state);
    assert_eq!(joined.redirect_uri, pending.start().redirect_uri);
    // The owner of the original binding still completes the one attempt.
    follow_authorize(&pending.start().authorize_url).await;
    pending
        .complete(MCP_INTERACTIVE_LOGIN_TIMEOUT)
        .await
        .expect("original listener completes");
}

#[tokio::test]
async fn failed_browser_launch_is_advisory_and_runs_off_the_runtime() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "launch-advisory");
    let McpOAuthLoopbackBegin::Started(pending) =
        authority.begin_loopback_login(&target, None).await.unwrap()
    else {
        panic!("first loopback login admits the attempt");
    };

    // The opener blocks until a task on this (current-thread) runtime
    // releases it: if the launch ran on the runtime, this would deadlock.
    let (release, released) = std::sync::mpsc::channel::<()>();
    let releaser = tokio::spawn(async move { release.send(()).unwrap() });
    let launch = tokio::time::timeout(
        Duration::from_secs(5),
        pending.launch_browser(move |_url| {
            released.recv().unwrap();
            Err(std::io::Error::other("opener refused"))
        }),
    )
    .await
    .expect("launch must not block the async runtime");
    releaser.await.unwrap();
    assert_eq!(launch, McpOAuthBrowserLaunch::Failed);

    // A failed launch neither cancels nor retries: the attempt still
    // completes once the user's browser reaches the callback.
    follow_authorize(&pending.start().authorize_url).await;
    pending
        .complete(MCP_INTERACTIVE_LOGIN_TIMEOUT)
        .await
        .expect("attempt survives a failed launch");
    assert_eq!(state.registration_requests.lock().len(), 1);
}

#[tokio::test]
async fn oidc_subject_match_is_exact() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    *state.userinfo_sub.lock() = Some("OIDC-SUBJECT-7".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store.clone());
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert!(matches!(
        authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::Verification(_))
    ));
    assert!(store.list().await.unwrap().is_empty());
}

#[tokio::test]
async fn oidc_userinfo_endpoint_must_be_https_or_loopback_from_issuer_metadata() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store.clone());
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    // The issuer's metadata changes between start and completion: the
    // completion-time check still refuses before any bearer is sent.
    *state.userinfo_endpoint_override.lock() = Some("http://userinfo.example/userinfo".into());
    assert!(matches!(
        authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::VerificationUnavailable
        ))
    ));
    assert!(
        state.userinfo_requests.lock().is_empty(),
        "the bearer token is never sent to a non-loopback http endpoint"
    );
    assert!(store.list().await.unwrap().is_empty());
}

// --- Review fixes: state first, retirement on every failure, drop guard ---

fn no_redirect_client() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

/// A retired attempt cannot complete, even with the right callback.
async fn assert_attempt_retired(
    authority: &McpOAuthAuthority,
    target: &McpServerIdentity,
    start: &McpOAuthLoginStart,
) {
    assert!(
        matches!(
            authority
                .login_complete(target, split_callback(start, &start.state))
                .await,
            Err(McpOAuthError::Flow(_))
        ),
        "the failed completion must have retired the attempt"
    );
}

#[tokio::test]
async fn completion_with_unknown_state_makes_no_network_call() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "no-network");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let before = state.request_paths.lock().len();
    let forged = authority
        .login_complete(&target, split_callback(&start, "forged-state"))
        .await;
    assert!(
        matches!(forged, Err(McpOAuthError::Flow(_))),
        "got {forged:?}"
    );
    assert_eq!(
        state.request_paths.lock().len(),
        before,
        "an unproven state must cause no network request at all"
    );
}

#[tokio::test]
async fn completion_fetches_only_the_recorded_issuer_metadata() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "issuer-only");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    state.request_paths.lock().clear();
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .unwrap();
    let paths = state.request_paths.lock().clone();
    assert_eq!(
        paths,
        vec![
            "/.well-known/oauth-authorization-server".to_owned(),
            "/token".to_owned()
        ],
        "completion takes the issuer, resource and client from the admitted attempt"
    );
}

#[tokio::test]
async fn every_completion_failure_stage_retires_the_attempt() {
    // Redirect mismatch (owner verification).
    {
        let (base, state) = spawn_oauth_fixture().await;
        let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
        let target = split_target(&base, "fail-verify");
        let start = authority
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap();
        let mut wrong = split_callback(&start, &start.state);
        wrong.redirect_uri = "http://127.0.0.1:10/mcp/oauth/callback".to_owned();
        assert!(authority.login_complete(&target, wrong).await.is_err());
        assert_attempt_retired(&authority, &target, &start).await;
    }
    // Authorization-server metadata unavailable.
    {
        let (base, state) = spawn_oauth_fixture().await;
        let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
        let target = split_target(&base, "fail-discovery");
        let start = authority
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap();
        state
            .redirect_authorization_metadata
            .store(true, Ordering::SeqCst);
        assert!(matches!(
            authority
                .login_complete(&target, split_callback(&start, &start.state))
                .await,
            Err(McpOAuthError::DiscoveryFailed { .. })
        ));
        state
            .redirect_authorization_metadata
            .store(false, Ordering::SeqCst);
        assert_attempt_retired(&authority, &target, &start).await;
    }
    // Token exchange failure.
    {
        let (base, state) = spawn_oauth_fixture().await;
        let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
        let target = split_target(&base, "fail-exchange");
        let start = authority
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap();
        *state.token_fails.lock() = true;
        assert!(matches!(
            authority
                .login_complete(&target, split_callback(&start, &start.state))
                .await,
            Err(McpOAuthError::TokenExchangeFailed { .. })
        ));
        *state.token_fails.lock() = false;
        assert_attempt_retired(&authority, &target, &start).await;
    }
    // Persistence failure in the commit.
    {
        let (base, state) = spawn_oauth_fixture().await;
        let store = Arc::new(FailNextSaveStore {
            inner: Arc::new(EphemeralTokenStore::new()),
            fail_next_save: AtomicBool::new(true),
        });
        let authority = FixtureAuthority::with_fixture_http(
            ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
            recording_browser(Arc::clone(&state)),
            no_redirect_client(),
            test_auth_lease(),
        );
        let target = split_target(&base, "fail-persist");
        let start = authority
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap();
        assert!(
            authority
                .login_complete(&target, split_callback(&start, &start.state))
                .await
                .is_err()
        );
        assert_attempt_retired(&authority, &target, &start).await;
    }
}

#[tokio::test]
async fn dropping_complete_mid_wait_retires_binding_and_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "drop-mid-wait");
    let McpOAuthLoopbackBegin::Started(pending) =
        authority.begin_loopback_login(&target, None).await.unwrap()
    else {
        panic!("first loopback login admits the attempt");
    };
    let start = pending.start().clone();
    let waiting = tokio::spawn(pending.complete(MCP_INTERACTIVE_LOGIN_TIMEOUT));
    tokio::time::sleep(Duration::from_millis(50)).await;
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while Client::new()
        .get(format!(
            "{}?code=x&state={}",
            start.redirect_uri, start.state
        ))
        .send()
        .await
        .is_ok()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the callback binding was not retired"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_attempt_retired(&authority, &target, &start).await;
}

#[tokio::test]
async fn concurrent_starts_admit_one_attempt_with_one_registration() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "concurrent");
    let (a, b) = tokio::join!(
        authority.login_start(&target, SPLIT_REDIRECT, None),
        authority.login_start(&target, "http://127.0.0.1:10/mcp/oauth/callback", None)
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    let mut dispositions = [a.disposition, b.disposition];
    dispositions.sort_by_key(|d| *d == McpOAuthLoginDisposition::Joined);
    assert_eq!(
        dispositions,
        [
            McpOAuthLoginDisposition::Started,
            McpOAuthLoginDisposition::Joined
        ]
    );
    assert_eq!(a.state, b.state);
    assert_eq!(state.registration_requests.lock().len(), 1);
}

#[tokio::test]
async fn redirects_from_discovery_and_token_endpoints_are_refused() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    state
        .redirect_authorization_metadata
        .store(true, Ordering::SeqCst);
    assert!(matches!(
        authority
            .login_start(
                &split_target(&base, "redirect-discovery"),
                SPLIT_REDIRECT,
                None
            )
            .await,
        Err(McpOAuthError::DiscoveryFailed { .. })
    ));
    state
        .redirect_authorization_metadata
        .store(false, Ordering::SeqCst);

    let target = split_target(&base, "redirect-token");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    state.redirect_token.store(true, Ordering::SeqCst);
    assert!(matches!(
        authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::TokenExchangeFailed { .. })
    ));
    assert!(
        !state
            .request_paths
            .lock()
            .iter()
            .any(|path| path == "/redirected"),
        "no redirect may be followed"
    );
}

#[tokio::test]
async fn non_loopback_redirect_is_refused_before_any_network() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    for redirect in [
        "https://app.example/callback",
        "http://192.0.2.1:8080/callback",
        "not a url",
    ] {
        assert!(matches!(
            authority
                .login_start(&split_target(&base, "bad-redirect"), redirect, None)
                .await,
            Err(McpOAuthError::Verification(
                ConnectorOAuthRefusal::InvalidDescriptor
            ))
        ));
    }
    assert!(state.request_paths.lock().is_empty());
}

#[tokio::test]
async fn wire_style_cancel_by_state_retires_the_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "cancel-by-state");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert!(matches!(
        authority.cancel_attempt(&target, "unknown-state"),
        Err(McpOAuthError::Flow(_))
    ));
    authority.cancel_attempt(&target, &start.state).unwrap();
    assert_attempt_retired(&authority, &target, &start).await;
}

// --- Attempt read, cancel by reference and logout ----------------------------

#[tokio::test]
async fn pending_attempt_is_a_secret_free_projection_of_the_selected_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "attempt-read");
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);

    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let requests = state.request_paths.lock().len();
    let attempt = authority
        .pending_attempt(&target)
        .unwrap()
        .expect("the admitted attempt is reported");
    assert_eq!(
        attempt.attempt_ref,
        OAuthBrowserActionRef::project(&start.state)
    );
    let timeout = chrono::Duration::from_std(MCP_INTERACTIVE_LOGIN_TIMEOUT).unwrap();
    assert!(attempt.expires_at > Utc::now());
    assert!(attempt.expires_at <= Utc::now() + timeout);
    let rendered = format!("{attempt:?}");
    for secret in [&start.state, &start.authorize_url] {
        assert!(!rendered.contains(secret.as_str()), "{rendered}");
    }
    assert_eq!(
        state.request_paths.lock().len(),
        requests,
        "the read performs no network I/O"
    );

    // Only the selected account's attempt is reported for its target.
    let unselected = McpServerIdentity::from_server_config("attempt-read", format!("{base}/mcp"));
    assert_eq!(authority.pending_attempt(&unselected).unwrap(), None);
    let other_account =
        McpServerIdentity::from_server_config("attempt-read", format!("{base}/mcp"))
            .with_expected_account("another-account")
            .unwrap();
    assert_eq!(authority.pending_attempt(&other_account).unwrap(), None);

    // The read retires nothing: the attempt still completes, then is gone.
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("the read attempt completes");
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
}

#[tokio::test]
async fn cancel_by_attempt_ref_retires_only_the_referenced_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "cancel-by-ref");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let attempt_ref = authority
        .pending_attempt(&target)
        .unwrap()
        .unwrap()
        .attempt_ref;

    // A forged reference, the state itself, and another account's target
    // are all refused without touching the attempt.
    let other_account =
        McpServerIdentity::from_server_config("cancel-by-ref", format!("{base}/mcp"))
            .with_expected_account("another-account")
            .unwrap();
    for (refused_target, refused_ref) in [
        (&target, "oauth-action:0000"),
        (&target, start.state.as_str()),
        (&other_account, attempt_ref.as_str()),
    ] {
        assert!(matches!(
            authority.cancel_attempt_by_ref(refused_target, refused_ref),
            Err(McpOAuthError::Flow(OAuthFlowError::Missing))
        ));
    }
    assert!(authority.pending_attempt(&target).unwrap().is_some());

    authority
        .cancel_attempt_by_ref(&target, attempt_ref.as_str())
        .unwrap();
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
    assert_attempt_retired(&authority, &target, &start).await;
    assert!(
        state.token_requests.lock().is_empty(),
        "a cancelled attempt never reaches the token endpoint"
    );
    assert!(matches!(
        authority.cancel_attempt_by_ref(&target, attempt_ref.as_str()),
        Err(McpOAuthError::Flow(OAuthFlowError::Missing))
    ));
}

#[tokio::test]
async fn restored_attempt_is_cancellable_by_reference_after_flow_owner_restart() {
    use meerkat_runtime::store::{RuntimeStore, sqlite::SqliteRuntimeStore};

    let (base, state) = spawn_oauth_fixture().await;
    let persistence = ProviderAuthPersistence::new(
        Arc::new(EphemeralTokenStore::new()),
        Arc::new(InMemoryCoordinator::new()),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite");
    let target = split_target(&base, "restart-cancel");
    let native_over = |store: &Arc<dyn RuntimeStore>| {
        let owner = test_auth_lease();
        let flows = Arc::new(
            RuntimeOAuthFlowHandle::new_with_persistent_store_and_auth_lease(
                MCP_INTERACTIVE_LOGIN_TIMEOUT,
                owner.lifecycle,
                store,
            ),
        );
        McpOAuthAuthority::with_http(persistence.clone(), no_redirect_client(), owner.generated)
            .with_interactive_strategy(flows, Arc::new(FixtureAccountStrategy))
            .unwrap()
    };

    let start = {
        let store: Arc<dyn RuntimeStore> = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
        native_over(&store)
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap()
        // The host restarts here: it holds neither the state nor a listener.
    };

    let reopened: Arc<dyn RuntimeStore> = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
    let after = native_over(&reopened);
    let attempt = after
        .pending_attempt(&target)
        .unwrap()
        .expect("the restored attempt is reported");
    after
        .cancel_attempt_by_ref(&target, attempt.attempt_ref.as_str())
        .unwrap();
    assert_eq!(after.pending_attempt(&target).unwrap(), None);
    assert!(matches!(
        after
            .login_complete(&target, split_callback(&start, &start.state))
            .await,
        Err(McpOAuthError::Flow(_))
    ));
    assert!(state.token_requests.lock().is_empty());

    // The cancel is durable: a further restart restores no attempt.
    let again: Arc<dyn RuntimeStore> = Arc::new(SqliteRuntimeStore::new(&path).unwrap());
    assert_eq!(native_over(&again).pending_attempt(&target).unwrap(), None);
}

#[tokio::test]
async fn logout_clears_the_credential_and_releases_its_lifecycle() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "logout");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .unwrap();
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );

    authority.logout(&target).await.unwrap();
    assert!(
        store
            .load(&target.token_key().unwrap())
            .await
            .unwrap()
            .is_none()
    );
    let snapshot = authority.auth_lease.snapshot(&target.lease_key().unwrap());
    assert!(
        !snapshot.credential_present
            || snapshot.phase == Some(meerkat_core::handles::AuthLeasePhase::Released),
        "the lifecycle is released"
    );
    assert_eq!(authority.stored_bearer_token(&target).await.unwrap(), None);
    // Logout is idempotent, revokes nothing at the provider, and a fresh
    // login after it is admitted as a new attempt.
    authority.logout(&target).await.unwrap();
    let token_requests = state.token_requests.lock().len();
    assert_eq!(token_requests, 1, "logout makes no token-endpoint call");
    let next = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert_eq!(next.disposition, McpOAuthLoginDisposition::Started);
}

// ---------------------------------------------------------------------------
// Account selection modes: Known, Discover and the explicitly unverified
// resource-bound grant (host configuration only).
// ---------------------------------------------------------------------------

use meerkat_auth_core::connector_oauth::AccountVerification;
use meerkat_core::mcp_config::McpOAuthAccountSelection;

/// Fixture provider evidence that honours the attempt's account selection:
/// `Discover` binds whatever subject it observes, `Known` must match it.
struct SelectionStrategy {
    subject: Mutex<String>,
    unavailable: AtomicBool,
    strategy_id: &'static str,
    preflights: std::sync::atomic::AtomicUsize,
    observations: std::sync::atomic::AtomicUsize,
    /// The host egress profile this strategy reports it enforces.
    egress: Mutex<Option<HttpEgressProfile>>,
}

impl SelectionStrategy {
    fn new(subject: &str) -> Arc<Self> {
        Self::with_id(subject, "test-selection-evidence")
    }

    fn with_id(subject: &str, strategy_id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            subject: Mutex::new(subject.to_owned()),
            unavailable: AtomicBool::new(false),
            strategy_id,
            preflights: std::sync::atomic::AtomicUsize::new(0),
            observations: std::sync::atomic::AtomicUsize::new(0),
            egress: Mutex::new(None),
        })
    }
}

#[async_trait]
impl McpOAuthAccountStrategy for SelectionStrategy {
    fn descriptor(
        &self,
        _target: &McpServerIdentity,
        context: &McpOAuthCeremonyContext<'_>,
    ) -> Result<ConnectorOAuthDescriptor, ConnectorOAuthRefusal> {
        meerkat_auth_core::connector_oauth::ConnectorOAuthParameters {
            issuer: context.issuer.to_owned(),
            client: context.client.to_owned(),
            resource: context.resource.to_owned(),
            redirect_uri: context.redirect_uri.to_owned(),
            scopes: ["mcp.read".to_owned()].into(),
            expected_account: context.account.clone(),
            strategy_id: self.strategy_id.into(),
            client_auth_profile: None,
            protocol: None,
        }
        .try_into()
    }

    async fn observe_account(
        &self,
        _descriptor: &ConnectorOAuthDescriptor,
        tokens: &OAuthTokenResult,
    ) -> Result<ConnectorAccountObservation, ConnectorOAuthRefusal> {
        self.observations.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) || tokens.access_token != "access-token" {
            return Err(ConnectorOAuthRefusal::VerificationUnavailable);
        }
        Ok(ConnectorAccountObservation {
            account: self.subject.lock().clone(),
            granted_scopes: ["mcp.read".to_owned()].into(),
        })
    }

    async fn preflight(&self, _issuer: &str) -> Result<(), ConnectorOAuthRefusal> {
        self.preflights.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(ConnectorOAuthRefusal::VerificationUnavailable);
        }
        Ok(())
    }

    fn http_egress(&self) -> Option<HttpEgressProfile> {
        self.egress.lock().clone()
    }
}

impl FixtureAuthority {
    fn with_strategy(
        token_store: Arc<EphemeralTokenStore>,
        browser: Arc<dyn TestBrowser>,
        owner: TestAuthAuthority,
        strategy: Arc<dyn McpOAuthAccountStrategy>,
    ) -> Self {
        Self::with_strategy_over(
            ProviderAuthPersistence::new(token_store, Arc::new(InMemoryCoordinator::new())),
            browser,
            owner,
            strategy,
        )
    }

    fn with_strategy_over(
        persistence: ProviderAuthPersistence,
        browser: Arc<dyn TestBrowser>,
        owner: TestAuthAuthority,
        strategy: Arc<dyn McpOAuthAccountStrategy>,
    ) -> Self {
        let flows = Arc::new(RuntimeOAuthFlowHandle::new_with_auth_lease(
            MCP_INTERACTIVE_LOGIN_TIMEOUT,
            owner.lifecycle,
        ));
        let native =
            McpOAuthAuthority::with_http(persistence, Client::new(), owner.generated.clone())
                .with_interactive_strategy(flows.clone(), strategy)
                .expect("fixture uses the actual matched runtime flow owner");
        Self {
            native,
            auth_lease: owner.generated,
            flows,
            browser,
        }
    }

    /// The authority over the same owners with another account strategy
    /// (for example a host that installed a different one).
    fn with_other_strategy(&self, strategy: Arc<dyn McpOAuthAccountStrategy>) -> McpOAuthAuthority {
        self.native
            .stored_only()
            .with_interactive_strategy(self.flows.clone(), strategy)
            .unwrap()
    }
}

/// Admit an attempt and drive the browser to its callback, without
/// completing it: the host still holds the callback.
async fn admit_and_authorize(
    authority: &McpOAuthAuthority,
    browser: &dyn TestBrowser,
    target: &McpServerIdentity,
) -> Result<(McpOAuthLoginStart, McpOAuthCallback), McpOAuthError> {
    let binding = meerkat_auth_core::auth_oauth::bind_loopback_callback(MCP_OAUTH_CALLBACK_PATH)
        .await
        .unwrap();
    let start = match authority
        .login_start(target, &binding.redirect_url, None)
        .await
    {
        Ok(start) => start,
        Err(error) => {
            let _ = binding.cancel().await;
            return Err(error);
        }
    };
    let callback = binding.expect_state(start.state.clone());
    browser.open(&start.authorize_url).await?;
    let outcome = callback.wait(Duration::from_secs(10)).await.unwrap();
    let callback = McpOAuthCallback {
        redirect_uri: start.redirect_uri.clone(),
        state: outcome.state,
        code: outcome.code,
    };
    Ok((start, callback))
}

/// A target with `selection`, built the only way a mode is selected: from
/// host configuration.
fn configured_target(
    name: &str,
    url: &str,
    selection: McpOAuthAccountSelection,
) -> McpServerIdentity {
    let mut config = meerkat_core::McpServerConfig::streamable_http(name, url, HashMap::new());
    if let meerkat_core::mcp_config::McpTransportConfig::Http(http) = &mut config.transport {
        http.oauth_account_selection = Some(selection);
    }
    McpServerIdentity::from_config(&config).unwrap()
}

fn mode_target(base: &str, selection: McpOAuthAccountSelection) -> McpServerIdentity {
    configured_target("glean", &format!("{base}/mcp"), selection)
}

fn userinfo_or_openid_requests(state: &TestState) -> usize {
    state
        .request_paths
        .lock()
        .iter()
        .filter(|path| path.contains("openid-configuration") || path.contains("userinfo"))
        .count()
}

#[test]
fn every_selection_mode_has_its_own_slot_and_only_config_selects_it() {
    let base = McpServerIdentity::from_server_config("glean", "https://glean.example/mcp");
    let known = base.clone().with_expected_account("subject-7").unwrap();
    let discover = configured_target(
        "glean",
        "https://glean.example/mcp",
        McpOAuthAccountSelection::Discover,
    );
    let unverified = configured_target(
        "glean",
        "https://glean.example/mcp",
        McpOAuthAccountSelection::Unverified,
    );
    let keys = [&base, &known, &discover, &unverified]
        .map(|target| target.token_key().unwrap())
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        keys.len(),
        4,
        "legacy, Known, Discover and Unverified slots differ"
    );
    assert_eq!(base.account_verification(), None);
    assert_eq!(
        discover.account_verification(),
        Some(AccountVerification::Verified)
    );
    assert_eq!(
        unverified.account_verification(),
        Some(AccountVerification::Unverified)
    );
    let debug = format!("{known:?} {unverified:?}");
    assert!(!debug.contains("subject-7"), "{debug}");
    assert!(debug.contains("unverified"), "{debug}");

    // Host configuration is the only selector, and a conflicting
    // configuration is refused rather than resolved either way.
    let configured = |account: Option<&str>, selection: Option<McpOAuthAccountSelection>| {
        let mut config = meerkat_core::McpServerConfig::streamable_http(
            "glean",
            "https://glean.example/mcp",
            HashMap::new(),
        );
        if let meerkat_core::mcp_config::McpTransportConfig::Http(http) = &mut config.transport {
            http.oauth_account = account.map(str::to_owned);
            http.oauth_account_selection = selection;
        }
        McpServerIdentity::from_config(&config)
    };
    assert_eq!(
        configured(None, Some(McpOAuthAccountSelection::Unverified)).unwrap(),
        unverified
    );
    assert!(matches!(
        configured(
            Some("subject-7"),
            Some(McpOAuthAccountSelection::Unverified)
        ),
        Err(McpOAuthError::InvalidAccountSelection)
    ));
    assert_eq!(configured(None, None).unwrap(), base);
}

#[test]
fn explicit_unverified_selection_refuses_static_authorization_and_other_transports() {
    for selection in [
        McpOAuthAccountSelection::Unverified,
        McpOAuthAccountSelection::Discover,
    ] {
        let mut static_auth = meerkat_core::McpServerConfig::streamable_http(
            "glean",
            "https://glean.example/mcp",
            HashMap::from([("Authorization".to_owned(), "Bearer fixed".to_owned())]),
        );
        let mut sse = meerkat_core::McpServerConfig::sse(
            "glean",
            "https://glean.example/mcp",
            HashMap::new(),
        );
        for config in [&mut static_auth, &mut sse] {
            if let meerkat_core::mcp_config::McpTransportConfig::Http(http) = &mut config.transport
            {
                http.oauth_account_selection = Some(selection);
            }
            assert!(matches!(
                McpServerIdentity::from_config(config),
                Err(McpOAuthError::UnsupportedAccountSelection)
            ));
        }
    }
}

#[tokio::test]
async fn failed_preflight_refuses_before_registration_or_browser() {
    for selection in [
        McpOAuthAccountSelection::Discover,
        McpOAuthAccountSelection::Unverified,
    ] {
        let (base, state) = spawn_oauth_fixture().await;
        let store = Arc::new(EphemeralTokenStore::new());
        let strategy = SelectionStrategy::new("subject-7");
        strategy.unavailable.store(true, Ordering::SeqCst);
        let authority = FixtureAuthority::with_strategy(
            store.clone(),
            recording_browser(state.clone()),
            test_auth_lease(),
            strategy.clone(),
        );
        let target = mode_target(&base, selection);
        let result = authority.interactive_login(&target, None).await;
        match selection {
            // A verified mode runs the strategy preflight first.
            McpOAuthAccountSelection::Discover => {
                assert!(matches!(
                    result,
                    Err(McpOAuthError::Verification(
                        ConnectorOAuthRefusal::VerificationUnavailable
                    ))
                ));
                assert!(state.registration_requests.lock().is_empty());
                assert!(state.opened_url.lock().is_none());
                assert!(store.list().await.unwrap().is_empty());
            }
            // An unverified grant runs no account strategy at all, so an
            // unavailable verifier neither blocks nor verifies it.
            McpOAuthAccountSelection::Unverified => {
                assert_eq!(result.unwrap(), "access-token");
                assert_eq!(strategy.preflights.load(Ordering::SeqCst), 0);
                assert_eq!(strategy.observations.load(Ordering::SeqCst), 0);
            }
        }
    }
}

#[tokio::test]
async fn failed_verification_never_downgrades_to_unverified_or_legacy() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let strategy = SelectionStrategy::new("subject-7");
    let authority = FixtureAuthority::with_strategy(
        store.clone(),
        recording_browser(state.clone()),
        test_auth_lease(),
        strategy.clone(),
    );
    let discover = mode_target(&base, McpOAuthAccountSelection::Discover);
    // Verification fails only after consent and exchange.
    let (_start, callback) = admit_and_authorize(&authority, authority.browser.as_ref(), &discover)
        .await
        .unwrap();
    strategy.unavailable.store(true, Ordering::SeqCst);
    assert!(matches!(
        authority.login_complete(&discover, callback).await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::VerificationUnavailable
        ))
    ));
    // Nothing is published anywhere: not the Discover slot, not the
    // unverified slot, not the legacy slot.
    assert!(store.list().await.unwrap().is_empty());
    let unverified = mode_target(&base, McpOAuthAccountSelection::Unverified);
    let legacy = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"));
    assert_eq!(
        authority.stored_bearer_token(&discover).await.unwrap(),
        None
    );
    assert_eq!(
        authority.stored_bearer_token(&unverified).await.unwrap(),
        None
    );
    assert!(matches!(
        authority
            .login_start(&legacy, "http://127.0.0.1:1/cb", None)
            .await,
        Err(McpOAuthError::AccountSelectionRequired)
    ));
    assert!(matches!(
        authority.require_stored_bearer_token(&discover).await,
        Err(McpOAuthError::MissingStoredToken { .. })
    ));
}

#[tokio::test]
async fn empty_discover_binds_the_verified_subject_and_reconnects_only_it() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let strategy = SelectionStrategy::new("subject-7");
    let authority = FixtureAuthority::with_strategy(
        store.clone(),
        recording_browser(state.clone()),
        test_auth_lease(),
        strategy.clone(),
    );
    let target = mode_target(&base, McpOAuthAccountSelection::Discover);
    assert_eq!(
        authority.interactive_login(&target, None).await.unwrap(),
        "access-token"
    );
    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.account_id.as_deref(), Some("subject-7"));
    assert_eq!(state.registration_requests.lock().len(), 1);

    // Same-account reconnect: admitted as Known(subject-7) in the Discover
    // slot, with the admitted client (no second registration).
    assert_eq!(
        authority.interactive_login(&target, None).await.unwrap(),
        "access-token"
    );
    assert_eq!(state.registration_requests.lock().len(), 1);
    let reconnected = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reconnected.account_id.as_deref(), Some("subject-7"));

    // Changed subject: refused at the account check, the slot is unchanged.
    *strategy.subject.lock() = "subject-8".to_owned();
    assert!(matches!(
        authority.interactive_login(&target, None).await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::AccountMismatch
        ))
    ));
    assert_eq!(
        store.load(&target.token_key().unwrap()).await.unwrap(),
        Some(reconnected.clone())
    );

    // Changed context (another strategy): refused before the browser.
    *strategy.subject.lock() = "subject-7".to_owned();
    let other =
        authority.with_other_strategy(SelectionStrategy::with_id("subject-7", "other-evidence"));
    *state.opened_url.lock() = None;
    let binding = meerkat_auth_core::auth_oauth::bind_loopback_callback(MCP_OAUTH_CALLBACK_PATH)
        .await
        .unwrap();
    assert!(matches!(
        other
            .login_start(&target, &binding.redirect_url, None)
            .await,
        Err(McpOAuthError::DisconnectRequired { .. })
    ));
    let _ = binding.cancel().await;
    assert!(state.opened_url.lock().is_none());
    assert_eq!(
        store.load(&target.token_key().unwrap()).await.unwrap(),
        Some(reconnected)
    );
}

#[tokio::test]
async fn discover_commit_refuses_a_racing_occupant_even_with_the_same_subject() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let strategy = SelectionStrategy::new("subject-7");
    let authority = FixtureAuthority::with_strategy(
        store.clone(),
        recording_browser(state.clone()),
        test_auth_lease(),
        strategy,
    );
    let target = mode_target(&base, McpOAuthAccountSelection::Discover);
    authority.interactive_login(&target, None).await.unwrap();
    let occupant = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    authority.logout(&target).await.unwrap();

    // The attempt is admitted while the slot is empty, as Discover.
    let (_start, callback) = admit_and_authorize(&authority, authority.browser.as_ref(), &target)
        .await
        .unwrap();
    // A racing commit occupies the slot with the same subject.
    let key = target.token_key().unwrap();
    let raced = authority
        .publish_login_tokens_via_lease(&target, &key, &occupant)
        .unwrap();
    store
        .save(&meerkat_core::AdmissionGuard::none(), &key, &raced)
        .await
        .unwrap();

    assert!(matches!(
        authority.login_complete(&target, callback).await,
        Err(McpOAuthError::CredentialSlot {
            refusal: meerkat_auth_core::auth_store::CredentialSlotRefusal::Occupied,
            ..
        })
    ));
    assert_eq!(store.load(&key).await.unwrap(), Some(raced));
    assert!(authority.pending_attempt(&target).unwrap().is_none());
}

#[tokio::test]
async fn known_refresh_reobserves_the_subject_and_keeps_unavailable_distinct() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let strategy = SelectionStrategy::new("subject-7");
    let coordinator = Arc::new(EntryCountingCoordinator::default());
    let authority = FixtureAuthority::with_strategy_over(
        ProviderAuthPersistence::new(store.clone(), coordinator.clone()),
        recording_browser(state.clone()),
        test_auth_lease(),
        strategy.clone(),
    );
    for target in [
        McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
            .with_expected_account("subject-7")
            .unwrap(),
        mode_target(&base, McpOAuthAccountSelection::Discover),
    ] {
        *strategy.subject.lock() = "subject-7".to_owned();
        strategy.unavailable.store(false, Ordering::SeqCst);
        authority.interactive_login(&target, None).await.unwrap();
        let expire = |tokens: &mut PersistedTokens| {
            tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
        };

        // The refreshed token belongs to another subject: refused, nothing
        // published.
        let expired = republish_stored_tokens(&authority, store.as_ref(), &target, expire).await;
        *strategy.subject.lock() = "subject-8".to_owned();
        assert!(matches!(
            authority.stored_bearer_token(&target).await,
            Err(McpOAuthError::Verification(
                ConnectorOAuthRefusal::AccountMismatch
            ))
        ));
        assert_eq!(
            store.load(&target.token_key().unwrap()).await.unwrap(),
            Some(expired.clone())
        );

        // The subject cannot be observed: the refresh itself succeeds, then
        // account observation reports VerificationUnavailable. No mismatch
        // and no local lifecycle failure is established, so this is an
        // upstream refresh failure (RefreshFailed), never a caller refusal.
        // An AuthMachine closure failure still maps to AuthLifecycle.
        // Nothing new is published and the stored credential is kept.
        let expired = republish_stored_tokens(&authority, store.as_ref(), &target, expire).await;
        *strategy.subject.lock() = "subject-7".to_owned();
        strategy.unavailable.store(true, Ordering::SeqCst);
        let unavailable = authority
            .stored_bearer_token(&target)
            .await
            .expect_err("an unobservable refreshed subject must not publish");
        assert!(
            matches!(&unavailable, McpOAuthError::RefreshFailed { reason, .. }
                if reason.contains("subject could not be observed")),
            "{unavailable:?}"
        );
        assert!(!unavailable.is_refusal(), "{unavailable:?}");
        assert_eq!(
            store.load(&target.token_key().unwrap()).await.unwrap(),
            Some(expired)
        );

        // Under a required egress profile the verified refresh re-observes
        // the subject only through a strategy bound to that exact profile.
        // Unbound, or bound to an equal but separately compiled profile, it
        // is refused typed before any refresh is coordinated: no coordinator
        // entry, no refresh request, no observation, and the credential is
        // retained.
        strategy.unavailable.store(false, Ordering::SeqCst);
        let profile = fixture_egress_profile(&base);
        let required = authority.native.clone().with_http_egress(&profile);
        let expired = republish_stored_tokens(&authority, store.as_ref(), &target, expire).await;
        for binding in [None, Some(fixture_egress_profile(&base))] {
            *strategy.egress.lock() = binding;
            let entries = coordinator.refresh_entries.load(Ordering::SeqCst);
            let refreshes = refresh_grant_count(&state);
            let observations = strategy.observations.load(Ordering::SeqCst);
            let refused = required.stored_bearer_token(&target).await;
            assert!(
                matches!(
                    refused,
                    Err(McpOAuthError::EgressUnavailable {
                        reason: HttpEgressUnavailable::CredentialOwnerNotBound,
                        ..
                    })
                ),
                "{refused:?}"
            );
            assert_eq!(coordinator.refresh_entries.load(Ordering::SeqCst), entries);
            assert_eq!(refresh_grant_count(&state), refreshes);
            assert_eq!(strategy.observations.load(Ordering::SeqCst), observations);
            assert_eq!(
                store.load(&target.token_key().unwrap()).await.unwrap(),
                Some(expired.clone())
            );
        }
        // Bound to this exact profile, the verified refresh runs under it.
        *strategy.egress.lock() = Some(profile);
        assert_eq!(
            required
                .stored_bearer_token(&target)
                .await
                .unwrap()
                .as_deref(),
            Some("access-token")
        );
        *strategy.egress.lock() = None;

        // The same subject: published, still bound to it.
        republish_stored_tokens(&authority, store.as_ref(), &target, expire).await;
        assert_eq!(
            authority
                .stored_bearer_token(&target)
                .await
                .unwrap()
                .as_deref(),
            Some("access-token")
        );
        let refreshed = store
            .load(&target.token_key().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(refreshed.account_id.as_deref(), Some("subject-7"));
        assert!(refreshed.expires_at.unwrap() > Utc::now());
    }
}

#[tokio::test]
async fn unverified_grant_has_no_account_through_login_refresh_and_relogin() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let strategy = SelectionStrategy::new("subject-7");
    let authority = FixtureAuthority::with_strategy(
        store.clone(),
        recording_browser(state.clone()),
        test_auth_lease(),
        strategy.clone(),
    );
    let target = mode_target(&base, McpOAuthAccountSelection::Unverified);
    let (_start, callback) = admit_and_authorize(&authority, authority.browser.as_ref(), &target)
        .await
        .unwrap();
    let completed = authority.login_complete(&target, callback).await.unwrap();
    assert_eq!(completed.account_id, None);
    assert_eq!(
        completed.account_verification,
        AccountVerification::Unverified
    );
    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.account_id, None);
    assert_eq!(
        meerkat_auth_core::connector_oauth::McpCredentialBinding::from_tokens(&stored)
            .unwrap()
            .verification,
        AccountVerification::Unverified
    );

    // Refresh keeps it unverified: no account is observed or invented.
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
    let refreshed = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.account_id, None);
    assert!(refreshed.expires_at.unwrap() > Utc::now());
    assert_eq!(strategy.preflights.load(Ordering::SeqCst), 0);
    assert_eq!(strategy.observations.load(Ordering::SeqCst), 0);
    assert_eq!(userinfo_or_openid_requests(&state), 0);

    // Re-login over an occupied unverified slot needs an explicit
    // disconnect, refused before any network I/O.
    let requests = state.request_paths.lock().len();
    assert!(matches!(
        authority
            .login_start(&target, "http://127.0.0.1:1/mcp/oauth/callback", None)
            .await,
        Err(McpOAuthError::DisconnectRequired { .. })
    ));
    assert_eq!(state.request_paths.lock().len(), requests);
    authority.logout(&target).await.unwrap();
    authority.interactive_login(&target, None).await.unwrap();
}

#[tokio::test]
async fn absent_account_evidence_never_satisfies_an_account_dependent_target() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = FixtureAuthority::with_strategy(
        store.clone(),
        recording_browser(state.clone()),
        test_auth_lease(),
        SelectionStrategy::new("subject-7"),
    );
    let unverified = mode_target(&base, McpOAuthAccountSelection::Unverified);
    authority
        .interactive_login(&unverified, None)
        .await
        .unwrap();
    let grant = store
        .load(&unverified.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    let known = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("subject-7")
        .unwrap();
    let discover = mode_target(&base, McpOAuthAccountSelection::Discover);
    for target in [&known, &discover] {
        // The resource-bound grant is usable for its own target, but no
        // account-dependent target ever materializes it ...
        assert_eq!(authority.stored_bearer_token(target).await.unwrap(), None);
        // ... even if its bytes were placed into that target's slot.
        let key = target.token_key().unwrap();
        let placed = authority
            .publish_login_tokens_via_lease(target, &key, &grant)
            .unwrap();
        store
            .save(&meerkat_core::AdmissionGuard::none(), &key, &placed)
            .await
            .unwrap();
        assert!(matches!(
            authority.stored_bearer_token(target).await,
            Err(McpOAuthError::Verification(
                ConnectorOAuthRefusal::AccountMismatch
            ))
        ));
        store
            .clear(&meerkat_core::AdmissionGuard::none(), &key)
            .await
            .unwrap();
    }
    assert_eq!(
        authority
            .stored_bearer_token(&unverified)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
}

#[tokio::test]
async fn empty_slot_logout_retires_pending_attempt_before_a_delayed_completion() {
    for selection in [
        McpOAuthAccountSelection::Discover,
        McpOAuthAccountSelection::Unverified,
    ] {
        let (base, state) = spawn_oauth_fixture().await;
        let store = Arc::new(EphemeralTokenStore::new());
        let authority = FixtureAuthority::with_strategy(
            store.clone(),
            recording_browser(state.clone()),
            test_auth_lease(),
            SelectionStrategy::new("subject-7"),
        );
        let target = mode_target(&base, selection);
        let (_start, callback) =
            admit_and_authorize(&authority, authority.browser.as_ref(), &target)
                .await
                .unwrap();
        assert!(authority.pending_attempt(&target).unwrap().is_some());
        assert!(store.list().await.unwrap().is_empty(), "the slot is empty");

        authority.logout(&target).await.unwrap();
        assert!(authority.pending_attempt(&target).unwrap().is_none());

        // The callback admitted before the disconnect cannot repopulate it.
        assert!(matches!(
            authority.login_complete(&target, callback).await,
            Err(McpOAuthError::Flow(OAuthFlowError::Missing))
        ));
        assert!(store.list().await.unwrap().is_empty());
        assert!(
            state
                .token_requests
                .lock()
                .iter()
                .all(|request| request["grant_type"] != "authorization_code"),
            "the retired attempt's code is never exchanged"
        );
    }
}

#[tokio::test]
async fn joined_attempts_reuse_their_preflight_or_are_retired() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let strategy = SelectionStrategy::new("subject-7");
    let authority = FixtureAuthority::with_strategy(
        store.clone(),
        recording_browser(state.clone()),
        test_auth_lease(),
        strategy.clone(),
    );
    let target = mode_target(&base, McpOAuthAccountSelection::Discover);
    let redirect = "http://127.0.0.1:1/mcp/oauth/callback";
    let started = authority
        .login_start(&target, redirect, None)
        .await
        .unwrap();
    assert_eq!(started.disposition, McpOAuthLoginDisposition::Started);
    assert_eq!(strategy.preflights.load(Ordering::SeqCst), 1);

    // A join reuses this attempt's retained preflight: no second preflight,
    // registration or attempt.
    let joined = authority
        .login_start(&target, redirect, None)
        .await
        .unwrap();
    assert_eq!(joined.disposition, McpOAuthLoginDisposition::Joined);
    assert_eq!(joined.state, started.state);
    assert_eq!(strategy.preflights.load(Ordering::SeqCst), 1);
    assert_eq!(state.registration_requests.lock().len(), 1);
    authority.login_cancel(&target, &started).unwrap();

    // An attempt admitted without this process's preflight (for example
    // restored from before a restart) is retired, never joined: the next
    // start admits a fresh, preflighted attempt.
    let credential_identity: meerkat_core::AuthCredentialIdentity =
        target.auth_binding_ref().unwrap().into();
    let descriptor: ConnectorOAuthDescriptor =
        meerkat_auth_core::connector_oauth::ConnectorOAuthParameters {
            issuer: base.clone(),
            client: "client-123".into(),
            resource: format!("{base}/mcp"),
            redirect_uri: redirect.into(),
            scopes: ["mcp.read".to_owned()].into(),
            expected_account: meerkat_auth_core::connector_oauth::AccountSelection::Discover,
            strategy_id: "test-selection-evidence".into(),
            client_auth_profile: None,
            protocol: None,
        }
        .try_into()
        .unwrap();
    let unreceipted = meerkat_auth_core::oauth_flow::OAuthFlowAuthority::start(
        authority.flows.as_ref(),
        credential_identity,
        descriptor.into(),
        redirect.into(),
        "v".repeat(64),
    )
    .unwrap();
    let fresh = authority
        .login_start(&target, redirect, None)
        .await
        .unwrap();
    assert_eq!(fresh.disposition, McpOAuthLoginDisposition::Started);
    assert_ne!(fresh.state, unreceipted);
    assert_eq!(strategy.preflights.load(Ordering::SeqCst), 2);
    assert_eq!(
        authority
            .pending_attempt(&target)
            .unwrap()
            .unwrap()
            .attempt_ref,
        OAuthBrowserActionRef::project(&fresh.state)
    );
    authority.login_cancel(&target, &fresh).unwrap();
}

// --- Pending login: borrowed wait and joined close -------------------------

async fn started_loopback_login(
    authority: &McpOAuthAuthority,
    target: &McpServerIdentity,
) -> McpOAuthPendingLogin {
    let McpOAuthLoopbackBegin::Started(pending) =
        authority.begin_loopback_login(target, None).await.unwrap()
    else {
        panic!("the loopback login admits the attempt");
    };
    pending
}

/// An accepted connection to the callback listener whose request headers
/// never finish.
async fn held_callback_connection(start: &McpOAuthLoginStart) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;
    let address = start
        .redirect_uri
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .unwrap()
        .to_owned();
    let mut peer = tokio::net::TcpStream::connect(address).await.unwrap();
    peer.write_all(b"GET /held HTTP/1.1\r\nHost: fixture\r\n")
        .await
        .unwrap();
    peer
}

async fn assert_callback_binding_retired(start: &McpOAuthLoginStart) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while Client::new()
        .get(format!(
            "{}?code=x&state={}",
            start.redirect_uri, start.state
        ))
        .send()
        .await
        .is_ok()
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the callback binding was not retired"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// After an observed retirement or consumption, a later login for the same
/// target admits a fresh attempt instead of joining the old one.
async fn assert_fresh_continuation(
    authority: &McpOAuthAuthority,
    target: &McpServerIdentity,
    previous: &McpOAuthLoginStart,
) {
    let fresh = started_loopback_login(authority, target).await;
    assert_eq!(fresh.start().disposition, McpOAuthLoginDisposition::Started);
    assert_ne!(fresh.start().state, previous.state);
    let _closed = fresh.close().await;
}

/// Poll `future` once and require it to be pending.
async fn poll_once_pending<F: std::future::Future + Unpin>(future: &mut F) {
    futures::future::poll_fn(|cx| {
        assert!(std::future::Future::poll(std::pin::Pin::new(&mut *future), cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
}

#[tokio::test]
async fn close_retires_the_attempt_before_its_joined_drain() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "close-before-drain");
    let pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    let _peer = held_callback_connection(&start).await;

    let mut closing = Box::pin(pending.close());
    // First poll: the retirement ran and the listener's join is pending.
    poll_once_pending(&mut closing).await;
    assert_attempt_retired(&authority, &target, &start).await;

    let closed = closing.await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
        "{closed:?}"
    );
    assert!(
        matches!(&closed.listener, McpOAuthListenerCleanup::Joined(receipt) if !receipt.undelivered_callback),
        "{closed:?}"
    );
    assert_callback_binding_retired(&start).await;
    assert!(state.token_requests.lock().is_empty());
    assert!(store.list().await.unwrap().is_empty());
    assert_fresh_continuation(&authority, &target, &start).await;
}

/// The defect this closes: a cancel abandoned while the listener drains
/// must already have retired the attempt.
#[tokio::test]
async fn dropping_a_polled_close_during_its_drain_keeps_the_retirement() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "close-polled-dropped");
    let pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    let _peer = held_callback_connection(&start).await;

    let mut closing = Box::pin(pending.close());
    poll_once_pending(&mut closing).await;
    drop(closing);

    assert_attempt_retired(&authority, &target, &start).await;
    assert_callback_binding_retired(&start).await;
    assert_fresh_continuation(&authority, &target, &start).await;
}

/// A close future that was never polled ran nothing: the pending login's
/// own `Drop` retires the attempt and signals the listener, with no receipt.
#[tokio::test]
async fn dropping_a_never_polled_close_retires_through_drop() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "close-never-polled");
    let pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();

    let closing = pending.close();
    drop(closing);

    assert_attempt_retired(&authority, &target, &start).await;
    assert_callback_binding_retired(&start).await;
    assert_fresh_continuation(&authority, &target, &start).await;
}

/// A loopback authority whose flow owner persists through `runtime_store`.
/// Dropping the store makes every later flow persistence fail.
fn persistent_flow_authority(
    runtime_store: &Arc<dyn meerkat_runtime::store::RuntimeStore>,
) -> McpOAuthAuthority {
    let auth = test_auth_lease();
    let flows = Arc::new(
        RuntimeOAuthFlowHandle::new_with_persistent_store_and_auth_lease(
            MCP_INTERACTIVE_LOGIN_TIMEOUT,
            auth.lifecycle,
            runtime_store,
        ),
    );
    McpOAuthAuthority::with_http(
        ProviderAuthPersistence::new(
            Arc::new(EphemeralTokenStore::new()),
            Arc::new(InMemoryCoordinator::new()),
        ),
        no_redirect_client(),
        auth.generated,
    )
    .with_interactive_strategy(flows, Arc::new(FixtureAccountStrategy))
    .unwrap()
}

#[tokio::test]
async fn a_failed_attempt_retirement_is_reported_beside_the_joined_listener() {
    use meerkat_runtime::store::{RuntimeStore, memory::InMemoryRuntimeStore};
    let (base, _state) = spawn_oauth_fixture().await;
    let target = split_target(&base, "retirement-fails");

    let runtime_store: Arc<dyn RuntimeStore> = Arc::new(InMemoryRuntimeStore::new());
    let authority = persistent_flow_authority(&runtime_store);
    let pending = started_loopback_login(&authority, &target).await;
    drop(runtime_store);
    let closed = pending.close().await;
    // No fabricated success: the retirement failure stays an error, and the
    // listener cleanup still ran and was joined.
    assert!(
        matches!(
            closed.attempt,
            McpOAuthAttemptCleanup::RetirementFailed(McpOAuthError::Flow(_))
        ),
        "{closed:?}"
    );
    assert!(
        matches!(closed.listener, McpOAuthListenerCleanup::Joined(_)),
        "{closed:?}"
    );

    // The legacy projection returns the retirement failure, and still
    // retires the listener.
    let runtime_store: Arc<dyn RuntimeStore> = Arc::new(InMemoryRuntimeStore::new());
    let authority = persistent_flow_authority(&runtime_store);
    let pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    drop(runtime_store);
    assert!(matches!(
        pending.cancel().await,
        Err(McpOAuthError::Flow(_))
    ));
    assert_callback_binding_retired(&start).await;
}

#[tokio::test]
async fn dropped_borrowed_wait_then_close_counts_a_late_callback() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "wait-dropped");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;

    // Abandon an active wait: the pending login keeps its listener.
    assert!(
        tokio::time::timeout(Duration::from_millis(50), pending.complete_until(far))
            .await
            .is_err()
    );
    // The browser's callback arrives after the wait was abandoned.
    follow_authorize(&start.authorize_url).await;

    let closed = pending.close().await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
        "{closed:?}"
    );
    assert!(
        matches!(&closed.listener, McpOAuthListenerCleanup::Joined(receipt) if receipt.undelivered_callback),
        "{closed:?}"
    );
    assert!(!format!("{closed:?}").contains("fixture-code"));
    assert_attempt_retired(&authority, &target, &start).await;
    assert!(state.token_requests.lock().is_empty());
    assert!(store.list().await.unwrap().is_empty());
    assert_fresh_continuation(&authority, &target, &start).await;
}

/// The borrowed wait's strict deadline: an already-passed deadline wins
/// over a queued callback, which stays undelivered.
#[tokio::test]
async fn complete_until_an_elapsed_deadline_leaves_a_queued_callback_undelivered() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "deadline-first");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    follow_authorize(&start.authorize_url).await;

    let waited = pending
        .complete_until(tokio::time::Instant::now())
        .await
        .unwrap_err();
    assert!(
        matches!(waited, McpOAuthError::Callback { .. }),
        "{waited:?}"
    );
    assert!(state.token_requests.lock().is_empty());
    let closed = pending.close().await;
    assert!(
        matches!(&closed.listener, McpOAuthListenerCleanup::Joined(receipt) if receipt.undelivered_callback),
        "{closed:?}"
    );
    assert!(matches!(closed.attempt, McpOAuthAttemptCleanup::Retired));
}

/// The legacy tie: after the strict borrowed wait joins the drain without
/// delivering its queued callback, the zero-window consuming wait must
/// poll that callback first and complete through the cached successful join.
#[tokio::test]
async fn complete_with_a_zero_window_keeps_the_legacy_poll_first_tie() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "legacy-poll-first");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    follow_authorize(&start.authorize_url).await;

    let waited = pending.complete_until(tokio::time::Instant::now()).await;
    assert!(
        matches!(waited, Err(McpOAuthError::Callback { .. })),
        "{waited:?}"
    );
    assert!(state.token_requests.lock().is_empty());

    pending
        .complete(Duration::ZERO)
        .await
        .expect("the queued callback and cached drain are ready on the first poll");
    assert_eq!(state.token_requests.lock().len(), 1);
    assert_attempt_retired(&authority, &target, &start).await;
}

/// Pre-commit barrier: the completion is dropped while the token endpoint
/// holds the exchange. Its own retire guard retires the attempt and nothing
/// is published locally; the provider may still have issued a token.
#[tokio::test]
async fn dropping_complete_until_at_the_token_exchange_publishes_nothing() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "exchange-dropped");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    state.pause_code_exchange.store(true, Ordering::SeqCst);
    let browser = tokio::spawn({
        let url = start.authorize_url.clone();
        async move { follow_authorize(&url).await }
    });

    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;
    tokio::select! {
        completed = pending.complete_until(far) => {
            panic!("the held exchange cannot complete: {completed:?}");
        }
        () = state.code_exchange_started.notified() => {}
    }
    state.code_exchange_release.notify_one();
    browser.await.unwrap();
    assert_eq!(state.token_requests.lock().len(), 1);
    assert!(store.list().await.unwrap().is_empty());

    let closed = pending.close().await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
        "the guard's recorded retirement: {closed:?}"
    );
    assert!(
        matches!(&closed.listener, McpOAuthListenerCleanup::Joined(receipt) if !receipt.undelivered_callback),
        "{closed:?}"
    );
    assert!(!format!("{closed:?}").contains("fixture-code"));
    assert_attempt_retired(&authority, &target, &start).await;
    assert!(store.list().await.unwrap().is_empty());
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");
    assert_fresh_continuation(&authority, &target, &start).await;
}

/// Holds the first credential save until released.
struct PausedSaveStore {
    inner: Arc<EphemeralTokenStore>,
    pause: AtomicBool,
    save_started: Notify,
    save_release: Notify,
    saved: Notify,
}

#[async_trait]
impl TokenStore for PausedSaveStore {
    async fn load(
        &self,
        key: &TokenKey,
    ) -> Result<Option<PersistedTokens>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.load(key).await
    }

    async fn save(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
        tokens: &PersistedTokens,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        if self.pause.swap(false, Ordering::SeqCst) {
            self.save_started.notify_one();
            self.save_release.notified().await;
        }
        let saved = self.inner.save(fence, key, tokens).await;
        self.saved.notify_one();
        saved
    }

    async fn clear(
        &self,
        fence: &meerkat_core::AdmissionGuard,
        key: &TokenKey,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.clear(fence, key).await
    }

    async fn list(&self) -> Result<Vec<TokenKey>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.list().await
    }

    fn backend_name(&self) -> &'static str {
        "paused-save"
    }
}

/// Paired post-consume barrier: the completion is dropped after the flow
/// owner consumed the attempt and while the credential save is held. The
/// commit's owner still finishes after the waiter is gone; the close reports
/// the outcome as unobserved rather than as a rollback or a retirement.
#[tokio::test]
async fn dropping_complete_until_after_consume_lets_the_commit_owner_finish() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let paused = Arc::new(PausedSaveStore {
        inner: inner.clone(),
        pause: AtomicBool::new(true),
        save_started: Notify::new(),
        save_release: Notify::new(),
        saved: Notify::new(),
    });
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(paused.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        no_redirect_client(),
        test_auth_lease(),
    );
    let target = split_target(&base, "commit-owner-finishes");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    let browser = tokio::spawn({
        let url = start.authorize_url.clone();
        async move { follow_authorize(&url).await }
    });

    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;
    tokio::select! {
        completed = pending.complete_until(far) => {
            panic!("the held save cannot complete: {completed:?}");
        }
        () = paused.save_started.notified() => {}
    }
    // Only the waiter was dropped. Release the commit owner's save.
    let saved = paused.saved.notified();
    paused.save_release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), saved)
        .await
        .expect("the commit owner finishes its save after the waiter dropped");
    browser.await.unwrap();
    assert_eq!(inner.list().await.unwrap().len(), 1);
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");

    let closed = pending.close().await;
    assert!(
        matches!(
            closed.attempt,
            McpOAuthAttemptCleanup::Absent {
                completion_unobserved: true
            }
        ),
        "{closed:?}"
    );
    assert!(matches!(
        closed.listener,
        McpOAuthListenerCleanup::Joined(_)
    ));
    assert!(!format!("{closed:?}").contains("fixture-code"));
    assert_eq!(inner.list().await.unwrap().len(), 1);
}

// --- Pending login: wake on confirmed retirement ----------------------------

/// A wake regression must fail, not hang: every waited future is bounded.
async fn bounded<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .expect("the wait was not woken in time")
}

/// Two request-scoped authorities over ONE flow owner, as RPC builds a host
/// service per request: a retirement through either must wake the other's
/// wait.
fn shared_flow_authorities(
    runtime_store: &Arc<dyn meerkat_runtime::store::RuntimeStore>,
) -> (McpOAuthAuthority, McpOAuthAuthority) {
    let auth = test_auth_lease();
    let flows = Arc::new(
        RuntimeOAuthFlowHandle::new_with_persistent_store_and_auth_lease(
            MCP_INTERACTIVE_LOGIN_TIMEOUT,
            auth.lifecycle,
            runtime_store,
        ),
    );
    let persistence = ProviderAuthPersistence::new(
        Arc::new(EphemeralTokenStore::new()),
        Arc::new(InMemoryCoordinator::new()),
    );
    let wrapper = || {
        McpOAuthAuthority::with_http(
            persistence.clone(),
            no_redirect_client(),
            auth.generated.clone(),
        )
        .with_interactive_strategy(flows.clone(), Arc::new(FixtureAccountStrategy))
        .unwrap()
    };
    (wrapper(), wrapper())
}

fn memory_runtime_store() -> Arc<dyn meerkat_runtime::store::RuntimeStore> {
    Arc::new(meerkat_runtime::store::memory::InMemoryRuntimeStore::new())
}

#[tokio::test]
async fn cancel_by_reference_through_another_authority_wakes_the_borrowed_wait() {
    let (base, state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (waiter, canceller) = shared_flow_authorities(&runtime_store);
    let target = split_target(&base, "wake-borrowed");
    let mut pending = started_loopback_login(&waiter, &target).await;
    let start = pending.start().clone();
    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;

    let (waited, cancelled) = bounded(async {
        tokio::join!(pending.complete_until(far), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let attempt = canceller.pending_attempt(&target).unwrap().unwrap();
            canceller.cancel_attempt_by_ref(&target, attempt.attempt_ref.as_str())
        })
    })
    .await;
    cancelled.unwrap();
    assert!(
        matches!(
            waited,
            Err(McpOAuthError::AttemptRetired { cleanup: None, .. })
        ),
        "{waited:?}"
    );
    // The listener stayed with the login for its joined close.
    let closed = pending.close().await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
        "{closed:?}"
    );
    assert!(
        matches!(closed.listener, McpOAuthListenerCleanup::Joined(_)),
        "{closed:?}"
    );
    assert_callback_binding_retired(&start).await;
    assert_eq!(waiter.pending_attempt(&target).unwrap(), None);
    assert!(state.token_requests.lock().is_empty());
    assert_fresh_continuation(&waiter, &target, &start).await;
}

#[tokio::test]
async fn cancel_by_state_wakes_the_consuming_wait_with_its_joined_receipt() {
    let (base, state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (waiter, canceller) = shared_flow_authorities(&runtime_store);
    let target = split_target(&base, "wake-consuming");
    let pending = started_loopback_login(&waiter, &target).await;
    let start = pending.start().clone();

    let (waited, cancelled) = bounded(async {
        tokio::join!(pending.complete(MCP_INTERACTIVE_LOGIN_TIMEOUT), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            canceller.cancel_attempt(&target, &start.state)
        })
    })
    .await;
    cancelled.unwrap();
    match waited {
        Err(McpOAuthError::AttemptRetired {
            cleanup: Some(closed),
            ..
        }) => {
            assert!(
                matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
                "{closed:?}"
            );
            assert!(
                matches!(closed.listener, McpOAuthListenerCleanup::Joined(_)),
                "{closed:?}"
            );
        }
        other => panic!("expected the retired wait with its receipt, got {other:?}"),
    }
    assert_callback_binding_retired(&start).await;
    assert!(state.token_requests.lock().is_empty());
}

#[tokio::test]
async fn a_cancel_handle_from_another_task_retires_and_wakes() {
    let (base, _state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (authority, _) = shared_flow_authorities(&runtime_store);
    let target = split_target(&base, "wake-handle");
    let mut pending = started_loopback_login(&authority, &target).await;
    let handle = pending.cancel_handle();
    assert!(!format!("{handle:?}").contains(&pending.start().state));
    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        handle.cancel()
    });
    let waited = bounded(pending.complete_until(far)).await;
    canceller.await.unwrap().unwrap();
    assert!(
        matches!(waited, Err(McpOAuthError::AttemptRetired { .. })),
        "{waited:?}"
    );
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
    let closed = pending.close().await;
    assert!(matches!(closed.attempt, McpOAuthAttemptCleanup::Retired));
}

/// A retirement confirmed before the wait starts is not lost: the wait
/// observes it at once.
#[tokio::test]
async fn a_retirement_before_the_wait_is_observed_by_the_wait() {
    let (base, _state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (waiter, canceller) = shared_flow_authorities(&runtime_store);
    let target = split_target(&base, "wake-early");
    let mut pending = started_loopback_login(&waiter, &target).await;
    let start = pending.start().clone();
    canceller.cancel_attempt(&target, &start.state).unwrap();
    let waited = tokio::time::timeout(
        Duration::from_secs(5),
        pending.complete_until(tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT),
    )
    .await
    .expect("the wait observes the earlier retirement");
    assert!(
        matches!(waited, Err(McpOAuthError::AttemptRetired { .. })),
        "{waited:?}"
    );
    let closed = pending.close().await;
    assert!(matches!(
        closed.listener,
        McpOAuthListenerCleanup::Joined(_)
    ));
}

/// A failed or absent cancellation wakes nothing: no retirement was
/// confirmed, so the wait keeps waiting.
#[tokio::test]
async fn failed_and_absent_cancellations_wake_nothing() {
    let (base, _state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (waiter, canceller) = shared_flow_authorities(&runtime_store);
    let target = split_target(&base, "wake-absent");
    let mut pending = started_loopback_login(&waiter, &target).await;

    assert!(matches!(
        canceller.cancel_attempt_by_ref(&target, "oauth-action:0000"),
        Err(McpOAuthError::Flow(OAuthFlowError::Missing))
    ));
    let waited = pending
        .complete_until(tokio::time::Instant::now() + Duration::from_millis(100))
        .await;
    assert!(
        matches!(waited, Err(McpOAuthError::Callback { .. })),
        "an absent cancellation is not a retirement: {waited:?}"
    );
    let _closed = pending.close().await;

    // A retirement the flow owner refuses (its store is gone) is a typed
    // failure and wakes nothing either.
    let runtime_store = memory_runtime_store();
    let (waiter, canceller) = shared_flow_authorities(&runtime_store);
    let target = split_target(&base, "wake-failed");
    let mut pending = started_loopback_login(&waiter, &target).await;
    let start = pending.start().clone();
    drop(runtime_store);
    assert!(matches!(
        canceller.cancel_attempt(&target, &start.state),
        Err(McpOAuthError::Flow(_))
    ));
    let waited = pending
        .complete_until(tokio::time::Instant::now() + Duration::from_millis(100))
        .await;
    assert!(
        matches!(waited, Err(McpOAuthError::Callback { .. })),
        "a failed retirement is not a retirement: {waited:?}"
    );
    let _closed = pending.close().await;
}

/// The callback was delivered and the exchange is held; a retirement then
/// wins before the consume: nothing is published and the code is not
/// replayed.
#[tokio::test]
async fn a_retirement_during_the_held_exchange_wins_before_the_consume() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "retire-during-exchange");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    state.pause_code_exchange.store(true, Ordering::SeqCst);
    let browser = tokio::spawn({
        let url = start.authorize_url.clone();
        async move { follow_authorize(&url).await }
    });
    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;
    let (completed, ()) = tokio::join!(pending.complete_until(far), async {
        state.code_exchange_started.notified().await;
        authority.cancel_attempt(&target, &start.state).unwrap();
        state.code_exchange_release.notify_one();
    });
    browser.await.unwrap();
    assert!(completed.is_err(), "{completed:?}");
    assert!(store.list().await.unwrap().is_empty());
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");
    let _closed = pending.close().await;
}

/// The consume wins: a later cancel finds no attempt and reports absence,
/// never a retirement; the credential stays.
#[tokio::test]
async fn a_consume_before_the_cancel_keeps_the_credential() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "consume-first");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    let browser = tokio::spawn({
        let url = start.authorize_url.clone();
        async move { follow_authorize(&url).await }
    });
    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;
    pending.complete_until(far).await.unwrap();
    browser.await.unwrap();
    assert!(matches!(
        authority.cancel_attempt(&target, &start.state),
        Err(McpOAuthError::Flow(OAuthFlowError::Missing))
    ));
    assert_eq!(store.list().await.unwrap().len(), 1);
    let closed = pending.close().await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Consumed),
        "{closed:?}"
    );
}

// --- Restart after an unclean exit (real process boundary) ------------------

const RESTART_CHILD_STORE: &str = "MEERKAT_MCP_RESTART_CHILD_STORE";
const RESTART_CHILD_BASE: &str = "MEERKAT_MCP_RESTART_CHILD_BASE";

/// The authority and the store it persists through; the store must outlive
/// every flow-owner call.
fn sqlite_flow_authority(
    path: &std::path::Path,
) -> (
    McpOAuthAuthority,
    Arc<dyn meerkat_runtime::store::RuntimeStore>,
) {
    use meerkat_runtime::store::{RuntimeStore, sqlite::SqliteRuntimeStore};
    let store: Arc<dyn RuntimeStore> = Arc::new(SqliteRuntimeStore::new(path).unwrap());
    (persistent_flow_authority(&store), store)
}

/// Child half of the restart test: admit a loopback attempt into the given
/// store, print its reference and exit at once, running no cleanup.
#[tokio::test]
#[ignore = "child process of a_fresh_process_retires_the_persisted_attempt_before_starting"]
async fn restart_child_admits_an_attempt_then_exits_uncleanly() {
    let (Ok(path), Ok(base)) = (
        std::env::var(RESTART_CHILD_STORE),
        std::env::var(RESTART_CHILD_BASE),
    ) else {
        return;
    };
    let (authority, _store) = sqlite_flow_authority(std::path::Path::new(&path));
    let target = split_target(&base, "restart-unclean");
    let pending = started_loopback_login(&authority, &target).await;
    let attempt = authority.pending_attempt(&target).unwrap().unwrap();
    assert_eq!(
        pending.start().disposition,
        McpOAuthLoginDisposition::Started
    );
    println!("ATTEMPT_REF={}", attempt.attempt_ref.as_str());
    std::process::exit(0);
}

/// A process that died with an admitted attempt leaves it persisted. A fresh
/// process reads that reference first, then a start retires it (the fresh
/// process holds no preflight receipt for it) and admits a different one.
#[tokio::test]
async fn a_fresh_process_retires_the_persisted_attempt_before_starting() {
    let (base, _state) = spawn_oauth_fixture().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite");
    // Async, so this runtime keeps serving the fixture the child talks to.
    let output = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "restart_child_admits_an_attempt_then_exits_uncleanly",
            "--ignored",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(RESTART_CHILD_STORE, &path)
        .env(RESTART_CHILD_BASE, &base)
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    // The harness may print the test's name on the same line.
    let old_ref = stdout
        .split_once("ATTEMPT_REF=")
        .and_then(|(_, rest)| rest.lines().next())
        .expect("the child reported its attempt")
        .trim()
        .to_owned();

    let (authority, _store) = sqlite_flow_authority(&path);
    let target = split_target(&base, "restart-unclean");
    // Before any start: the old attempt is still persisted.
    let persisted = authority.pending_attempt(&target).unwrap().unwrap();
    assert_eq!(persisted.attempt_ref.as_str(), old_ref);

    let fresh = started_loopback_login(&authority, &target).await;
    assert_eq!(fresh.start().disposition, McpOAuthLoginDisposition::Started);
    let current = authority.pending_attempt(&target).unwrap().unwrap();
    assert_ne!(current.attempt_ref.as_str(), old_ref);
    assert!(matches!(
        authority.cancel_attempt_by_ref(&target, &old_ref),
        Err(McpOAuthError::Flow(OAuthFlowError::Missing))
    ));
    let _closed = fresh.close().await;
}

// --- Pending login: admission read-back fault and seam-level absence --------

/// The runtime flow owner with three injectable faults: the read-back of an
/// admitted attempt fails, a retirement reports the attempt absent, or a
/// start fails and reports the given admission.
struct FaultInjectingFlows {
    inner: Arc<RuntimeOAuthFlowHandle>,
    fail_admitted_read: std::sync::atomic::AtomicBool,
    expire_reports_missing: std::sync::atomic::AtomicBool,
    failed_start: Mutex<Option<OAuthStartAdmission>>,
}

mod fault_injecting_flows {
    use super::FaultInjectingFlows;
    use meerkat_auth_core::oauth_flow::{
        OAuthBrowserFlowCompletion, OAuthBrowserFlowIdentity, OAuthDeviceFlowRecord,
        OAuthDevicePollLease, OAuthFlowAuthority, OAuthFlowError, OAuthFlowRecord,
        OAuthFlowStartFailure, OAuthProviderIdentity,
    };
    use meerkat_core::AuthCredentialIdentity;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    impl OAuthFlowAuthority for FaultInjectingFlows {
        fn generated_credential_lifecycle(
            &self,
        ) -> Option<meerkat_core::handles::GeneratedAuthLeaseHandle> {
            self.inner.generated_credential_lifecycle()
        }
        fn terminal_flow_state_is_authmachine_owned(&self) -> bool {
            self.inner.terminal_flow_state_is_authmachine_owned()
        }
        fn start(
            &self,
            target: AuthCredentialIdentity,
            provider: OAuthBrowserFlowIdentity,
            redirect_uri: String,
            pkce_verifier: String,
        ) -> Result<String, OAuthFlowError> {
            self.inner
                .start(target, provider, redirect_uri, pkce_verifier)
        }
        fn start_with_admission(
            &self,
            target: AuthCredentialIdentity,
            provider: OAuthBrowserFlowIdentity,
            redirect_uri: String,
            pkce_verifier: String,
        ) -> Result<String, OAuthFlowStartFailure> {
            if let Some(admission) = self.failed_start.lock().clone() {
                return Err(OAuthFlowStartFailure {
                    error: OAuthFlowError::PersistenceFailed {
                        operation: "admit_oauth_browser_flow",
                        detail: "injected start fault".into(),
                    },
                    admission,
                });
            }
            self.inner
                .start_with_admission(target, provider, redirect_uri, pkce_verifier)
        }
        fn start_with_nonce(
            &self,
            target: AuthCredentialIdentity,
            provider: OAuthBrowserFlowIdentity,
            redirect_uri: String,
            pkce_verifier: String,
            nonce: String,
        ) -> Result<String, OAuthFlowError> {
            self.inner
                .start_with_nonce(target, provider, redirect_uri, pkce_verifier, nonce)
        }
        fn verify(
            &self,
            state: &str,
            target: &AuthCredentialIdentity,
            provider: OAuthBrowserFlowIdentity,
            redirect_uri: &str,
        ) -> Result<OAuthFlowRecord, OAuthFlowError> {
            self.inner.verify(state, target, provider, redirect_uri)
        }
        fn consume(
            &self,
            state: &str,
            target: &AuthCredentialIdentity,
            provider: OAuthBrowserFlowCompletion,
            redirect_uri: &str,
        ) -> Result<OAuthFlowRecord, OAuthFlowError> {
            self.inner.consume(state, target, provider, redirect_uri)
        }
        fn admitted_connector_browser_attempt(
            &self,
            state: &str,
            target: &AuthCredentialIdentity,
        ) -> Result<Option<OAuthFlowRecord>, OAuthFlowError> {
            if self.fail_admitted_read.load(Ordering::SeqCst) {
                return Err(OAuthFlowError::PersistenceFailed {
                    operation: "admitted_oauth_browser_flow",
                    detail: "injected read-back fault".into(),
                });
            }
            self.inner.admitted_connector_browser_attempt(state, target)
        }
        fn pending_connector_browser_attempt(
            &self,
            target: &AuthCredentialIdentity,
        ) -> Result<Option<(String, OAuthFlowRecord)>, OAuthFlowError> {
            self.inner.pending_connector_browser_attempt(target)
        }
        fn expire(
            &self,
            state: &str,
            target: &AuthCredentialIdentity,
            provider: OAuthBrowserFlowIdentity,
            redirect_uri: &str,
        ) -> Result<(), OAuthFlowError> {
            if self.expire_reports_missing.load(Ordering::SeqCst) {
                return Err(OAuthFlowError::Missing);
            }
            self.inner.expire(state, target, provider, redirect_uri)
        }
        fn admit_device_code(
            &self,
            target: AuthCredentialIdentity,
            provider: OAuthProviderIdentity,
            device_code: String,
            expires_in: Duration,
        ) -> Result<(), OAuthFlowError> {
            self.inner
                .admit_device_code(target, provider, device_code, expires_in)
        }
        fn verify_device_code(
            &self,
            device_code: &str,
            target: &AuthCredentialIdentity,
            provider: OAuthProviderIdentity,
        ) -> Result<OAuthDeviceFlowRecord, OAuthFlowError> {
            self.inner.verify_device_code(device_code, target, provider)
        }
        fn begin_device_code_poll(
            &self,
            device_code: &str,
            target: &AuthCredentialIdentity,
            provider: OAuthProviderIdentity,
        ) -> Result<OAuthDevicePollLease, OAuthFlowError> {
            self.inner
                .begin_device_code_poll(device_code, target, provider)
        }
    }
}

fn fault_injecting_authority(
    runtime_store: &Arc<dyn meerkat_runtime::store::RuntimeStore>,
) -> (McpOAuthAuthority, Arc<FaultInjectingFlows>) {
    let auth = test_auth_lease();
    let flows = Arc::new(FaultInjectingFlows {
        inner: Arc::new(
            RuntimeOAuthFlowHandle::new_with_persistent_store_and_auth_lease(
                MCP_INTERACTIVE_LOGIN_TIMEOUT,
                auth.lifecycle,
                runtime_store,
            ),
        ),
        fail_admitted_read: std::sync::atomic::AtomicBool::new(false),
        expire_reports_missing: std::sync::atomic::AtomicBool::new(false),
        failed_start: Mutex::new(None),
    });
    let authority = McpOAuthAuthority::with_http(
        ProviderAuthPersistence::new(
            Arc::new(EphemeralTokenStore::new()),
            Arc::new(InMemoryCoordinator::new()),
        ),
        no_redirect_client(),
        auth.generated,
    )
    .with_interactive_strategy(flows.clone(), Arc::new(FixtureAccountStrategy))
    .unwrap();
    (authority, flows)
}

/// The admitted attempt cannot be read back: the login's own close retires
/// it and joins the listener, and both outcomes come back beside the fault.
#[tokio::test]
async fn an_admission_read_back_fault_retires_the_attempt_and_joins_the_listener() {
    let (base, state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (authority, flows) = fault_injecting_authority(&runtime_store);
    let target = split_target(&base, "read-back-fault");
    flows.fail_admitted_read.store(true, Ordering::SeqCst);
    let begun = authority.begin_loopback_login(&target, None).await;
    flows.fail_admitted_read.store(false, Ordering::SeqCst);
    match begun {
        Err(McpOAuthError::AdmissionReadFailed { read, cleanup, .. }) => {
            assert!(
                matches!(
                    *read,
                    McpOAuthError::Flow(OAuthFlowError::PersistenceFailed { .. })
                ),
                "{read:?}"
            );
            assert!(
                matches!(cleanup.attempt, McpOAuthAttemptCleanup::Retired),
                "{cleanup:?}"
            );
            assert!(
                matches!(cleanup.listener, McpOAuthListenerCleanup::Joined(_)),
                "{cleanup:?}"
            );
        }
        Err(other) => panic!("expected the read-back fault with its cleanup, got {other:?}"),
        Ok(_) => panic!("the read-back fault must not admit a login"),
    }
    // Nothing is stranded: the next login admits a fresh attempt.
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
    let fresh = started_loopback_login(&authority, &target).await;
    assert_eq!(fresh.start().disposition, McpOAuthLoginDisposition::Started);
    let _closed = fresh.close().await;
    assert!(state.token_requests.lock().is_empty());
}

/// At the retirement seam itself, an attempt the flow owner reports absent
/// wakes nothing: absence may be a consume.
#[tokio::test]
async fn an_absent_retirement_at_the_seam_wakes_nothing() {
    let (base, _state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (authority, flows) = fault_injecting_authority(&runtime_store);
    let target = split_target(&base, "seam-absent");
    let mut pending = started_loopback_login(&authority, &target).await;
    let handle = pending.cancel_handle();
    flows.expire_reports_missing.store(true, Ordering::SeqCst);
    assert!(matches!(
        handle.cancel(),
        Err(McpOAuthError::Flow(OAuthFlowError::Missing))
    ));
    let waited = tokio::time::timeout(
        Duration::from_secs(10),
        pending.complete_until(tokio::time::Instant::now() + Duration::from_millis(100)),
    )
    .await
    .expect("the wait ends at its own deadline");
    assert!(
        matches!(waited, Err(McpOAuthError::Callback { .. })),
        "an absent retirement is not a retirement: {waited:?}"
    );
    flows.expire_reports_missing.store(false, Ordering::SeqCst);
    let closed = pending.close().await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
        "{closed:?}"
    );
}

/// A retirement confirmed while no wait is running is still reported by the
/// login's close as a retirement, not as absence.
#[tokio::test]
async fn close_reports_a_confirmed_retirement_no_wait_observed() {
    let (base, _state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (waiter, canceller) = shared_flow_authorities(&runtime_store);
    let target = split_target(&base, "close-after-signal");
    let pending = started_loopback_login(&waiter, &target).await;
    canceller
        .cancel_attempt(&target, &pending.start().state)
        .unwrap();
    let closed = pending.close().await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
        "{closed:?}"
    );
    assert!(matches!(
        closed.listener,
        McpOAuthListenerCleanup::Joined(_)
    ));
}

// ---------------------------------------------------------------------------
// Host egress profile: verified refresh under a required profile.
// ---------------------------------------------------------------------------

use meerkat_auth_core::auth_store::{
    CredentialMutationFn, CredentialMutationOutcome, RefreshCoordinator, RefreshError, RefreshFn,
};
use meerkat_auth_core::http_egress::{
    HttpEgressOrigin, HttpEgressPolicy, HttpEgressProfile, HttpEgressRefusal, HttpEgressUnavailable,
};

/// A required profile that deliberately admits exactly the fixture's own
/// local origin.
fn fixture_egress_profile(base: &str) -> HttpEgressProfile {
    HttpEgressProfile::required(HttpEgressPolicy::new().allow_local(
        HttpEgressOrigin::parse(base).unwrap(),
        ["127.0.0.1".parse().unwrap()],
    ))
}

fn refresh_grant_count(state: &TestState) -> usize {
    state
        .token_requests
        .lock()
        .iter()
        .filter(|request| request["grant_type"] == "refresh_token")
        .count()
}

/// A raw TCP destination that counts every accepted connection.
async fn counting_listener() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let arrivals = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&arrivals);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    (port, arrivals)
}

/// The in-memory coordinator, counting refresh entries so a test knows when
/// a second reader has joined the in-flight refresh.
#[derive(Default)]
struct EntryCountingCoordinator {
    inner: InMemoryCoordinator,
    refresh_entries: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl RefreshCoordinator for EntryCountingCoordinator {
    async fn with_exclusive_mutation(
        &self,
        key: TokenKey,
        mutation_fn: CredentialMutationFn,
    ) -> Result<CredentialMutationOutcome, meerkat_auth_core::auth_store::CredentialMutationError>
    {
        self.inner.with_exclusive_mutation(key, mutation_fn).await
    }

    async fn with_refresh(
        &self,
        key: TokenKey,
        refresh_fn: RefreshFn,
    ) -> Result<PersistedTokens, RefreshError> {
        self.refresh_entries.fetch_add(1, Ordering::SeqCst);
        self.inner.with_refresh(key, refresh_fn).await
    }
}

impl FixtureAuthority {
    fn with_http_egress(mut self, profile: &HttpEgressProfile) -> Self {
        self.native = self.native.with_http_egress(profile);
        self
    }
}

/// One coordinated refresh, joined by a second expired reader. The verified
/// UserInfo endpoint the bound strategy discovers is outside the required
/// profile (another port): both readers get the same typed refusal from the
/// one shared result, with one refresh request, no arrival at the refused
/// endpoint and the credential unchanged.
#[tokio::test]
async fn coalesced_readers_share_the_typed_userinfo_egress_refusal() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    let profile = fixture_egress_profile(&base);
    let store = Arc::new(EphemeralTokenStore::new());
    let coordinator = Arc::new(EntryCountingCoordinator::default());
    let authority = FixtureAuthority::with_strategy_over(
        ProviderAuthPersistence::new(store.clone(), coordinator.clone()),
        recording_browser(state.clone()),
        test_auth_lease(),
        Arc::new(
            meerkat_auth_core::mcp_oauth::OidcUserInfoAccountStrategy::new()
                .with_http_egress(&profile),
        ),
    )
    .with_http_egress(&profile);
    let target = McpServerIdentity::from_server_config("oidc", format!("{base}/mcp"))
        .with_expected_account("oidc-subject-7")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    let expired = republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;

    let (refused_port, refused_arrivals) = counting_listener().await;
    *state.userinfo_endpoint_override.lock() =
        Some(format!("http://127.0.0.1:{refused_port}/userinfo"));
    state.pause_refresh.store(true, Ordering::SeqCst);
    let read = |authority: FixtureAuthority, target: McpServerIdentity| {
        tokio::spawn(async move { authority.stored_bearer_token(&target).await })
    };
    let first = read(authority.clone(), target.clone());
    bounded(state.refresh_started.notified()).await;
    let joined = read(authority.clone(), target.clone());
    // The joined reader has entered the coordinator, which shares the one
    // in-flight refresh with it.
    bounded(async {
        while coordinator.refresh_entries.load(Ordering::SeqCst) < 2 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    state.pause_refresh.store(false, Ordering::SeqCst);
    state.refresh_release.notify_one();

    for (reader, result) in [
        ("refresh owner", bounded(first).await.unwrap()),
        ("joined reader", bounded(joined).await.unwrap()),
    ] {
        assert!(
            matches!(
                result,
                Err(McpOAuthError::EgressRefused {
                    refusal: HttpEgressRefusal::PortNotAdmitted,
                    ..
                })
            ),
            "{reader}: {result:?}"
        );
    }
    assert_eq!(refresh_grant_count(&state), 1);
    assert_eq!(refused_arrivals.load(Ordering::SeqCst), 0);
    assert_eq!(
        store.load(&target.token_key().unwrap()).await.unwrap(),
        Some(expired)
    );
}

// --- Registered https callback (#1808) ----------------------------------------

/// The host's registered callback base. The authorization server's redirect
/// to it is never followed here: the host delivers the callback directly.
const REGISTERED_BASE: &str = "https://host.example/mcp/oauth/callback";

fn registered_base() -> McpRegisteredRedirectBase {
    McpRegisteredRedirectBase::parse(REGISTERED_BASE).unwrap()
}

fn registered_callback(
    start: &McpOAuthLoginStart,
    state: &str,
    host_attempt_handle: &str,
) -> McpOAuthRegisteredCallback {
    McpOAuthRegisteredCallback {
        redirect_uri: start.redirect_uri.clone(),
        state: state.to_owned(),
        code: "fixture-code".to_owned(),
        iss: None,
        host_attempt_handle: host_attempt_handle.to_owned(),
    }
}

fn handle_of(start: &McpOAuthLoginStart) -> String {
    start
        .host_attempt_handle
        .clone()
        .expect("a registered start returns the host handle")
}

fn is_custody_refusal(result: &Result<impl std::fmt::Debug, McpOAuthError>) -> bool {
    matches!(result, Err(McpOAuthError::RemoteCustodyRequired { .. }))
}

#[tokio::test]
async fn registered_https_callback_completes_once_from_host_custody() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "registered-success");
    let redirect = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    assert_eq!(
        redirect
            .strip_prefix(&format!("{REGISTERED_BASE}/"))
            .map(|segment| segment.contains('/')),
        Some(false),
        "one path segment under the base: {redirect}"
    );

    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .expect("a registered start is admitted");
    assert_eq!(start.disposition, McpOAuthLoginDisposition::Started);
    assert_eq!(start.redirect_uri, redirect);
    let handle = handle_of(&start);
    assert_ne!(handle, start.state, "the handle is not the state");
    let pending = authority.pending_attempt(&target).unwrap().unwrap();
    assert_eq!(pending.attempt_ref, start.attempt_ref());
    let start_debug = format!("{start:?}");
    assert!(
        !start_debug.contains(&handle),
        "Debug must redact the handle"
    );
    assert!(
        !start_debug.contains(&start.state),
        "Debug must redact the state"
    );
    let registration = state.registration_requests.lock()[0].clone();
    assert_eq!(registration["application_type"], "web");
    assert_eq!(registration["redirect_uris"], serde_json::json!([redirect]));
    assert_eq!(registration["token_endpoint_auth_method"], "none");
    assert!(
        start
            .authorize_url
            .contains(&format!("redirect_uri={}", urlencoding::encode(&redirect))),
        "the authorize request names the registered redirect"
    );

    let callback = registered_callback(&start, &start.state, &handle);
    let callback_debug = format!("{callback:?}");
    for secret in [handle.as_str(), start.state.as_str(), "fixture-code"] {
        assert!(!callback_debug.contains(secret), "Debug leaked {secret:?}");
    }
    let complete = authority
        .login_complete_registered(&target, callback.clone())
        .await
        .expect("the host's own callback completes");
    assert_eq!(complete.account_id.as_deref(), Some("fixture-account-42"));
    let token_requests = state.token_requests.lock().clone();
    assert_eq!(token_requests.len(), 1);
    assert_eq!(token_requests[0]["redirect_uri"], redirect.as_str());
    assert!(token_requests[0].get("client_secret").is_none());
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token"),
        "the credential lands under the same server identity"
    );

    let replay = authority.login_complete_registered(&target, callback).await;
    assert!(
        matches!(replay, Err(McpOAuthError::Flow(OAuthFlowError::Missing))),
        "a consumed attempt cannot be replayed: {replay:?}"
    );
    assert_eq!(state.token_requests.lock().len(), 1);
}

#[tokio::test]
async fn registered_redirects_are_distinct_per_target_and_realm() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let one = authority
        .registered_redirect_uri(&split_target(&base, "one"), &registered_base())
        .unwrap();
    let two = authority
        .registered_redirect_uri(&split_target(&base, "two"), &registered_base())
        .unwrap();
    let realm = meerkat_core::connection::RealmId::parse("realm-a").unwrap();
    let in_realm = authority
        .native
        .clone()
        .in_realm(realm)
        .registered_redirect_uri(&split_target(&base, "one"), &registered_base())
        .unwrap();
    assert_ne!(one, two);
    assert_ne!(one, in_realm);
    // A base with a trailing slash adds no empty segment.
    let slashed = McpRegisteredRedirectBase::parse(&format!("{REGISTERED_BASE}/")).unwrap();
    assert_eq!(
        authority
            .registered_redirect_uri(&split_target(&base, "one"), &slashed)
            .unwrap(),
        one
    );
}

#[test]
fn registered_redirect_base_is_exact_https_only() {
    for refused in [
        "http://host.example/mcp/oauth/callback",
        "https://user@host.example/mcp/oauth/callback",
        "https://host.example/mcp/oauth/callback?tenant=a",
        "https://host.example/mcp/oauth/callback#fragment",
        "https://HOST.example/mcp/oauth/callback",
        "https://host.example",
        "https://host.example/a/../callback",
        "http://127.0.0.1:9/mcp/oauth/callback",
        "not a url",
        "",
    ] {
        assert!(
            matches!(
                McpRegisteredRedirectBase::parse(refused),
                Err(McpOAuthError::Verification(
                    ConnectorOAuthRefusal::InvalidDescriptor
                ))
            ),
            "{refused:?} must be refused"
        );
    }
    assert_eq!(registered_base().as_str(), REGISTERED_BASE);
}

#[tokio::test]
async fn registered_callback_without_host_custody_is_refused_and_leaves_the_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "registered-custody");
    let other = split_target(&base, "registered-custody-other");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let other_start = authority
        .login_start_registered(&other, &registered_base(), None)
        .await
        .unwrap();
    let before = state.request_paths.lock().len();

    for handle in [
        "forged-handle".to_owned(),
        String::new(),
        handle_of(&other_start),
        start.state.clone(),
    ] {
        let refused = authority
            .login_complete_registered(&target, registered_callback(&start, &start.state, &handle))
            .await;
        assert!(is_custody_refusal(&refused), "{refused:?}");
    }
    // The loopback completion never completes a registered attempt.
    let loopback = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await;
    assert!(is_custody_refusal(&loopback), "{loopback:?}");
    assert_eq!(
        state.request_paths.lock().len(),
        before,
        "a custody refusal sends nothing"
    );
    assert!(state.token_requests.lock().is_empty());
    assert_eq!(
        authority
            .pending_attempt(&target)
            .unwrap()
            .map(|attempt| attempt.attempt_ref),
        Some(start.attempt_ref()),
        "a refused callback leaves the attempt to its owner"
    );
    // A registered completion never completes a loopback attempt either.
    let loopback_target = split_target(&base, "loopback-under-registered");
    let loopback_start = authority
        .login_start(&loopback_target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let crossed = authority
        .login_complete_registered(
            &loopback_target,
            McpOAuthRegisteredCallback {
                redirect_uri: SPLIT_REDIRECT.to_owned(),
                state: loopback_start.state.clone(),
                code: "fixture-code".to_owned(),
                iss: None,
                host_attempt_handle: handle_of(&start),
            },
        )
        .await;
    assert!(is_custody_refusal(&crossed), "{crossed:?}");

    authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .expect("the host's own handle still completes the attempt");
}

#[tokio::test]
async fn registered_callback_refuses_wrong_state_redirect_and_ended_attempts() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "registered-negative");

    // An unknown state names no attempt; the pending one is untouched.
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let unknown = authority
        .login_complete_registered(
            &target,
            registered_callback(&start, "st-unknown", &handle_of(&start)),
        )
        .await;
    assert!(
        matches!(unknown, Err(McpOAuthError::Flow(OAuthFlowError::Missing))),
        "{unknown:?}"
    );
    assert!(authority.pending_attempt(&target).unwrap().is_some());
    authority
        .cancel_attempt_by_ref(&target, start.attempt_ref().as_str())
        .unwrap();

    // The redirect must equal the admitted one byte for byte; a mismatch
    // under the host's custody retires the attempt. (Each variant uses its
    // own target: a retired attempt leaves its slot's lifecycle awaiting
    // reauthorization, where the flow owner reports a later mismatch as a
    // lifecycle refusal, as it does for loopback attempts.)
    for (index, variant) in [
        |redirect: &str| format!("{redirect}/"),
        |redirect: &str| redirect.replacen("https://", "http://", 1),
        |redirect: &str| redirect.replacen("host.example", "HOST.example", 1),
        |redirect: &str| format!("{redirect}?x=1"),
        |_: &str| REGISTERED_BASE.to_owned(),
    ]
    .into_iter()
    .enumerate()
    {
        let target = split_target(&base, &format!("registered-mismatch-{index}"));
        let start = authority
            .login_start_registered(&target, &registered_base(), None)
            .await
            .unwrap();
        let mut callback = registered_callback(&start, &start.state, &handle_of(&start));
        callback.redirect_uri = variant(&start.redirect_uri);
        let refused = authority.login_complete_registered(&target, callback).await;
        assert!(
            matches!(
                refused,
                Err(McpOAuthError::Flow(OAuthFlowError::RedirectUriMismatch))
            ),
            "{refused:?}"
        );
        assert!(
            authority.pending_attempt(&target).unwrap().is_none(),
            "the mismatched completion retired the attempt"
        );
    }

    // Cancelled by its reference, then completed: nothing to complete.
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    authority
        .cancel_attempt_by_ref(&target, start.attempt_ref().as_str())
        .unwrap();
    let cancelled = authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await;
    assert!(
        matches!(cancelled, Err(McpOAuthError::Flow(OAuthFlowError::Missing))),
        "{cancelled:?}"
    );

    // Logged out, then completed: the slot stays empty.
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    authority.logout(&target).await.unwrap();
    let logged_out = authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await;
    assert!(
        matches!(
            logged_out,
            Err(McpOAuthError::Flow(OAuthFlowError::Missing))
        ),
        "{logged_out:?}"
    );
    assert!(
        state.token_requests.lock().is_empty(),
        "no code was exchanged"
    );
    assert_eq!(authority.stored_bearer_token(&target).await.unwrap(), None);
}

#[tokio::test]
async fn registered_attempt_expires_with_the_login_window() {
    let (base, state) = spawn_oauth_fixture().await;
    // A flow owner whose login window is short enough to pass in a test.
    let auth = test_auth_lease();
    let flows = Arc::new(RuntimeOAuthFlowHandle::new_with_auth_lease(
        Duration::from_millis(300),
        auth.lifecycle,
    ));
    let authority = McpOAuthAuthority::with_http(
        ProviderAuthPersistence::new(
            Arc::new(EphemeralTokenStore::new()),
            Arc::new(InMemoryCoordinator::new()),
        ),
        no_redirect_client(),
        auth.generated,
    )
    .with_interactive_strategy(flows, Arc::new(FixtureAccountStrategy))
    .unwrap();
    let target = split_target(&base, "registered-expiry");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let expired = authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await;
    assert!(
        matches!(expired, Err(McpOAuthError::Flow(OAuthFlowError::Missing))),
        "{expired:?}"
    );
    assert!(state.token_requests.lock().is_empty());
}

#[tokio::test]
async fn registered_start_joins_only_its_own_redirect() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "registered-join");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let joined = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    assert_eq!(joined.disposition, McpOAuthLoginDisposition::Joined);
    assert_eq!(joined.state, start.state);
    assert_eq!(joined.redirect_uri, start.redirect_uri);
    assert_eq!(
        joined.host_attempt_handle, None,
        "a joined projection carries no custody"
    );
    authority
        .cancel_attempt_by_ref(&target, start.attempt_ref().as_str())
        .unwrap();

    // A loopback attempt pending: a registered start admits nothing beside it.
    let loopback = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let crossed = authority
        .login_start_registered(&target, &registered_base(), None)
        .await;
    assert!(
        matches!(
            crossed,
            Err(McpOAuthError::Flow(OAuthFlowError::RedirectUriMismatch))
        ),
        "{crossed:?}"
    );
    assert_eq!(
        authority
            .pending_attempt(&target)
            .unwrap()
            .map(|attempt| attempt.attempt_ref),
        Some(loopback.attempt_ref())
    );
}

/// The reverse of the cross-redirect refusal above: a loopback start while a
/// registered attempt is pending joins nothing, since its callback could
/// never finish an attempt whose browser goes to the host's https callback.
#[tokio::test]
async fn loopback_start_refuses_to_join_a_registered_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "loopback-beside-registered");
    let registered = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let crossed = authority.login_start(&target, SPLIT_REDIRECT, None).await;
    assert!(
        matches!(
            crossed,
            Err(McpOAuthError::Flow(OAuthFlowError::RedirectUriMismatch))
        ),
        "{crossed:?}"
    );
    assert_eq!(
        authority
            .pending_attempt(&target)
            .unwrap()
            .map(|attempt| attempt.attempt_ref),
        Some(registered.attempt_ref()),
        "the registered attempt stays pending, untouched"
    );
    // Two loopback starts still join, on any port.
    let other = split_target(&base, "loopback-beside-loopback");
    let first = authority
        .login_start(&other, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    let joined = authority
        .login_start(&other, "http://127.0.0.1:10/mcp/oauth/callback", None)
        .await
        .unwrap();
    assert_eq!(joined.disposition, McpOAuthLoginDisposition::Joined);
    assert_eq!(joined.state, first.state);
}

#[tokio::test]
async fn registered_completion_checks_rfc9207_iss_byte_for_byte() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let issuer = base.clone();

    // Not advertised: an absent iss is accepted, a variant is refused.
    let target = split_target(&base, "iss-variant");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let mut callback = registered_callback(&start, &start.state, &handle_of(&start));
    callback.iss = Some(format!("{issuer}/"));
    let refused = authority.login_complete_registered(&target, callback).await;
    assert!(
        matches!(
            refused,
            Err(McpOAuthError::Verification(
                ConnectorOAuthRefusal::DescriptorMismatch
            ))
        ),
        "{refused:?}"
    );
    assert!(authority.pending_attempt(&target).unwrap().is_none());
    assert!(
        state.token_requests.lock().is_empty(),
        "no code went anywhere"
    );
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .expect("an absent iss is accepted when the server does not advertise it");

    // Advertised: iss is required, and the exact issuer completes.
    state.iss_parameter_supported.store(true, Ordering::SeqCst);
    let target = split_target(&base, "iss-advertised");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let absent = authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await;
    assert!(
        matches!(
            absent,
            Err(McpOAuthError::Verification(
                ConnectorOAuthRefusal::DescriptorMismatch
            ))
        ),
        "{absent:?}"
    );
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let mut callback = registered_callback(&start, &start.state, &handle_of(&start));
    callback.iss = Some(issuer);
    authority
        .login_complete_registered(&target, callback)
        .await
        .expect("the exact issuer completes");
    assert_eq!(state.token_requests.lock().len(), 2);
}

#[tokio::test]
async fn registered_start_refuses_a_confidential_client_before_any_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "registered-confidential");
    *state.token_endpoint_auth_method_override.lock() = Some("client_secret_basic".to_owned());
    let refused = authority
        .login_start_registered(&target, &registered_base(), None)
        .await;
    let Err(McpOAuthError::RegistrationFailed { reason, .. }) = &refused else {
        panic!("a confidential registration must be refused, got {refused:?}");
    };
    assert!(reason.contains("public PKCE client"), "{reason}");
    assert!(reason.contains("loopback"), "the remedy is named: {reason}");
    assert!(
        authority.pending_attempt(&target).unwrap().is_none(),
        "no attempt and no authorize URL exist"
    );
    assert!(
        !state
            .request_paths
            .lock()
            .iter()
            .any(|path| path == "/authorize")
    );
}

#[tokio::test]
async fn reconnect_across_redirect_classes_needs_a_logout_first() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));

    // A credential whose client was registered for a loopback redirect.
    let target = split_target(&base, "class-loopback");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .unwrap();
    let refused = authority
        .login_start_registered(&target, &registered_base(), None)
        .await;
    let Err(error @ McpOAuthError::DisconnectRequired { .. }) = &refused else {
        panic!("expected DisconnectRequired, got {refused:?}");
    };
    assert!(
        error.to_string().contains("log it out, then log in again"),
        "{error}"
    );
    assert!(authority.pending_attempt(&target).unwrap().is_none());

    // A credential whose client was registered for the https redirect.
    let target = split_target(&base, "class-registered");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .unwrap();
    let refused = authority.login_start(&target, SPLIT_REDIRECT, None).await;
    assert!(
        matches!(refused, Err(McpOAuthError::DisconnectRequired { .. })),
        "{refused:?}"
    );
    // The same registered redirect reconnects with the admitted client.
    let again = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .expect("the same redirect reconnects");
    assert_eq!(again.disposition, McpOAuthLoginDisposition::Started);
}

// --- Bounded network stages and an honest commit end --------------------------

use meerkat_auth_core::auth_store::{CredentialSettlement, settle_in_flight_credential_mutations};
use meerkat_auth_core::mcp_oauth::{McpOAuthNetworkBounds, McpOAuthNetworkStage};

/// Bounds short enough for a test: every stalled stage ends in well under a
/// second.
fn short_bounds() -> McpOAuthNetworkBounds {
    McpOAuthNetworkBounds::default()
        .with_stage(Duration::from_millis(300))
        .with_start(Duration::from_secs(3))
        .with_completion(Duration::from_secs(3))
        .with_commit_observation(Duration::from_millis(300))
}

fn with_bounds(authority: FixtureAuthority, bounds: McpOAuthNetworkBounds) -> FixtureAuthority {
    FixtureAuthority {
        native: authority.native.with_network_bounds(bounds),
        ..authority
    }
}

/// `future`, or a clean failure (never a stuck run) when it has not ended
/// within `limit`.
async fn within<F: std::future::Future>(limit: Duration, what: &str, future: F) -> F::Output {
    tokio::time::timeout(limit, future)
        .await
        .unwrap_or_else(|_| panic!("{what} did not end within {limit:?}"))
}

/// Requests to `path` are accepted and never answered.
fn stall(state: &TestState, path: &str) {
    state.stalled_paths.lock().push(path.to_owned());
}

/// Requests that reached the UserInfo path, stalled ones included.
fn userinfo_arrivals(state: &TestState) -> usize {
    state
        .request_paths
        .lock()
        .iter()
        .filter(|path| *path == "/userinfo")
        .count()
}

fn assert_timed_out(
    result: &Result<impl std::fmt::Debug, McpOAuthError>,
    expected: McpOAuthNetworkStage,
) {
    match result {
        Err(error @ McpOAuthError::NetworkTimedOut { stage, .. }) => {
            assert_eq!(*stage, expected, "{error:?}");
            assert!(!error.is_refusal(), "a stall is not a refusal");
        }
        other => panic!("expected the {expected} stage's typed timeout, got {other:?}"),
    }
}

/// The token endpoint accepts the exchange and never answers it; the host
/// retires the login by its public reference and joins the completion, which
/// ends at once. Nothing is published and the code is not replayed.
#[tokio::test]
async fn cancel_by_reference_ends_a_registered_completion_held_at_the_token_endpoint() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "registered-held-exchange");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    state.pause_code_exchange.store(true, Ordering::SeqCst);
    let completion = tokio::spawn({
        let authority = authority.native.clone();
        let target = target.clone();
        let callback = registered_callback(&start, &start.state, &handle_of(&start));
        async move { authority.login_complete_registered(&target, callback).await }
    });
    within(
        Duration::from_secs(10),
        "the token request",
        state.code_exchange_started.notified(),
    )
    .await;

    authority
        .cancel_attempt_by_ref(&target, start.attempt_ref().as_str())
        .unwrap();
    let completed = within(
        Duration::from_secs(5),
        "the retired login's completion",
        completion,
    )
    .await
    .unwrap();
    assert!(
        matches!(
            completed,
            Err(McpOAuthError::AttemptRetired { cleanup: None, .. })
        ),
        "{completed:?}"
    );
    assert!(
        store.list().await.unwrap().is_empty(),
        "nothing is published"
    );
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");
    let fresh = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    assert_eq!(fresh.disposition, McpOAuthLoginDisposition::Started);
    authority.login_cancel(&target, &fresh).unwrap();
}

/// The same with the account evidence stalled: the code was redeemed, and
/// the tokens are never stored.
#[tokio::test]
async fn cancel_by_reference_ends_a_registered_completion_held_at_userinfo() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store.clone());
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    stall(&state, "/userinfo");
    let completion = tokio::spawn({
        let authority = authority.clone();
        let target = target.clone();
        let callback = registered_callback(&start, &start.state, &handle_of(&start));
        async move { authority.login_complete_registered(&target, callback).await }
    });
    within(
        Duration::from_secs(10),
        "the userinfo request",
        state.stalled.notified(),
    )
    .await;

    authority
        .cancel_attempt_by_ref(&target, start.attempt_ref().as_str())
        .unwrap();
    let completed = within(
        Duration::from_secs(5),
        "the retired login's completion",
        completion,
    )
    .await
    .unwrap();
    assert!(
        matches!(
            completed,
            Err(McpOAuthError::AttemptRetired { cleanup: None, .. })
        ),
        "{completed:?}"
    );
    assert!(
        store.list().await.unwrap().is_empty(),
        "nothing is published"
    );
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");
    assert_eq!(userinfo_arrivals(&state), 1);
}

/// With no cancel at all, a token endpoint that never answers ends the
/// completion at its stage bound, typed, with the code known to be sent. The
/// attempt is retired and nothing is published.
#[tokio::test]
async fn a_stalled_token_exchange_ends_typed_with_the_code_sent() {
    // Registered.
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = with_bounds(split_authority(&state, store.clone()), short_bounds());
    let target = split_target(&base, "registered-stalled-exchange");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    state.pause_code_exchange.store(true, Ordering::SeqCst);
    let callback = registered_callback(&start, &start.state, &handle_of(&start));
    let completed = within(
        Duration::from_secs(10),
        "the stalled registered completion",
        authority.login_complete_registered(&target, callback.clone()),
    )
    .await;
    assert_timed_out(&completed, McpOAuthNetworkStage::TokenExchange);
    assert!(McpOAuthNetworkStage::TokenExchange.code_sent());
    let replay = authority.login_complete_registered(&target, callback).await;
    assert!(
        matches!(replay, Err(McpOAuthError::Flow(OAuthFlowError::Missing))),
        "the attempt was retired: {replay:?}"
    );
    assert!(store.list().await.unwrap().is_empty());
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");

    // Loopback split.
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = with_bounds(split_authority(&state, store.clone()), short_bounds());
    let target = split_target(&base, "split-stalled-exchange");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    state.pause_code_exchange.store(true, Ordering::SeqCst);
    let completed = within(
        Duration::from_secs(10),
        "the stalled split completion",
        authority.login_complete(&target, split_callback(&start, &start.state)),
    )
    .await;
    assert_timed_out(&completed, McpOAuthNetworkStage::TokenExchange);
    assert_attempt_retired(&authority, &target, &start).await;
    assert!(store.list().await.unwrap().is_empty());
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");
}

#[tokio::test]
async fn a_stalled_userinfo_ends_typed_after_the_code_was_redeemed() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.token_scope_override.lock() = Some("openid mcp.read".to_owned());
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = oidc_authority(store.clone()).with_network_bounds(short_bounds());
    let target = oidc_target(&base, "oidc-subject-7");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    stall(&state, "/userinfo");
    let completed = within(
        Duration::from_secs(10),
        "the completion held at userinfo",
        authority.login_complete(&target, split_callback(&start, &start.state)),
    )
    .await;
    assert_timed_out(&completed, McpOAuthNetworkStage::AccountEvidence);
    assert!(McpOAuthNetworkStage::AccountEvidence.code_sent());
    assert!(!McpOAuthNetworkStage::AuthorizationServerMetadata.code_sent());
    assert!(
        store.list().await.unwrap().is_empty(),
        "nothing is published"
    );
    assert_eq!(state.token_requests.lock().len(), 1);
    assert_eq!(userinfo_arrivals(&state), 1);
}

/// Discovery stalls before any attempt exists: the start ends typed, admits
/// nothing, and frees the target's admission for the next start.
#[tokio::test]
async fn a_stalled_start_discovery_ends_typed_admits_nothing_and_frees_the_target() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = with_bounds(
        split_authority(&state, Arc::new(EphemeralTokenStore::new())),
        short_bounds(),
    );
    let target = split_target(&base, "stalled-discovery");
    stall(&state, "/.well-known/oauth-authorization-server");
    let started = within(
        Duration::from_secs(10),
        "the stalled registered start",
        authority.login_start_registered(&target, &registered_base(), None),
    )
    .await;
    assert_timed_out(&started, McpOAuthNetworkStage::AuthorizationServerMetadata);
    assert_eq!(
        authority.pending_attempt(&target).unwrap(),
        None,
        "nothing was admitted"
    );
    assert!(state.registration_requests.lock().is_empty());

    // The loopback start binds its listener first and ends the same way.
    match within(
        Duration::from_secs(10),
        "the stalled loopback start",
        authority.begin_loopback_login(&target, None),
    )
    .await
    {
        Err(McpOAuthError::NetworkTimedOut { stage, .. }) => {
            assert_eq!(stage, McpOAuthNetworkStage::AuthorizationServerMetadata);
        }
        Err(other) => panic!("expected the typed discovery timeout, got {other:?}"),
        Ok(_) => panic!("a stalled discovery admits nothing"),
    }
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);

    state.stalled_paths.lock().clear();
    let fresh = within(
        Duration::from_secs(10),
        "a start after the stall",
        authority.login_start_registered(&target, &registered_base(), None),
    )
    .await
    .unwrap();
    assert_eq!(fresh.disposition, McpOAuthLoginDisposition::Started);
    authority.login_cancel(&target, &fresh).unwrap();
}

/// A well-known probe whose request timed out at its own client's bound is
/// a typed stage timeout, never an absent document (the next candidates
/// would answer 404 and read as "no metadata").
#[tokio::test]
async fn a_stalled_well_known_probe_is_a_timeout_not_an_absent_document() {
    let (base, state) = spawn_oauth_fixture().await;
    let short_request_client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(300))
        .build()
        .unwrap();
    let authority = FixtureAuthority::with_test_http(
        Arc::new(EphemeralTokenStore::new()),
        recording_browser(Arc::clone(&state)),
        short_request_client,
        test_auth_lease(),
    );
    let target = split_target(&base, "stalled-probe");
    stall(&state, "/.well-known/oauth-protected-resource/mcp");
    let started = within(
        Duration::from_secs(10),
        "the start with a stalled probe",
        authority.login_start(&target, SPLIT_REDIRECT, None),
    )
    .await;
    assert_timed_out(&started, McpOAuthNetworkStage::ResourceMetadata);
    assert!(state.registration_requests.lock().is_empty());
}

/// A refresh whose token endpoint never answers held the credential's
/// exclusive mutation without bound, so a re-login's commit for the same
/// credential (or a logout) waited forever. It now fails transient at its
/// stage bound and the re-login lands.
async fn relogin_behind_a_stalled_refresh(
    persistence: ProviderAuthPersistence,
    store: Arc<dyn TokenStore>,
    credential_root: Option<&std::path::Path>,
    base: &str,
    state: &Arc<TestState>,
) {
    let authority = with_bounds(
        FixtureAuthority::with_fixture_http(
            persistence,
            recording_browser(Arc::clone(state)),
            Client::new(),
            test_auth_lease(),
        ),
        short_bounds().with_commit_observation(Duration::from_secs(10)),
    );
    let target = McpServerIdentity::from_server_config("stalled-refresh", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority.interactive_login(&target, None).await.unwrap();
    let fence = match credential_root {
        Some(root) => covering_target(root, &target),
        None => meerkat_core::AdmissionGuard::none(),
    };
    republish_stored_tokens_under(&fence, &authority, store.as_ref(), &target, |tokens| {
        tokens.primary_secret = Some("stale-access-token".to_string());
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
    drop(fence);
    // The token endpoint accepts the refresh and never answers it.
    state.pause_refresh.store(true, Ordering::SeqCst);
    let refresh = tokio::spawn({
        let authority = authority.clone();
        let target = target.clone();
        async move { authority.stored_bearer_token(&target).await }
    });
    within(
        Duration::from_secs(10),
        "the refresh request",
        state.refresh_started.notified(),
    )
    .await;

    let relogin = within(
        Duration::from_secs(10),
        "the re-login behind the stalled refresh",
        authority.interactive_login(&target, None),
    )
    .await;
    assert_eq!(relogin.unwrap(), "access-token");
    let refreshed = within(Duration::from_secs(10), "the stalled refresh", refresh)
        .await
        .unwrap();
    assert!(
        matches!(refreshed, Err(McpOAuthError::RefreshFailed { .. })),
        "a transient refresh failure: {refreshed:?}"
    );
    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.primary_secret.as_deref(), Some("access-token"));
}

#[tokio::test]
async fn a_stalled_refresh_fails_transient_and_lets_a_relogin_commit_land() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    relogin_behind_a_stalled_refresh(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        store,
        None,
        &base,
        &state,
    )
    .await;
}

#[cfg(feature = "file-lock")]
#[tokio::test]
async fn a_stalled_refresh_under_the_file_lock_lets_a_relogin_commit_land() {
    use meerkat_auth_core::auth_store::{FileLockCoordinator, FileTokenStore};
    let (base, state) = spawn_oauth_fixture().await;
    let temp = tempfile::tempdir().unwrap();
    let store: Arc<dyn TokenStore> = Arc::new(FileTokenStore::new(temp.path().join("credentials")));
    relogin_behind_a_stalled_refresh(
        ProviderAuthPersistence::new(
            Arc::clone(&store),
            Arc::new(FileLockCoordinator::new(
                temp.path().join("credentials").join("refresh-locks"),
            )),
        ),
        store,
        Some(&temp.path().join("credentials")),
        &base,
        &state,
    )
    .await;
}

/// The commit consumed the attempt and its save is held past the
/// observation bound: the completion ends as an explicit unsettled outcome
/// (never success, never a clean failure); the commit's owner finishes on
/// its own and a later read of the stored credential reports the true end.
#[tokio::test]
async fn a_commit_held_past_its_observation_bound_is_unsettled_then_settles() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let paused = Arc::new(PausedSaveStore {
        inner: inner.clone(),
        pause: AtomicBool::new(true),
        save_started: Notify::new(),
        save_release: Notify::new(),
        saved: Notify::new(),
    });
    let authority = with_bounds(
        FixtureAuthority::with_fixture_http(
            ProviderAuthPersistence::new(paused.clone(), Arc::new(InMemoryCoordinator::new())),
            recording_browser(Arc::clone(&state)),
            no_redirect_client(),
            test_auth_lease(),
        ),
        short_bounds(),
    );

    // Registered.
    let target = split_target(&base, "commit-unsettled");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let completed = within(
        Duration::from_secs(10),
        "the completion observing a held commit",
        authority.login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        ),
    )
    .await;
    match &completed {
        Err(error @ McpOAuthError::CommitUnsettled { .. }) => assert!(!error.is_refusal()),
        other => panic!("expected the unsettled commit, got {other:?}"),
    }
    assert!(
        matches!(
            settle_in_flight_credential_mutations(Duration::from_millis(50)).await,
            CredentialSettlement::Unsettled { .. }
        ),
        "the commit's owner is still running"
    );
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
    let saved = paused.saved.notified();
    paused.save_release.notify_one();
    within(Duration::from_secs(10), "the commit owner's save", saved).await;
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token"),
        "the later read reports the true end: the credential landed"
    );

    // Loopback: the pending login reports the commit as unobserved.
    paused.pause.store(true, Ordering::SeqCst);
    let target = split_target(&base, "commit-unsettled-loopback");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    let browser = tokio::spawn({
        let url = start.authorize_url.clone();
        async move { follow_authorize(&url).await }
    });
    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;
    let completed = within(
        Duration::from_secs(10),
        "the loopback completion observing a held commit",
        pending.complete_until(far),
    )
    .await;
    assert!(
        matches!(completed, Err(McpOAuthError::CommitUnsettled { .. })),
        "{completed:?}"
    );
    browser.await.unwrap();
    let closed = pending.close().await;
    assert!(
        matches!(
            closed.attempt,
            McpOAuthAttemptCleanup::Absent {
                completion_unobserved: true
            }
        ),
        "{closed:?}"
    );
    let saved = paused.saved.notified();
    paused.save_release.notify_one();
    within(Duration::from_secs(10), "the commit owner's save", saved).await;
    assert_eq!(inner.list().await.unwrap().len(), 2);
    assert_eq!(state.token_requests.lock().len(), 2, "no code replay");
}

/// A cancel handle used while the delivered callback's completion is held at
/// the token endpoint ends that completion at once, with the login's close
/// receipt.
#[tokio::test]
async fn a_cancel_handle_ends_an_entered_loopback_completion() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "loopback-held-exchange");
    let pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    let handle = pending.cancel_handle();
    state.pause_code_exchange.store(true, Ordering::SeqCst);
    let browser = tokio::spawn({
        let url = start.authorize_url.clone();
        async move { follow_authorize(&url).await }
    });
    let canceller = tokio::spawn({
        let state = Arc::clone(&state);
        async move {
            state.code_exchange_started.notified().await;
            handle.cancel()
        }
    });
    let completed = within(
        Duration::from_secs(10),
        "the entered completion",
        pending.complete(MCP_INTERACTIVE_LOGIN_TIMEOUT),
    )
    .await;
    within(Duration::from_secs(5), "the cancel", canceller)
        .await
        .unwrap()
        .unwrap();
    browser.await.unwrap();
    match completed {
        Err(McpOAuthError::AttemptRetired {
            cleanup: Some(closed),
            ..
        }) => {
            assert!(
                matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
                "{closed:?}"
            );
            assert!(
                matches!(closed.listener, McpOAuthListenerCleanup::Joined(_)),
                "{closed:?}"
            );
        }
        other => panic!("expected the retired completion with its receipt, got {other:?}"),
    }
    assert!(store.list().await.unwrap().is_empty());
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");
    assert_fresh_continuation(&authority, &target, &start).await;
}

/// Two waiters of one attempt: a loopback wait, and a completion of the
/// same attempt through the split seam (a pasted callback). One cancel by
/// reference wakes both: a second registration never displaces the first.
#[tokio::test]
async fn a_cancel_wakes_both_a_loopback_wait_and_a_completion_of_its_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "two-waiters");
    let mut pending = started_loopback_login(&authority, &target).await;
    let start = pending.start().clone();
    state.pause_code_exchange.store(true, Ordering::SeqCst);
    let completion = tokio::spawn({
        let authority = authority.native.clone();
        let target = target.clone();
        let callback = split_callback(&start, &start.state);
        async move { authority.login_complete(&target, callback).await }
    });
    let far = tokio::time::Instant::now() + MCP_INTERACTIVE_LOGIN_TIMEOUT;
    let (waited, ()) = within(Duration::from_secs(10), "the loopback wait", async {
        tokio::join!(pending.complete_until(far), async {
            state.code_exchange_started.notified().await;
            authority
                .cancel_attempt_by_ref(&target, start.attempt_ref().as_str())
                .unwrap();
        })
    })
    .await;
    assert!(
        matches!(
            waited,
            Err(McpOAuthError::AttemptRetired { cleanup: None, .. })
        ),
        "the loopback wait is woken: {waited:?}"
    );
    let completed = within(Duration::from_secs(5), "the split completion", completion)
        .await
        .unwrap();
    assert!(
        matches!(completed, Err(McpOAuthError::AttemptRetired { .. })),
        "the completion is woken: {completed:?}"
    );
    let closed = pending.close().await;
    assert!(
        matches!(closed.attempt, McpOAuthAttemptCleanup::Retired),
        "{closed:?}"
    );
    assert!(store.list().await.unwrap().is_empty());
}

/// Earlier credential work holds the credential's lifecycle, so the commit
/// cannot reach its consume within the observation bound: the flow owner
/// retires the attempt, so nothing can be published, and the completion
/// ends with the typed pending refusal.
#[tokio::test]
async fn a_commit_not_admitted_within_its_bound_is_retired_and_publishes_nothing() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = with_bounds(split_authority(&state, store.clone()), short_bounds());
    let target = split_target(&base, "commit-not-admitted");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let callback = registered_callback(&start, &start.state, &handle_of(&start));
    let held = meerkat_core::acquire_auth_login_lifecycle_guard(&target.lease_key().unwrap()).await;
    let completed = within(
        Duration::from_secs(10),
        "the completion behind a held lifecycle",
        authority.login_complete_registered(&target, callback.clone()),
    )
    .await;
    assert!(
        matches!(
            completed,
            Err(McpOAuthError::CredentialAccess {
                refusal: meerkat_core::auth::TokenStoreRefusal::Pending,
                ..
            })
        ),
        "{completed:?}"
    );
    assert_eq!(
        authority.pending_attempt(&target).unwrap(),
        None,
        "the flow owner retired the attempt"
    );
    drop(held);
    // The commit, admitted now, is refused at its consume.
    let _ = settle_in_flight_credential_mutations(Duration::from_secs(5)).await;
    assert!(
        store.list().await.unwrap().is_empty(),
        "nothing is published"
    );
    let replay = authority.login_complete_registered(&target, callback).await;
    assert!(
        matches!(replay, Err(McpOAuthError::Flow(OAuthFlowError::Missing))),
        "{replay:?}"
    );
    assert_eq!(state.token_requests.lock().len(), 1, "no code replay");
}

/// The flow owner linearizes a consume against a retirement of the same
/// attempt: exactly one wins, and the other is told the attempt is missing.
/// The commit's arbitration rests on this.
#[test]
fn consume_and_retire_race_has_exactly_one_winner() {
    use meerkat_auth_core::connector_oauth::OAuthBrowserFlowCompletion;
    use meerkat_auth_core::oauth_flow::{OAuthBrowserFlowIdentity, OAuthFlowAuthority};
    let owner = test_auth_lease();
    let flows =
        RuntimeOAuthFlowHandle::new_with_auth_lease(MCP_INTERACTIVE_LOGIN_TIMEOUT, owner.lifecycle);
    let target = split_target("http://127.0.0.1:9", "race");
    let credential: meerkat_core::AuthCredentialIdentity =
        target.auth_binding_ref().unwrap().into();
    let redirect = SPLIT_REDIRECT.to_owned();
    let descriptor: ConnectorOAuthDescriptor =
        meerkat_auth_core::connector_oauth::ConnectorOAuthParameters {
            issuer: "http://127.0.0.1:9".to_owned(),
            client: "client-123".to_owned(),
            resource: "http://127.0.0.1:9/mcp".to_owned(),
            redirect_uri: redirect.clone(),
            scopes: ["mcp.read".to_owned()].into(),
            expected_account: "fixture-account-42".into(),
            strategy_id: "test-provider-authenticated-evidence".into(),
            client_auth_profile: None,
            protocol: None,
        }
        .try_into()
        .unwrap();
    let tokens = OAuthTokenResult {
        access_token: "access-token".to_owned(),
        refresh_token: None,
        id_token: None,
        expires_in_secs: Some(3600),
        scope: Some("mcp.read".to_owned()),
    };
    let (mut consumed_wins, mut retired_wins) = (0, 0);
    for _ in 0..32 {
        let identity: OAuthBrowserFlowIdentity = descriptor.clone().into();
        let state = flows
            .start(
                credential.clone(),
                identity.clone(),
                redirect.clone(),
                "race-verifier-0123456789-0123456789-0123456789".to_owned(),
            )
            .unwrap();
        let completion: OAuthBrowserFlowCompletion = descriptor
            .verify_account(
                ConnectorAccountObservation {
                    account: "fixture-account-42".to_owned(),
                    granted_scopes: ["mcp.read".to_owned()].into(),
                },
                &tokens,
            )
            .unwrap()
            .into();
        let barrier = std::sync::Barrier::new(2);
        let (consumed, retired) = std::thread::scope(|scope| {
            let consumed = scope.spawn(|| {
                barrier.wait();
                flows.consume(&state, &credential, completion, &redirect)
            });
            let retired = scope.spawn(|| {
                barrier.wait();
                flows.expire(&state, &credential, identity, &redirect)
            });
            (consumed.join().unwrap(), retired.join().unwrap())
        });
        match (&consumed, &retired) {
            (Ok(_), Err(OAuthFlowError::Missing)) => consumed_wins += 1,
            (Err(OAuthFlowError::Missing), Ok(())) => retired_wins += 1,
            (consumed, retired) => {
                panic!("exactly one wins: consume {consumed:?}, retire {retired:?}")
            }
        }
    }
    assert_eq!(consumed_wins + retired_wins, 32);
}

/// GUARD: a provider that answers every request, if slowly, inside its
/// bounds still logs in, with exactly one token request.
#[tokio::test]
async fn a_slow_provider_inside_its_bounds_still_logs_in() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.answer_delay.lock() = Some(Duration::from_millis(100));
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = with_bounds(
        split_authority(&state, store.clone()),
        McpOAuthNetworkBounds::default()
            .with_stage(Duration::from_secs(5))
            .with_start(Duration::from_secs(10))
            .with_completion(Duration::from_secs(10))
            .with_commit_observation(Duration::from_secs(10)),
    );
    let target = split_target(&base, "slow-provider");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .expect("a slow provider inside its bounds completes");
    assert_eq!(state.token_requests.lock().len(), 1);
    assert_eq!(store.list().await.unwrap().len(), 1);
}

/// A host may pass `Duration::MAX` to mean "no bound". Every deadline built
/// from a bound saturates, so a login under such bounds completes instead of
/// panicking when the deadline is computed.
#[tokio::test]
async fn bounds_of_duration_max_never_panic_and_still_log_in() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = with_bounds(
        split_authority(&state, store.clone()),
        McpOAuthNetworkBounds::default()
            .with_stage(Duration::MAX)
            .with_start(Duration::MAX)
            .with_completion(Duration::MAX)
            .with_commit_observation(Duration::MAX),
    );
    let target = split_target(&base, "unbounded-host");
    let start = within(
        Duration::from_secs(10),
        "a start under Duration::MAX bounds",
        authority.login_start_registered(&target, &registered_base(), None),
    )
    .await
    .unwrap();
    within(
        Duration::from_secs(10),
        "a completion under Duration::MAX bounds",
        authority.login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        ),
    )
    .await
    .expect("a login under Duration::MAX bounds completes");
    assert_eq!(state.token_requests.lock().len(), 1);
    assert_eq!(store.list().await.unwrap().len(), 1);
}

/// GUARD: dropping a start before it returns admits no attempt.
#[tokio::test]
async fn dropping_a_start_admits_no_attempt() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "dropped-start");
    stall(&state, "/register");
    let base_redirect = registered_base();
    let mut start = Box::pin(authority.login_start_registered(&target, &base_redirect, None));
    tokio::select! {
        started = &mut start => panic!("registration is stalled: {started:?}"),
        () = state.stalled.notified() => {}
    }
    drop(start);
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
    state.stalled_paths.lock().clear();
    let fresh = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    assert_eq!(fresh.disposition, McpOAuthLoginDisposition::Started);
    authority.login_cancel(&target, &fresh).unwrap();
}

// --- A credential commit whose rollback fails --------------------------------

/// Fails every save and every clear: a first login's commit fails to save,
/// and its rollback then fails to clear.
struct FailSaveAndRollbackStore {
    inner: Arc<EphemeralTokenStore>,
}

#[async_trait]
impl TokenStore for FailSaveAndRollbackStore {
    async fn load(
        &self,
        key: &TokenKey,
    ) -> Result<Option<PersistedTokens>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.load(key).await
    }

    async fn save(
        &self,
        _fence: &meerkat_core::AdmissionGuard,
        _key: &TokenKey,
        _tokens: &PersistedTokens,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        Err(meerkat_auth_core::auth_store::TokenStoreError::Io(
            "injected save failure".to_string(),
        ))
    }

    async fn clear(
        &self,
        _fence: &meerkat_core::AdmissionGuard,
        _key: &TokenKey,
    ) -> Result<(), meerkat_auth_core::auth_store::TokenStoreError> {
        Err(meerkat_auth_core::auth_store::TokenStoreError::Io(
            "injected clear failure".to_string(),
        ))
    }

    async fn list(&self) -> Result<Vec<TokenKey>, meerkat_auth_core::auth_store::TokenStoreError> {
        self.inner.list().await
    }

    fn backend_name(&self) -> &'static str {
        "fail-save-and-rollback"
    }
}

/// A commit that fails after it consumed the attempt and cannot restore the
/// previous state leaves what is stored unsettled: the completion ends
/// `CommitUnsettled`, never a clean infrastructure failure. Once the
/// in-flight credential work settles, a read of the store reports the
/// outcome.
#[tokio::test]
async fn a_login_commit_whose_rollback_fails_is_unsettled() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let store = Arc::new(FailSaveAndRollbackStore {
        inner: Arc::clone(&inner),
    });
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store, Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        no_redirect_client(),
        test_auth_lease(),
    );
    let target = split_target(&base, "rollback-fails");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();

    let error = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect_err("a commit whose save and rollback fail never succeeds");

    assert!(
        matches!(
            &error,
            McpOAuthError::CommitUnsettled { server_name }
                if server_name == target.server_name()
        ),
        "a failed rollback leaves the outcome unsettled: {error:?}"
    );
    assert!(!error.is_refusal());
    // The commit consumed the attempt: it never completes again.
    assert_attempt_retired(&authority, &target, &start).await;
    assert_eq!(
        settle_in_flight_credential_mutations(Duration::from_secs(5)).await,
        CredentialSettlement::Settled
    );
    assert_eq!(
        inner.load(&target.token_key().unwrap()).await.unwrap(),
        None,
        "settled, the store reports that nothing landed"
    );
}

/// GUARD: a commit whose save fails but whose rollback succeeds stays a
/// terminal failure and publishes nothing.
#[tokio::test]
async fn a_login_commit_whose_rollback_succeeds_stays_terminal_and_publishes_nothing() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let store = Arc::new(FailNextSaveStore {
        inner: Arc::clone(&inner),
        fail_next_save: AtomicBool::new(true),
    });
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        no_redirect_client(),
        auth_lease.clone(),
    );
    let target = split_target(&base, "rollback-succeeds");
    let start = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();

    let error = authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect_err("a commit whose save fails never succeeds");

    assert_compensated_save_failure(&error, &target);
    assert!(
        !store.fail_next_save.load(Ordering::SeqCst),
        "the injected save failure must have been consumed"
    );
    assert_attempt_retired(&authority, &target, &start).await;
    assert_eq!(
        settle_in_flight_credential_mutations(Duration::from_secs(5)).await,
        CredentialSettlement::Settled
    );
    assert_eq!(
        inner.load(&target.token_key().unwrap()).await.unwrap(),
        None,
        "a rolled-back commit publishes nothing"
    );
    assert_ne!(
        auth_lease.snapshot(&target.lease_key().unwrap()).phase,
        Some(meerkat_core::handles::AuthLeasePhase::Valid),
        "the acquired lifecycle was rolled back with the save"
    );
}

// --- A status read runs the use rule ------------------------------------------

/// One logged-in MCP target, its store, its lifecycle and its fixture.
struct StatusShape {
    authority: FixtureAuthority,
    store: Arc<EphemeralTokenStore>,
    auth_lease: TestAuthAuthority,
    target: McpServerIdentity,
    state: Arc<TestState>,
}

impl StatusShape {
    async fn logged_in() -> Self {
        let (base, state) = spawn_oauth_fixture().await;
        let store = Arc::new(EphemeralTokenStore::new());
        let auth_lease = test_auth_lease();
        let authority = FixtureAuthority::with_fixture_http(
            ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
            recording_browser(Arc::clone(&state)),
            Client::new(),
            auth_lease.clone(),
        );
        let target = McpServerIdentity::from_server_config("status-shape", format!("{base}/mcp"))
            .with_expected_account("fixture-account-42")
            .unwrap();
        authority.interactive_login(&target, None).await.unwrap();
        Self {
            authority,
            store,
            auth_lease,
            target,
            state,
        }
    }

    /// The same store read by a fresh process: a new lifecycle owner that
    /// holds no lease for the credential.
    fn in_a_fresh_process(self) -> Self {
        let auth_lease = test_auth_lease();
        let authority = FixtureAuthority::with_fixture_http(
            ProviderAuthPersistence::new(self.store.clone(), Arc::new(InMemoryCoordinator::new())),
            recording_browser(Arc::clone(&self.state)),
            Client::new(),
            auth_lease.clone(),
        );
        Self {
            authority,
            auth_lease,
            ..self
        }
    }

    async fn edit_stored(&self, edit: impl FnOnce(&mut PersistedTokens)) {
        let key = self.target.token_key().unwrap();
        let mut tokens = self.store.load(&key).await.unwrap().unwrap();
        edit(&mut tokens);
        self.store
            .save(&meerkat_core::AdmissionGuard::none(), &key, &tokens)
            .await
            .unwrap();
    }
}

/// What a use does with the credential, in the status vocabulary.
fn use_outcome(used: &Result<Option<String>, McpOAuthError>) -> McpStoredCredentialPhase {
    match used {
        Ok(Some(_)) => McpStoredCredentialPhase::Authorized,
        Ok(None) => McpStoredCredentialPhase::AuthorizationRequired,
        Err(McpOAuthError::ReauthRequired { .. }) => McpStoredCredentialPhase::ReauthRequired,
        Err(other) => panic!("a use ended outside the status vocabulary: {other:?}"),
    }
}

/// A status read reports what the use path does next with the stored
/// credential, for every shape a stored credential can take: one rule, not a
/// projection beside it.
#[tokio::test]
async fn stored_credential_status_agrees_with_use_for_every_stored_shape() {
    let mut shapes: Vec<(&str, StatusShape, McpStoredCredentialPhase)> = Vec::new();

    let normal = StatusShape::logged_in().await;
    shapes.push((
        "a normal login",
        normal,
        McpStoredCredentialPhase::Authorized,
    ));

    let released = StatusShape::logged_in().await;
    released
        .auth_lease
        .release_credential_lifecycle(&released.target.lease_key().unwrap())
        .unwrap();
    shapes.push((
        "a released lease over the durable predecessor",
        released,
        McpStoredCredentialPhase::ReauthRequired,
    ));

    let invalid_marker = StatusShape::logged_in().await;
    invalid_marker
        .edit_stored(|tokens| {
            tokens.expires_at = tokens.expires_at.map(|at| at + chrono::Duration::hours(1));
        })
        .await;
    shapes.push((
        "an invalid marker payload",
        invalid_marker,
        McpStoredCredentialPhase::ReauthRequired,
    ));

    let fresh = StatusShape::logged_in().await.in_a_fresh_process();
    shapes.push((
        "a fresh process rehydrates the durable marker",
        fresh,
        McpStoredCredentialPhase::Authorized,
    ));

    let reauth_marker = StatusShape::logged_in().await;
    reauth_marker
        .edit_stored(|tokens| {
            tokens.metadata["meerkat_auth_lifecycle"]["phase"] =
                serde_json::Value::String("reauth_required".into());
        })
        .await;
    let reauth_marker = reauth_marker.in_a_fresh_process();
    shapes.push((
        "a durable marker that rehydrates into reauth",
        reauth_marker,
        McpStoredCredentialPhase::ReauthRequired,
    ));

    let expired = StatusShape::logged_in().await;
    republish_stored_tokens(
        &expired.authority,
        expired.store.as_ref(),
        &expired.target,
        |tokens| {
            tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
            tokens.refresh_token = None;
        },
    )
    .await;
    shapes.push((
        "an expired credential without a refresh token",
        expired,
        McpStoredCredentialPhase::ReauthRequired,
    ));

    let emptied = StatusShape::logged_in().await;
    emptied
        .store
        .clear(
            &meerkat_core::AdmissionGuard::none(),
            &emptied.target.token_key().unwrap(),
        )
        .await
        .unwrap();
    shapes.push((
        "an empty store over a live lease",
        emptied,
        McpStoredCredentialPhase::AuthorizationRequired,
    ));

    for (name, shape, expected) in shapes {
        let status = shape
            .authority
            .stored_credential_status(&shape.target)
            .await
            .unwrap_or_else(|error| panic!("{name}: status failed: {error:?}"))
            .unwrap_or_else(|| panic!("{name}: status read nothing"));
        let used = shape.authority.stored_bearer_token(&shape.target).await;
        assert_eq!(status.phase, expected, "{name}: status");
        assert_eq!(
            use_outcome(&used),
            status.phase,
            "{name}: use after status {used:?}"
        );
    }
}

// --- What a failed start admitted -------------------------------------------

/// A start refused before its flow owner's start admitted nothing and says
/// so, beside the error the existing start returns for it. Nothing is
/// pending afterwards.
#[tokio::test]
async fn a_refused_mcp_start_admitted_nothing() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));

    // No account selected: refused before discovery, on both redirects.
    let unselected =
        McpServerIdentity::from_server_config("start-unselected", format!("{base}/mcp"));
    let failure = authority
        .login_start_with_admission(&unselected, SPLIT_REDIRECT, None)
        .await
        .expect_err("an unselected target is refused");
    assert!(
        matches!(failure.error, McpOAuthError::AccountSelectionRequired),
        "{failure:?}"
    );
    assert_eq!(failure.admission, OAuthStartAdmission::NotAdmitted);
    let failure = authority
        .login_start_registered_with_admission(&unselected, &registered_base(), None)
        .await
        .expect_err("an unselected target is refused");
    assert!(
        matches!(failure.error, McpOAuthError::AccountSelectionRequired),
        "{failure:?}"
    );
    assert_eq!(failure.admission, OAuthStartAdmission::NotAdmitted);
    assert!(matches!(
        authority
            .login_start(&unselected, SPLIT_REDIRECT, None)
            .await,
        Err(McpOAuthError::AccountSelectionRequired)
    ));

    // A redirect that is not loopback: refused before any network.
    let target = split_target(&base, "start-bad-redirect");
    let failure = authority
        .login_start_with_admission(&target, "https://app.example/callback", None)
        .await
        .expect_err("a redirect that is not loopback is refused");
    assert!(
        matches!(
            failure.error,
            McpOAuthError::Verification(ConnectorOAuthRefusal::InvalidDescriptor)
        ),
        "{failure:?}"
    );
    assert_eq!(failure.admission, OAuthStartAdmission::NotAdmitted);
    assert!(matches!(
        authority
            .login_start(&target, "https://app.example/callback", None)
            .await,
        Err(McpOAuthError::Verification(
            ConnectorOAuthRefusal::InvalidDescriptor
        ))
    ));
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);

    // Discovery fails: the authorization-server metadata redirects.
    let target = split_target(&base, "start-discovery-fails");
    state
        .redirect_authorization_metadata
        .store(true, Ordering::SeqCst);
    let failure = authority
        .login_start_with_admission(&target, SPLIT_REDIRECT, None)
        .await
        .expect_err("discovery fails");
    assert_eq!(failure.admission, OAuthStartAdmission::NotAdmitted);
    let existing = authority
        .login_start(&target, SPLIT_REDIRECT, None)
        .await
        .expect_err("discovery fails");
    assert_eq!(format!("{:?}", failure.error), format!("{existing:?}"));
    state
        .redirect_authorization_metadata
        .store(false, Ordering::SeqCst);
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
    assert!(state.registration_requests.lock().is_empty());
}

/// The scope of `NotAdmitted`: a start that fails while joining
/// the pending attempt admitted nothing and says so, and the attempt it
/// would have joined stays pending for its own start.
#[tokio::test]
async fn a_start_that_cannot_join_admitted_nothing_and_the_pending_attempt_stays() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "start-join-fails");
    let first = authority
        .login_start_with_admission(&target, SPLIT_REDIRECT, None)
        .await
        .unwrap();
    assert_eq!(first.disposition, McpOAuthLoginDisposition::Started);

    const JOINING_REDIRECT: &str = "http://127.0.0.1:10/mcp/oauth/callback";
    state
        .redirect_authorization_metadata
        .store(true, Ordering::SeqCst);
    let failure = authority
        .login_start_with_admission(&target, JOINING_REDIRECT, None)
        .await
        .expect_err("the join's metadata fetch fails");
    assert_eq!(failure.admission, OAuthStartAdmission::NotAdmitted);
    let existing = authority
        .login_start(&target, JOINING_REDIRECT, None)
        .await
        .expect_err("the join's metadata fetch fails");
    assert_eq!(format!("{:?}", failure.error), format!("{existing:?}"));
    state
        .redirect_authorization_metadata
        .store(false, Ordering::SeqCst);

    assert_eq!(
        authority
            .pending_attempt(&target)
            .unwrap()
            .map(|pending| pending.attempt_ref),
        Some(first.attempt_ref())
    );
    let joined = authority
        .login_start_with_admission(&target, JOINING_REDIRECT, None)
        .await
        .unwrap();
    assert_eq!(joined.disposition, McpOAuthLoginDisposition::Joined);
    assert_eq!(joined.state, first.state);
    authority.login_cancel(&target, &first).unwrap();
    assert_eq!(authority.pending_attempt(&target).unwrap(), None);
}

/// The flow owner's account of a failed start reaches the caller as it is,
/// and the existing start returns the same error.
#[tokio::test]
async fn a_failed_start_reports_its_flow_owners_admission() {
    let (base, _state) = spawn_oauth_fixture().await;
    let runtime_store = memory_runtime_store();
    let (authority, flows) = fault_injecting_authority(&runtime_store);
    for (index, admission) in [
        OAuthStartAdmission::Retired,
        OAuthStartAdmission::RetirementUnconfirmed {
            attempt_ref: OAuthBrowserActionRef::project("reported-state"),
        },
        OAuthStartAdmission::Unknown,
    ]
    .into_iter()
    .enumerate()
    {
        let target = split_target(&base, &format!("start-reported-{index}"));
        *flows.failed_start.lock() = Some(admission.clone());
        let failure = authority
            .login_start_with_admission(&target, SPLIT_REDIRECT, None)
            .await
            .expect_err("the flow owner's start fails");
        assert_eq!(failure.admission, admission);
        assert!(
            matches!(
                failure.error,
                McpOAuthError::Flow(OAuthFlowError::PersistenceFailed { .. })
            ),
            "{failure:?}"
        );
        assert!(matches!(
            authority.login_start(&target, SPLIT_REDIRECT, None).await,
            Err(McpOAuthError::Flow(
                OAuthFlowError::PersistenceFailed { .. }
            ))
        ));
        *flows.failed_start.lock() = None;
    }
}

// --- Host-registered (fixed) client profiles -----------------------------------

/// The fixed client's registered id and its secrets. The secrets are
/// canaries: none may appear in an error, `Debug` or `Display` text, a URL or
/// a stored credential.
const FIXED_CLIENT_ID: &str = "registered-client-7";
const FIXED_CLIENT_SECRET: &str = "fixed-client-secret-canary/+=~";
const ROTATED_CLIENT_SECRET: &str = "rotated-client-secret-canary";

/// The host's own admission of every profile update.
struct AdmitAll;

impl meerkat_core::AdministrationEntry for AdmitAll {
    fn enter(
        &self,
    ) -> Result<meerkat_core::EnteredAdministration, meerkat_core::AdministrationEntryRefusal> {
        Ok(meerkat_core::EnteredAdministration::admitted())
    }
}

fn admit_all() -> Arc<dyn meerkat_core::AdministrationEntry> {
    Arc::new(AdmitAll)
}

/// An entry check that refuses the caller.
struct RefuseEntry;

impl meerkat_core::AdministrationEntry for RefuseEntry {
    fn enter(
        &self,
    ) -> Result<meerkat_core::EnteredAdministration, meerkat_core::AdministrationEntryRefusal> {
        Err(meerkat_core::AdministrationEntryRefusal::NotAdministrator)
    }
}

/// An authorization server that offers no dynamic client registration and
/// authenticates the fixed client by `method` at its token endpoint.
async fn spawn_fixed_client_fixture(method: McpOAuthClientAuthMethod) -> (String, Arc<TestState>) {
    let (base, state) = spawn_oauth_fixture().await;
    *state.include_registration_endpoint.lock() = false;
    require_fixed_client(&state, method, FIXED_CLIENT_SECRET);
    (base, state)
}

/// The token endpoint authenticates the fixed client by `method` with
/// `secret` from now on.
fn require_fixed_client(state: &TestState, method: McpOAuthClientAuthMethod, secret: &str) {
    *state.required_client_auth.lock() = Some(RequiredClientAuth {
        method,
        client_id: FIXED_CLIENT_ID.to_owned(),
        secret: secret.to_owned(),
    });
}

fn fixed_client_profile(
    issuer: &str,
    redirect: &str,
    method: McpOAuthClientAuthMethod,
    secret: &str,
) -> McpOAuthClientProfile {
    McpOAuthClientProfile::new(
        issuer,
        FIXED_CLIENT_ID,
        redirect,
        method,
        McpOAuthClientSecret::new(secret),
    )
}

/// Install the fixed client for `target` on the host's registered callback
/// (its derived registered redirect), returning that redirect.
async fn install_registered_fixed_client(
    authority: &McpOAuthAuthority,
    issuer: &str,
    target: &McpServerIdentity,
    method: McpOAuthClientAuthMethod,
) -> String {
    let redirect = authority
        .registered_redirect_uri(target, &registered_base())
        .unwrap();
    authority
        .install_client_profile_entered(
            target,
            fixed_client_profile(issuer, &redirect, method, FIXED_CLIENT_SECRET),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("the host installs the fixed client");
    redirect
}

/// A login on the host's registered callback, completed from its custody.
async fn registered_fixed_client_login(
    authority: &McpOAuthAuthority,
    target: &McpServerIdentity,
) -> McpOAuthLoginComplete {
    let start = authority
        .login_start_registered(target, &registered_base(), None)
        .await
        .expect("the fixed client starts without registration");
    authority
        .login_complete_registered(
            target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .expect("the fixed client completes from the host's custody")
}

/// The token request at `index` authenticated the fixed client with
/// `secret`, by exactly `method` and by no other means.
fn assert_fixed_client_authenticated(
    state: &TestState,
    index: usize,
    method: McpOAuthClientAuthMethod,
    secret: &str,
) {
    let body = state.token_requests.lock()[index].clone();
    let authorization = state.token_authorizations.lock()[index].clone();
    match method {
        McpOAuthClientAuthMethod::ClientSecretBasic => {
            assert_eq!(
                authorization.as_deref().and_then(basic_credentials),
                Some((FIXED_CLIENT_ID.to_owned(), secret.to_owned())),
                "token request {index} authenticates by HTTP Basic"
            );
            assert!(body.get("client_secret").is_none(), "request {index}");
            assert!(body.get("client_id").is_none(), "request {index}");
        }
        McpOAuthClientAuthMethod::ClientSecretPost => {
            assert_eq!(authorization, None, "token request {index} sends no Basic");
            assert_eq!(body["client_id"], FIXED_CLIENT_ID, "request {index}");
            assert_eq!(body["client_secret"], secret, "request {index}");
        }
        McpOAuthClientAuthMethod::None => {
            assert_eq!(authorization, None, "token request {index} sends no Basic");
            assert_eq!(body["client_id"], FIXED_CLIENT_ID, "request {index}");
            assert!(body.get("client_secret").is_none(), "request {index}");
        }
        other => panic!("unexpected client authentication method {other:?}"),
    }
}

/// The stored credential of `target` is due for a refresh.
async fn expire_stored_credential(
    authority: &FixtureAuthority,
    store: &dyn TokenStore,
    target: &McpServerIdentity,
) {
    republish_stored_tokens(authority, store, target, |tokens| {
        tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    })
    .await;
}

/// The custody key of `target`'s client profile.
fn client_profile_key(target: &McpServerIdentity) -> TokenKey {
    let slot = target.auth_binding_ref().unwrap();
    TokenKey::mcp_oauth_client(slot.realm, slot.binding)
}

fn client_profile_refusal<T: std::fmt::Debug>(
    result: Result<T, McpOAuthError>,
) -> McpOAuthClientProfileRefusal {
    match result {
        Err(McpOAuthError::ClientProfile { refusal, .. }) => refusal,
        other => panic!("expected a client profile refusal, got {other:?}"),
    }
}

/// The hosted path: an authorization server without dynamic client
/// registration and the fixed client on the host's registered callback.
/// The authorization request names the fixed client and its registered
/// redirect with PKCE S256, nothing is registered, the code exchange and
/// every refresh authenticate the client by its method, and each rotated
/// refresh token is stored and presented by the next refresh.
async fn registered_fixed_client_logs_in_and_refreshes(method: McpOAuthClientAuthMethod) {
    let (base, state) = spawn_fixed_client_fixture(method).await;
    state.rotate_refresh_tokens.store(true, Ordering::SeqCst);
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "fixed-registered");
    let redirect = install_registered_fixed_client(&authority, &base, &target, method).await;

    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .expect("the fixed client starts without registration");
    assert_eq!(start.disposition, McpOAuthLoginDisposition::Started);
    assert_eq!(start.redirect_uri, redirect);
    let query: HashMap<String, String> = reqwest::Url::parse(&start.authorize_url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(query["client_id"], FIXED_CLIENT_ID);
    assert_eq!(query["redirect_uri"], redirect);
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(!query["code_challenge"].is_empty());
    assert!(!query.contains_key("client_secret"));
    assert!(state.registration_requests.lock().is_empty());
    assert!(
        !state
            .request_paths
            .lock()
            .iter()
            .any(|path| path == "/register"),
        "nothing is registered"
    );

    let complete = authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .expect("the fixed client completes from the host's custody");
    assert_eq!(complete.account_id.as_deref(), Some("fixture-account-42"));
    assert!(complete.has_refresh_token);
    {
        let requests = state.token_requests.lock();
        assert_eq!(requests[0]["grant_type"], "authorization_code");
        assert_eq!(requests[0]["redirect_uri"], redirect.as_str());
        assert!(
            requests[0]["code_verifier"]
                .as_str()
                .is_some_and(|v| !v.is_empty())
        );
    }
    assert_fixed_client_authenticated(&state, 0, method, FIXED_CLIENT_SECRET);

    // The credential names the fixed client and its method, never the
    // secret, and needs no registration endpoint.
    let key = target.token_key().unwrap();
    let stored = store.load(&key).await.unwrap().unwrap();
    assert_eq!(stored.metadata["client"]["client_id"], FIXED_CLIENT_ID);
    assert_eq!(
        stored.metadata["client"]["token_endpoint_auth_method"],
        method.as_str()
    );
    assert!(stored.metadata["client"].get("client_secret").is_none());
    assert!(
        stored.metadata["discovery"]
            .get("registration_endpoint")
            .is_none()
    );
    assert_eq!(stored.refresh_token.as_deref(), Some("refresh-token-1"));
    assert!(!stored.metadata.to_string().contains(FIXED_CLIENT_SECRET));

    for (round, presented) in [(1, "refresh-token-1"), (2, "refresh-token-2")] {
        expire_stored_credential(&authority, store.as_ref(), &target).await;
        assert_eq!(
            authority
                .stored_bearer_token(&target)
                .await
                .unwrap()
                .as_deref(),
            Some("access-token"),
            "refresh {round} lands"
        );
        {
            let requests = state.token_requests.lock();
            assert_eq!(requests[round]["grant_type"], "refresh_token");
            assert_eq!(
                requests[round]["refresh_token"], presented,
                "refresh {round} presents the newest refresh token"
            );
        }
        assert_fixed_client_authenticated(&state, round, method, FIXED_CLIENT_SECRET);
        let stored = store.load(&key).await.unwrap().unwrap();
        assert_eq!(
            stored.refresh_token,
            Some(format!("refresh-token-{}", round + 1)),
            "refresh {round} stores the rotated refresh token"
        );
        assert_eq!(stored.metadata["client"]["client_id"], FIXED_CLIENT_ID);
    }
    assert_eq!(state.token_requests.lock().len(), 3);
    assert!(state.registration_requests.lock().is_empty());
}

#[tokio::test]
async fn registered_fixed_client_authenticates_by_client_secret_post() {
    registered_fixed_client_logs_in_and_refreshes(McpOAuthClientAuthMethod::ClientSecretPost).await;
}

#[tokio::test]
async fn registered_fixed_client_authenticates_by_client_secret_basic() {
    registered_fixed_client_logs_in_and_refreshes(McpOAuthClientAuthMethod::ClientSecretBasic)
        .await;
}

/// Without a profile, the same server refuses exactly as before: dynamic
/// registration needs the registration endpoint it does not publish, on the
/// registered callback and the loopback route alike.
#[tokio::test]
async fn without_a_profile_a_server_without_registration_refuses_as_before() {
    let (base, state) =
        spawn_fixed_client_fixture(McpOAuthClientAuthMethod::ClientSecretPost).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-absent");
    for refused in [
        authority
            .login_start_registered(&target, &registered_base(), None)
            .await,
        authority.login_start(&target, SPLIT_REDIRECT, None).await,
    ] {
        let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
            panic!("expected the registration refusal, got {refused:?}");
        };
        assert_eq!(
            reason,
            "authorization server metadata has no registration_endpoint"
        );
    }
    assert!(authority.pending_attempt(&target).unwrap().is_none());
    assert!(state.token_requests.lock().is_empty());
    assert!(state.registration_requests.lock().is_empty());
    assert!(
        !state
            .request_paths
            .lock()
            .iter()
            .any(|path| path == "/authorize")
    );
}

/// A profile is bound to its credential slot. It is never used for another
/// server or for the same server under another credential owner (realm);
/// its row copied into another slot is refused typed before any request;
/// and a server whose resource does not name the profile's issuer is
/// refused typed before any attempt exists.
#[tokio::test]
async fn a_fixed_client_is_bound_to_its_server_issuer_and_owner() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let server_a = split_target(&base, "fixed-server-a");
    let server_b = split_target(&base, "fixed-server-b");
    install_registered_fixed_client(&authority, &base, &server_a, method).await;

    // Server B has no profile: its login is the dynamic registration this
    // server does not offer, and A's client is never sent for it.
    let refused = authority
        .login_start_registered(&server_b, &registered_base(), None)
        .await;
    assert!(
        matches!(refused, Err(McpOAuthError::DiscoveryFailed { .. })),
        "{refused:?}"
    );
    assert_eq!(authority.client_profile(&server_b).await.unwrap(), None);

    // Server A under another credential owner: the realm's own slot has no
    // profile.
    let realm_b = meerkat_core::connection::RealmId::parse("realm-b").unwrap();
    let other_owner = authority.native.clone().in_realm(realm_b.clone());
    assert_eq!(other_owner.client_profile(&server_a).await.unwrap(), None);
    let refused = other_owner
        .login_start_registered(&server_a, &registered_base(), None)
        .await;
    assert!(
        matches!(refused, Err(McpOAuthError::DiscoveryFailed { .. })),
        "{refused:?}"
    );

    // A's profile row copied into B's slot and into the other owner's slot.
    let row = store
        .load(&client_profile_key(&server_a))
        .await
        .unwrap()
        .unwrap();
    store
        .save(
            &meerkat_core::AdmissionGuard::none(),
            &client_profile_key(&server_b),
            &row,
        )
        .await
        .unwrap();
    store
        .save(
            &meerkat_core::AdmissionGuard::none(),
            &client_profile_key(&server_a.clone().in_realm(realm_b)),
            &row,
        )
        .await
        .unwrap();
    let requests_before = state.request_paths.lock().len();
    for refused in [
        authority
            .login_start_registered(&server_b, &registered_base(), None)
            .await,
        other_owner
            .login_start_registered(&server_a, &registered_base(), None)
            .await,
    ] {
        assert_eq!(
            client_profile_refusal(refused),
            McpOAuthClientProfileRefusal::BindingMismatch
        );
    }
    assert_eq!(
        state.request_paths.lock().len(),
        requests_before,
        "a misplaced profile sends nothing"
    );

    // The server's resource names another authorization server than the
    // profile's issuer.
    let server_c = split_target(&base, "fixed-server-c");
    let redirect = authority
        .registered_redirect_uri(&server_c, &registered_base())
        .unwrap();
    authority
        .install_client_profile_entered(
            &server_c,
            fixed_client_profile(
                "https://issuer.other.example",
                &redirect,
                method,
                FIXED_CLIENT_SECRET,
            ),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    assert_eq!(
        client_profile_refusal(
            authority
                .login_start_registered(&server_c, &registered_base(), None)
                .await
        ),
        McpOAuthClientProfileRefusal::IssuerMismatch
    );
    assert!(authority.pending_attempt(&server_c).unwrap().is_none());
    assert!(state.token_requests.lock().is_empty());
    assert!(state.registration_requests.lock().is_empty());
    assert!(
        !state
            .request_paths
            .lock()
            .iter()
            .any(|path| path == "/authorize")
    );
}

/// The client secret never reaches an error, `Debug` or `Display` text, a
/// URL or a stored credential's facts, including when the authorization
/// server echoes it back in a refusal.
#[tokio::test]
async fn the_client_secret_never_appears_in_errors_debug_or_display() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "fixed-redaction");
    let redirect = install_registered_fixed_client(&authority, &base, &target, method).await;
    let profile = fixed_client_profile(&base, &redirect, method, FIXED_CLIENT_SECRET);
    let mut rendered = vec![format!("{profile:?} {profile:#?}")];
    let mut errors = vec![
        // An install over the installed profile.
        authority
            .install_client_profile_entered(&target, profile, Some(&registered_base()), admit_all())
            .await
            .unwrap_err(),
        // An invalid profile.
        authority
            .install_client_profile_entered(
                &split_target(&base, "fixed-invalid"),
                fixed_client_profile(&base, "http://127.0.0.1/", method, FIXED_CLIENT_SECRET),
                Some(&registered_base()),
                admit_all(),
            )
            .await
            .unwrap_err(),
        // A start on another redirect than the profile's.
        authority
            .login_start(&target, SPLIT_REDIRECT, None)
            .await
            .unwrap_err(),
    ];

    // A code exchange the server refuses, echoing the presented secret.
    require_fixed_client(&state, method, "a-secret-the-server-expects");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    rendered.push(format!("{start:?} {}", start.authorize_url));
    errors.push(
        authority
            .login_complete_registered(
                &target,
                registered_callback(&start, &start.state, &handle_of(&start)),
            )
            .await
            .unwrap_err(),
    );
    // A refresh the server refuses the same way.
    require_fixed_client(&state, method, FIXED_CLIENT_SECRET);
    let complete = registered_fixed_client_login(&authority, &target).await;
    rendered.push(format!("{complete:?}"));
    require_fixed_client(&state, method, "a-secret-the-server-expects");
    expire_stored_credential(&authority, store.as_ref(), &target).await;
    errors.push(authority.stored_bearer_token(&target).await.unwrap_err());
    // Positive control: the server echoed the secret both times.
    let echoed = state
        .token_error_responses
        .lock()
        .iter()
        .filter(|response| response["body"]["error_description"] == FIXED_CLIENT_SECRET)
        .count();
    assert_eq!(echoed, 2);

    for error in &errors {
        rendered.push(format!("{error} {error:?}"));
    }
    rendered.push(format!(
        "{:?}",
        authority.client_profile(&target).await.unwrap()
    ));
    for key in store.list().await.unwrap() {
        let row = store.load(&key).await.unwrap().unwrap();
        rendered.push(format!("{key} {row:?} {}", row.metadata));
    }
    let encoded = urlencoding::encode(FIXED_CLIENT_SECRET).into_owned();
    for text in &rendered {
        assert!(!text.contains(FIXED_CLIENT_SECRET), "secret leaked: {text}");
        assert!(!text.contains(&encoded), "encoded secret leaked: {text}");
    }
}

/// The profile and its secret are kept in the host's credential store: a
/// store reopened from the same directory, as by a restarted host, holds
/// them, and a login through it authenticates the fixed client.
#[tokio::test]
async fn fixed_client_custody_survives_a_store_reopen() {
    use meerkat_auth_core::auth_store::{FileLockCoordinator, FileTokenStore};
    let method = McpOAuthClientAuthMethod::ClientSecretBasic;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let temp = tempfile::tempdir().unwrap();
    let credentials = temp.path().join("credentials");
    let target = split_target(&base, "fixed-reopen");
    // Two slots of the client in two realms on the central callback.
    let central_target = split_target(&base, "fixed-reopen-central");
    let redirect = {
        let installing = FixtureAuthority::with_fixture_http(
            ProviderAuthPersistence::new(
                Arc::new(FileTokenStore::new(&credentials)),
                Arc::new(FileLockCoordinator::new(credentials.join("refresh-locks"))),
            ),
            recording_browser(Arc::clone(&state)),
            no_redirect_client(),
            test_auth_lease(),
        );
        central_callback_slots(&installing, &base, &central_target).await;
        install_registered_fixed_client(&installing, &base, &target, method).await
    };

    let reopened_store: Arc<dyn TokenStore> = Arc::new(FileTokenStore::new(&credentials));
    let reopened = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(
            Arc::clone(&reopened_store),
            Arc::new(FileLockCoordinator::new(credentials.join("refresh-locks"))),
        ),
        recording_browser(Arc::clone(&state)),
        no_redirect_client(),
        test_auth_lease(),
    );
    let installed = reopened
        .client_profile(&target)
        .await
        .unwrap()
        .expect("the profile survives the reopen");
    assert_eq!(installed.client_id, FIXED_CLIENT_ID);
    assert_eq!(installed.redirect_uri, redirect);
    assert_eq!(installed.auth_method, method);
    assert_eq!(installed.issuer, base);
    assert!(
        reopened_store
            .list()
            .await
            .unwrap()
            .iter()
            .any(TokenKey::is_mcp_oauth_client)
    );
    // Each central slot reads back its own profile on the central callback,
    // secret-free.
    for realm in ["realm-a", "realm-b"] {
        let installed = reopened
            .native
            .clone()
            .in_realm(meerkat_core::connection::RealmId::parse(realm).unwrap())
            .client_profile(&central_target)
            .await
            .unwrap()
            .expect("the central profile survives the reopen");
        assert_eq!(installed.redirect_uri, REGISTERED_BASE, "{realm}");
        assert_eq!(installed.client_id, FIXED_CLIENT_ID, "{realm}");
        assert!(
            !format!("{installed:?}").contains(FIXED_CLIENT_SECRET),
            "{realm}: {installed:?}"
        );
    }
    registered_fixed_client_login(&reopened, &target).await;
    assert_fixed_client_authenticated(&state, 0, method, FIXED_CLIENT_SECRET);
    assert!(state.registration_requests.lock().is_empty());
}

#[derive(Debug, Clone, Copy)]
enum ProfileChange {
    Remove,
    ReplaceClient,
    RotateUnaccepted,
}

/// A credential minted under a fixed client refreshes only under that
/// exact client. With the profile removed, replaced by another client, or
/// its secret rotated to one the server does not accept, the refresh ends
/// with the typed reauthorization error: nothing is registered, no refresh
/// is sent as a public client, and the credential is closed for a new
/// login.
#[tokio::test]
async fn a_removed_replaced_or_unaccepted_profile_ends_the_credential_without_fallback() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        no_redirect_client(),
        auth_lease.clone(),
    );
    for change in [
        ProfileChange::Remove,
        ProfileChange::ReplaceClient,
        ProfileChange::RotateUnaccepted,
    ] {
        let target = split_target(&base, &format!("fixed-change-{change:?}").to_lowercase());
        let redirect = install_registered_fixed_client(&authority, &base, &target, method).await;
        registered_fixed_client_login(&authority, &target).await;
        let requests_before = state.token_requests.lock().len();
        match change {
            ProfileChange::Remove => authority
                .remove_client_profile_entered(&target, admit_all())
                .await
                .unwrap(),
            ProfileChange::ReplaceClient => authority
                .replace_client_profile_entered(
                    &target,
                    McpOAuthClientProfile::new(
                        &base,
                        "another-client",
                        &redirect,
                        method,
                        McpOAuthClientSecret::new(FIXED_CLIENT_SECRET),
                    ),
                    Some(&registered_base()),
                    admit_all(),
                )
                .await
                .unwrap(),
            ProfileChange::RotateUnaccepted => authority
                .replace_client_profile_entered(
                    &target,
                    fixed_client_profile(&base, &redirect, method, ROTATED_CLIENT_SECRET),
                    Some(&registered_base()),
                    admit_all(),
                )
                .await
                .unwrap(),
        }
        expire_stored_credential(&authority, store.as_ref(), &target).await;
        let refused = authority.stored_bearer_token(&target).await;
        assert!(
            matches!(refused, Err(McpOAuthError::ReauthRequired { .. })),
            "{change:?}: {refused:?}"
        );
        let sent = state.token_requests.lock().len() - requests_before;
        match change {
            // Nothing could authenticate the refresh: nothing was sent.
            ProfileChange::Remove | ProfileChange::ReplaceClient => {
                assert_eq!(sent, 0, "{change:?}");
            }
            // The rotated secret was sent, and the server refused it.
            ProfileChange::RotateUnaccepted => {
                assert_eq!(sent, 1, "{change:?}");
                assert_fixed_client_authenticated(
                    &state,
                    requests_before,
                    method,
                    ROTATED_CLIENT_SECRET,
                );
            }
        }
        assert_eq!(
            auth_lease.snapshot(&target.lease_key().unwrap()).phase,
            Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
            "{change:?}"
        );
        assert!(
            store
                .load(&target.token_key().unwrap())
                .await
                .unwrap()
                .is_none(),
            "{change:?}: the credential is closed for a new login"
        );
        assert_eq!(
            authority.stored_bearer_token(&target).await.unwrap(),
            None,
            "{change:?}: a later use asks for a login and refreshes nothing"
        );
    }
    assert!(state.registration_requests.lock().is_empty());
    // Every token request carried the client's secret: none was sent as a
    // public client.
    for (index, request) in state.token_requests.lock().iter().enumerate() {
        assert!(
            request.get("client_secret").is_some(),
            "token request {index} authenticates the client"
        );
    }
}

/// Rotating the secret keeps the profile's meaning: the credential keeps
/// refreshing, authenticated with the new secret.
#[tokio::test]
async fn a_rotated_secret_authenticates_the_next_refresh() {
    let method = McpOAuthClientAuthMethod::ClientSecretBasic;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "fixed-rotated");
    let redirect = install_registered_fixed_client(&authority, &base, &target, method).await;
    registered_fixed_client_login(&authority, &target).await;
    authority
        .replace_client_profile_entered(
            &target,
            fixed_client_profile(&base, &redirect, method, ROTATED_CLIENT_SECRET),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    require_fixed_client(&state, method, ROTATED_CLIENT_SECRET);
    expire_stored_credential(&authority, store.as_ref(), &target).await;
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
    assert_fixed_client_authenticated(&state, 1, method, ROTATED_CLIENT_SECRET);
}

/// An attempt started under a profile completes only under it: with the
/// profile removed or replaced in between, the completion refuses typed
/// before any request, retires the attempt, and never exchanges the code as
/// a public client.
#[tokio::test]
async fn a_completion_whose_profile_changed_refuses_and_retires_the_attempt() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    for (index, remove) in [true, false].into_iter().enumerate() {
        let target = split_target(&base, &format!("fixed-changed-{index}"));
        let redirect = install_registered_fixed_client(&authority, &base, &target, method).await;
        let start = authority
            .login_start_registered(&target, &registered_base(), None)
            .await
            .unwrap();
        if remove {
            authority
                .remove_client_profile_entered(&target, admit_all())
                .await
                .unwrap();
        } else {
            authority
                .replace_client_profile_entered(
                    &target,
                    McpOAuthClientProfile::new(
                        &base,
                        "another-client",
                        &redirect,
                        method,
                        McpOAuthClientSecret::new(FIXED_CLIENT_SECRET),
                    ),
                    Some(&registered_base()),
                    admit_all(),
                )
                .await
                .unwrap();
        }
        let paths_before = state.request_paths.lock().len();
        assert_eq!(
            client_profile_refusal(
                authority
                    .login_complete_registered(
                        &target,
                        registered_callback(&start, &start.state, &handle_of(&start)),
                    )
                    .await
            ),
            McpOAuthClientProfileRefusal::Changed
        );
        assert_eq!(
            state.request_paths.lock().len(),
            paths_before,
            "nothing was sent"
        );
        assert!(
            authority.pending_attempt(&target).unwrap().is_none(),
            "the attempt is retired"
        );
    }
    assert!(state.token_requests.lock().is_empty());
}

/// The loopback route with a fixed client: the host's listener binds
/// exactly the profile's registered loopback redirect and the login
/// completes with the client authenticated. A start on any other loopback
/// redirect, and a loopback login under a profile registered for the
/// `https` callback, are refused typed before anything is admitted.
#[tokio::test]
async fn loopback_fixed_client_binds_its_registered_redirect_and_authenticates() {
    let method = McpOAuthClientAuthMethod::ClientSecretBasic;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-loopback");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let redirect = format!("http://127.0.0.1:{port}/mcp/oauth/callback");
    authority
        .install_client_profile_entered(
            &target,
            fixed_client_profile(&base, &redirect, method, FIXED_CLIENT_SECRET),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();

    assert_eq!(
        client_profile_refusal(authority.login_start(&target, SPLIT_REDIRECT, None).await),
        McpOAuthClientProfileRefusal::RedirectMismatch
    );
    assert!(authority.pending_attempt(&target).unwrap().is_none());

    let pending = started_loopback_login(&authority, &target).await;
    assert_eq!(pending.start().redirect_uri, redirect);
    let query: HashMap<String, String> = reqwest::Url::parse(&pending.start().authorize_url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(query["client_id"], FIXED_CLIENT_ID);
    assert_eq!(query["redirect_uri"], redirect);
    assert_eq!(query["code_challenge_method"], "S256");
    follow_authorize(&pending.start().authorize_url).await;
    let complete = pending
        .complete(MCP_INTERACTIVE_LOGIN_TIMEOUT)
        .await
        .expect("the loopback login completes");
    assert_eq!(complete.account_id.as_deref(), Some("fixture-account-42"));
    assert_eq!(
        state.token_requests.lock()[0]["redirect_uri"],
        redirect.as_str()
    );
    assert_fixed_client_authenticated(&state, 0, method, FIXED_CLIENT_SECRET);
    assert!(state.registration_requests.lock().is_empty());

    let registered_only = split_target(&base, "fixed-registered-only");
    install_registered_fixed_client(&authority, &base, &registered_only, method).await;
    match authority.begin_loopback_login(&registered_only, None).await {
        Err(McpOAuthError::ClientProfile {
            refusal: McpOAuthClientProfileRefusal::RedirectMismatch,
            ..
        }) => {}
        Err(other) => panic!("expected a redirect refusal, got {other:?}"),
        Ok(_) => panic!("a profile registered for the https callback is no loopback client"),
    }
    assert!(
        authority
            .pending_attempt(&registered_only)
            .unwrap()
            .is_none()
    );
}

/// A free loopback redirect on `127.0.0.1` for a fixed client.
fn free_loopback_redirect() -> String {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    format!("http://127.0.0.1:{port}/mcp/oauth/callback")
}

/// A public pre-registered client (client id, no secret) against an
/// authorization server without dynamic registration: the loopback login
/// binds the profile's redirect, requests the profile's scopes with PKCE
/// S256 and registers nothing; the code exchange and every refresh send the
/// `client_id` with no client authentication (no Basic header, no
/// `client_secret`). With the profile removed, the credential's refresh
/// ends typed and sends nothing.
#[tokio::test]
async fn public_fixed_client_logs_in_and_refreshes_without_registration() {
    let method = McpOAuthClientAuthMethod::None;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    state.rotate_refresh_tokens.store(true, Ordering::SeqCst);
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "fixed-public");
    let redirect = free_loopback_redirect();
    // The fixture's server names only `mcp.read` and advertises no
    // `offline_access`: a request for it comes from the profile alone.
    authority
        .install_client_profile_entered(
            &target,
            McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, &redirect)
                .with_scopes(["mcp.read", "offline_access"]),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("the host installs the public client");
    let installed = authority.client_profile(&target).await.unwrap().unwrap();
    assert_eq!(installed.auth_method, McpOAuthClientAuthMethod::None);
    assert_eq!(installed.redirect_uri, redirect);
    let profile_row = store.load(&client_profile_key(&target)).await.unwrap();
    assert_eq!(
        profile_row.unwrap().primary_secret,
        None,
        "no secret is kept"
    );

    let pending = started_loopback_login(&authority, &target).await;
    assert_eq!(pending.start().redirect_uri, redirect);
    let query: HashMap<String, String> = reqwest::Url::parse(&pending.start().authorize_url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(query["client_id"], FIXED_CLIENT_ID);
    assert_eq!(query["redirect_uri"], redirect);
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(!query["code_challenge"].is_empty());
    assert!(!query.contains_key("client_secret"));
    assert_eq!(
        authorize_scopes(&pending.start().authorize_url),
        ["mcp.read".to_owned(), "offline_access".to_owned()].into(),
        "the profile's scopes are requested: {}",
        pending.start().authorize_url
    );
    follow_authorize(&pending.start().authorize_url).await;
    let complete = pending
        .complete(MCP_INTERACTIVE_LOGIN_TIMEOUT)
        .await
        .expect("the public client completes without registration");
    assert_eq!(complete.account_id.as_deref(), Some("fixture-account-42"));
    {
        let requests = state.token_requests.lock();
        assert_eq!(requests[0]["grant_type"], "authorization_code");
        assert_eq!(requests[0]["redirect_uri"], redirect.as_str());
        assert!(
            requests[0]["code_verifier"]
                .as_str()
                .is_some_and(|v| !v.is_empty())
        );
    }
    assert_fixed_client_authenticated(&state, 0, method, "");
    assert!(state.registration_requests.lock().is_empty());
    assert!(
        !state
            .request_paths
            .lock()
            .iter()
            .any(|path| path == "/register"),
        "nothing is registered"
    );

    let key = target.token_key().unwrap();
    let stored = store.load(&key).await.unwrap().unwrap();
    assert_eq!(stored.metadata["client"]["client_id"], FIXED_CLIENT_ID);
    assert_eq!(
        stored.metadata["client"]["token_endpoint_auth_method"],
        "none"
    );
    assert!(stored.metadata["client"].get("client_secret").is_none());
    assert!(stored.metadata["client"]["client_profile"].is_string());

    for (round, presented) in [(1, "refresh-token-1"), (2, "refresh-token-2")] {
        expire_stored_credential(&authority, store.as_ref(), &target).await;
        assert_eq!(
            authority
                .stored_bearer_token(&target)
                .await
                .unwrap()
                .as_deref(),
            Some("access-token"),
            "refresh {round} lands"
        );
        {
            let requests = state.token_requests.lock();
            assert_eq!(requests[round]["grant_type"], "refresh_token");
            assert_eq!(requests[round]["refresh_token"], presented);
        }
        assert_fixed_client_authenticated(&state, round, method, "");
    }
    assert_eq!(state.token_requests.lock().len(), 3);

    // Removed, the profile no longer refreshes the credential: the refresh
    // ends typed and nothing is sent or registered.
    authority
        .remove_client_profile_entered(&target, admit_all())
        .await
        .unwrap();
    expire_stored_credential(&authority, store.as_ref(), &target).await;
    let refused = authority.stored_bearer_token(&target).await;
    assert!(
        matches!(refused, Err(McpOAuthError::ReauthRequired { .. })),
        "{refused:?}"
    );
    assert_eq!(state.token_requests.lock().len(), 3);
    assert!(state.registration_requests.lock().is_empty());
}

/// A public profile follows the profiles' redirect rule and holds no
/// secret: a non-loopback, `[::1]` or port-less redirect, a registered
/// `https` redirect (the slot's own or the central base), and a secret
/// beside method `none` are each refused typed at install and write
/// nothing; a public profile is no client for the registered callback.
#[tokio::test]
async fn a_public_profile_install_refuses_a_secret_and_any_non_loopback_redirect() {
    let (base, state) = spawn_fixed_client_fixture(McpOAuthClientAuthMethod::None).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-public-refusals");
    let derived = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    let central = registered_base().as_str().to_owned();
    for redirect in [
        derived.as_str(),
        central.as_str(),
        "http://[::1]:3118/callback",
        "http://127.0.0.1/callback",
        "http://host.example:3118/callback",
    ] {
        assert_eq!(
            client_profile_refusal(
                authority
                    .install_client_profile_entered(
                        &target,
                        McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, redirect),
                        Some(&registered_base()),
                        admit_all(),
                    )
                    .await
            ),
            McpOAuthClientProfileRefusal::Invalid("redirect URI"),
            "{redirect:?}"
        );
    }
    let redirect = free_loopback_redirect();
    assert_eq!(
        client_profile_refusal(
            authority
                .install_client_profile_entered(
                    &target,
                    fixed_client_profile(
                        &base,
                        &redirect,
                        McpOAuthClientAuthMethod::None,
                        FIXED_CLIENT_SECRET
                    ),
                    Some(&registered_base()),
                    admit_all(),
                )
                .await
        ),
        McpOAuthClientProfileRefusal::Invalid("client secret")
    );
    assert_eq!(
        installed_client_id(&authority, &target).await,
        None,
        "nothing was written"
    );

    authority
        .install_client_profile_entered(
            &target,
            McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, &redirect),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    assert_eq!(
        authority
            .registered_login_redirect_uri(&target, &registered_base())
            .await
            .unwrap(),
        None,
        "a public profile has no registered redirect"
    );
    assert_eq!(
        client_profile_refusal(
            authority
                .login_start_registered(&target, &registered_base(), None)
                .await
        ),
        McpOAuthClientProfileRefusal::RedirectMismatch
    );
    assert!(authority.pending_attempt(&target).unwrap().is_none());
    assert!(state.token_requests.lock().is_empty());
}

/// A loopback login of `target`'s fixed client, completed.
async fn loopback_fixed_client_login(authority: &McpOAuthAuthority, target: &McpServerIdentity) {
    let pending = started_loopback_login(authority, target).await;
    follow_authorize(&pending.start().authorize_url).await;
    pending
        .complete(MCP_INTERACTIVE_LOGIN_TIMEOUT)
        .await
        .expect("the loopback login completes");
}

/// The fixed client on `redirect` as a public profile (`method` `None`) or
/// a confidential one with the fixed secret.
fn fixed_client_of_kind(
    issuer: &str,
    redirect: &str,
    method: McpOAuthClientAuthMethod,
) -> McpOAuthClientProfile {
    if method == McpOAuthClientAuthMethod::None {
        McpOAuthClientProfile::public(issuer, FIXED_CLIENT_ID, redirect)
    } else {
        fixed_client_profile(issuer, redirect, method, FIXED_CLIENT_SECRET)
    }
}

/// A public client on a `localhost` loopback redirect: the login binds and
/// names exactly that redirect, and its code exchange sends the `client_id`
/// with no client authentication.
#[tokio::test]
async fn public_fixed_client_logs_in_on_a_localhost_redirect() {
    let method = McpOAuthClientAuthMethod::None;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-public-localhost");
    let redirect = free_loopback_redirect().replace("127.0.0.1", "localhost");
    authority
        .install_client_profile_entered(
            &target,
            McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, &redirect),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("a localhost loopback redirect is a public client's");
    let pending = started_loopback_login(&authority, &target).await;
    assert_eq!(pending.start().redirect_uri, redirect);
    let query: HashMap<String, String> = reqwest::Url::parse(&pending.start().authorize_url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(query["redirect_uri"], redirect);
    assert_eq!(query["code_challenge_method"], "S256");
    follow_authorize(&pending.start().authorize_url).await;
    pending
        .complete(MCP_INTERACTIVE_LOGIN_TIMEOUT)
        .await
        .expect("the login on localhost completes");
    assert_eq!(
        state.token_requests.lock()[0]["redirect_uri"],
        redirect.as_str()
    );
    assert_fixed_client_authenticated(&state, 0, method, "");
    assert!(state.registration_requests.lock().is_empty());
}

/// A replace across kinds, public to confidential and back, with the same
/// client id and redirect, is a replace with other facts: the credential
/// minted under the old kind ends at its next refresh, typed, and nothing
/// is sent, though the server now accepts the new kind, so it is never
/// refreshed as the other kind. A new login authenticates as the new kind.
#[tokio::test]
async fn a_replace_across_kinds_ends_the_credential_and_never_refreshes_as_the_other_kind() {
    let public = McpOAuthClientAuthMethod::None;
    let post = McpOAuthClientAuthMethod::ClientSecretPost;
    let secret_of = |method| {
        if method == public {
            ""
        } else {
            FIXED_CLIENT_SECRET
        }
    };
    let (base, state) = spawn_fixed_client_fixture(public).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let auth_lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        no_redirect_client(),
        auth_lease.clone(),
    );
    for (index, (from, to)) in [(public, post), (post, public)].into_iter().enumerate() {
        let case = format!("{from:?} to {to:?}");
        let target = split_target(&base, &format!("fixed-across-{index}"));
        let redirect = free_loopback_redirect();
        require_fixed_client(&state, from, FIXED_CLIENT_SECRET);
        authority
            .install_client_profile_entered(
                &target,
                fixed_client_of_kind(&base, &redirect, from),
                Some(&registered_base()),
                admit_all(),
            )
            .await
            .unwrap();
        loopback_fixed_client_login(&authority, &target).await;
        let sent_before = state.token_requests.lock().len();
        assert_fixed_client_authenticated(&state, sent_before - 1, from, secret_of(from));

        authority
            .replace_client_profile_entered(
                &target,
                fixed_client_of_kind(&base, &redirect, to),
                Some(&registered_base()),
                admit_all(),
            )
            .await
            .unwrap();
        assert_eq!(
            authority
                .client_profile(&target)
                .await
                .unwrap()
                .unwrap()
                .auth_method,
            to,
            "{case}"
        );
        assert_eq!(
            store
                .load(&client_profile_key(&target))
                .await
                .unwrap()
                .unwrap()
                .primary_secret
                .is_some(),
            to != public,
            "{case}: the row holds a secret exactly for a confidential profile"
        );
        // A refresh sent as the new kind would be accepted from now on.
        require_fixed_client(&state, to, FIXED_CLIENT_SECRET);
        expire_stored_credential(&authority, store.as_ref(), &target).await;
        let refused = authority.stored_bearer_token(&target).await;
        assert!(
            matches!(refused, Err(McpOAuthError::ReauthRequired { .. })),
            "{case}: {refused:?}"
        );
        assert_eq!(
            state.token_requests.lock().len(),
            sent_before,
            "{case}: nothing was sent"
        );
        assert_eq!(
            auth_lease.snapshot(&target.lease_key().unwrap()).phase,
            Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired),
            "{case}"
        );
        assert!(
            store
                .load(&target.token_key().unwrap())
                .await
                .unwrap()
                .is_none(),
            "{case}: the credential is closed for a new login"
        );

        // The new login, from a host restarted on the same store (in this
        // rig a loopback login on the authority that closed the credential
        // does not complete, with or without a profile).
        let restarted = split_authority(&state, store.clone());
        loopback_fixed_client_login(&restarted, &target).await;
        assert_fixed_client_authenticated(&state, sent_before, to, secret_of(to));
    }
    assert!(state.registration_requests.lock().is_empty());
}

/// The pending-login twin of the row above. A loopback login started under
/// one kind and completed after a replace by the other kind, with the same
/// client id, issuer, redirect and resource, is refused typed before
/// anything is sent, though the server would now accept the new kind, and
/// the attempt is retired: the code is never exchanged by the other
/// profile's method.
#[tokio::test]
async fn a_replace_across_kinds_ends_a_pending_login_and_never_exchanges_as_the_other_kind() {
    let public = McpOAuthClientAuthMethod::None;
    let post = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(public).await;
    for (index, (from, to)) in [(public, post), (post, public)].into_iter().enumerate() {
        let case = format!("{from:?} to {to:?}");
        let store = Arc::new(EphemeralTokenStore::new());
        let authority = split_authority(&state, store.clone());
        let target = split_target(&base, &format!("fixed-pending-across-{index}"));
        let redirect = free_loopback_redirect();
        require_fixed_client(&state, from, FIXED_CLIENT_SECRET);
        authority
            .install_client_profile_entered(
                &target,
                fixed_client_of_kind(&base, &redirect, from),
                Some(&registered_base()),
                admit_all(),
            )
            .await
            .unwrap();
        let pending = started_loopback_login(&authority, &target).await;
        assert_eq!(pending.start().redirect_uri, redirect, "{case}");

        authority
            .replace_client_profile_entered(
                &target,
                fixed_client_of_kind(&base, &redirect, to),
                Some(&registered_base()),
                admit_all(),
            )
            .await
            .unwrap();
        assert_eq!(
            authority
                .client_profile(&target)
                .await
                .unwrap()
                .unwrap()
                .auth_method,
            to,
            "{case}"
        );
        // A code exchange sent as the new kind would be accepted from now on.
        require_fixed_client(&state, to, FIXED_CLIENT_SECRET);
        let sent_before = state.token_requests.lock().len();
        follow_authorize(&pending.start().authorize_url).await;
        assert_eq!(
            client_profile_refusal(pending.complete(MCP_INTERACTIVE_LOGIN_TIMEOUT).await),
            McpOAuthClientProfileRefusal::Changed,
            "{case}"
        );
        assert_eq!(
            state.token_requests.lock().len(),
            sent_before,
            "{case}: the code was not exchanged"
        );
        assert!(
            authority.pending_attempt(&target).unwrap().is_none(),
            "{case}: the attempt is retired"
        );
        assert!(
            store
                .load(&target.token_key().unwrap())
                .await
                .unwrap()
                .is_none(),
            "{case}: no credential was stored"
        );
    }
    assert!(state.registration_requests.lock().is_empty());
}

/// A replace of a public profile carries no secret, as its install does.
/// With the same facts the credential keeps refreshing as the public client;
/// with another redirect it is another profile, and the credential ends at
/// its next refresh with nothing sent.
#[tokio::test]
async fn a_replaced_public_profile_holds_no_secret_and_keeps_only_the_same_facts() {
    let method = McpOAuthClientAuthMethod::None;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "fixed-public-replace");
    let redirect = free_loopback_redirect();
    authority
        .install_client_profile_entered(
            &target,
            McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, &redirect),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    loopback_fixed_client_login(&authority, &target).await;
    let profile_secret = async || {
        store
            .load(&client_profile_key(&target))
            .await
            .unwrap()
            .expect("the profile row")
            .primary_secret
    };

    authority
        .replace_client_profile_entered(
            &target,
            McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, &redirect),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("the same public profile replaces itself");
    assert_eq!(profile_secret().await, None, "no secret is kept");
    expire_stored_credential(&authority, store.as_ref(), &target).await;
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token"),
        "the same facts keep the credential"
    );
    assert_fixed_client_authenticated(&state, 1, method, "");

    let other = free_loopback_redirect();
    authority
        .replace_client_profile_entered(
            &target,
            McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, &other),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("a public profile on another loopback redirect");
    let installed = authority.client_profile(&target).await.unwrap().unwrap();
    assert_eq!(installed.redirect_uri, other);
    assert_eq!(installed.auth_method, method);
    assert_eq!(profile_secret().await, None, "no secret is kept");
    expire_stored_credential(&authority, store.as_ref(), &target).await;
    let refused = authority.stored_bearer_token(&target).await;
    assert!(
        matches!(refused, Err(McpOAuthError::ReauthRequired { .. })),
        "{refused:?}"
    );
    assert_eq!(state.token_requests.lock().len(), 2, "nothing was sent");
    assert!(state.registration_requests.lock().is_empty());
}

/// A public profile's row in the file store holds no secret, survives a
/// reopen of the store and logs in through it as the public client.
#[tokio::test]
async fn a_public_profile_survives_a_file_store_reopen() {
    use meerkat_auth_core::auth_store::{FileLockCoordinator, FileTokenStore};
    let method = McpOAuthClientAuthMethod::None;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let temp = tempfile::tempdir().unwrap();
    let credentials = temp.path().join("credentials");
    let target = split_target(&base, "fixed-public-reopen");
    let redirect = free_loopback_redirect();
    let file_authority = |store: Arc<dyn TokenStore>| {
        FixtureAuthority::with_fixture_http(
            ProviderAuthPersistence::new(
                store,
                Arc::new(FileLockCoordinator::new(credentials.join("refresh-locks"))),
            ),
            recording_browser(Arc::clone(&state)),
            no_redirect_client(),
            test_auth_lease(),
        )
    };
    file_authority(Arc::new(FileTokenStore::new(&credentials)))
        .install_client_profile_entered(
            &target,
            McpOAuthClientProfile::public(&base, FIXED_CLIENT_ID, &redirect),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();

    let reopened_store: Arc<dyn TokenStore> = Arc::new(FileTokenStore::new(&credentials));
    let reopened = file_authority(Arc::clone(&reopened_store));
    let installed = reopened
        .client_profile(&target)
        .await
        .unwrap()
        .expect("the profile survives the reopen");
    assert_eq!(installed.auth_method, method);
    assert_eq!(installed.redirect_uri, redirect);
    let row = reopened_store
        .load(&client_profile_key(&target))
        .await
        .unwrap()
        .expect("the profile row");
    assert_eq!(row.primary_secret, None, "no secret is kept");
    loopback_fixed_client_login(&reopened, &target).await;
    assert_fixed_client_authenticated(&state, 0, method, "");
    assert!(state.registration_requests.lock().is_empty());
}

/// A server whose resource metadata names its origin for an endpoint under
/// a path: the profile accepts exactly the resource it names, and the
/// resource indicator is that resource; a profile that names none refuses
/// the mismatch typed. A profile's scopes are requested in place of the
/// server's.
#[tokio::test]
async fn a_profile_accepts_the_resource_and_requests_the_scopes_it_names() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    *state.resource_override.lock() = Some(base.clone());
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-origin-resource");
    let redirect = install_registered_fixed_client(&authority, &base, &target, method).await;
    assert_eq!(
        client_profile_refusal(
            authority
                .login_start_registered(&target, &registered_base(), None)
                .await
        ),
        McpOAuthClientProfileRefusal::ResourceMismatch
    );
    authority
        .replace_client_profile_entered(
            &target,
            fixed_client_profile(&base, &redirect, method, FIXED_CLIENT_SECRET)
                .with_resource(base.clone()),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    registered_fixed_client_login(&authority, &target).await;
    assert_eq!(state.token_requests.lock()[0]["resource"], base.as_str());
    assert_fixed_client_authenticated(&state, 0, method, FIXED_CLIENT_SECRET);
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );

    let scoped = split_target(&base, "fixed-scopes");
    let redirect = authority
        .registered_redirect_uri(&scoped, &registered_base())
        .unwrap();
    authority
        .install_client_profile_entered(
            &scoped,
            fixed_client_profile(&base, &redirect, method, FIXED_CLIENT_SECRET)
                .with_resource(base.clone())
                .with_scopes(["mcp.write"]),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    let start = authority
        .login_start_registered(&scoped, &registered_base(), None)
        .await
        .unwrap();
    assert!(
        authorize_scopes(&start.authorize_url).contains("mcp.write"),
        "{}",
        start.authorize_url
    );
    authority.login_cancel(&scoped, &start).unwrap();
}

/// The client id of the profile installed for `target`, if any.
async fn installed_client_id(
    authority: &McpOAuthAuthority,
    target: &McpServerIdentity,
) -> Option<String> {
    authority
        .client_profile(target)
        .await
        .unwrap()
        .map(|installed| installed.client_id)
}

/// Profile updates are explicit and typed: an install over an installed
/// profile, a replace of none, an invalid profile, a target without an
/// account selection and an update the host's entry check refuses are each
/// refused, and none writes anything.
#[tokio::test]
async fn profile_updates_are_refused_typed_and_write_nothing() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-updates");
    let redirect = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    let profile = |client: &str| {
        McpOAuthClientProfile::new(
            base.clone(),
            client,
            redirect.clone(),
            method,
            McpOAuthClientSecret::new(FIXED_CLIENT_SECRET),
        )
    };

    assert_eq!(
        client_profile_refusal(
            authority
                .replace_client_profile_entered(
                    &target,
                    profile("client-a"),
                    Some(&registered_base()),
                    admit_all()
                )
                .await
        ),
        McpOAuthClientProfileRefusal::NotInstalled
    );
    assert_eq!(
        client_profile_refusal(
            authority
                .install_client_profile_entered(
                    &target,
                    fixed_client_profile(&base, "http://127.0.0.1/", method, FIXED_CLIENT_SECRET),
                    Some(&registered_base()),
                    admit_all(),
                )
                .await
        ),
        McpOAuthClientProfileRefusal::Invalid("redirect URI")
    );
    assert_eq!(
        client_profile_refusal(
            authority
                .install_client_profile_entered(
                    &target,
                    profile("client-a"),
                    Some(&registered_base()),
                    Arc::new(RefuseEntry)
                )
                .await
        ),
        McpOAuthClientProfileRefusal::NotAdmitted(
            meerkat_core::AdministrationEntryRefusal::NotAdministrator
        )
    );
    assert_eq!(
        installed_client_id(&authority, &target).await,
        None,
        "nothing was written"
    );
    // An unselected target never logs in, so it takes no profile.
    let legacy = McpServerIdentity::from_server_config("fixed-legacy", format!("{base}/mcp"));
    assert!(matches!(
        authority
            .install_client_profile_entered(
                &legacy,
                profile("client-a"),
                Some(&registered_base()),
                admit_all()
            )
            .await,
        Err(McpOAuthError::AccountSelectionRequired)
    ));

    authority
        .install_client_profile_entered(
            &target,
            profile("client-a"),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    assert_eq!(
        client_profile_refusal(
            authority
                .install_client_profile_entered(
                    &target,
                    profile("client-b"),
                    Some(&registered_base()),
                    admit_all()
                )
                .await
        ),
        McpOAuthClientProfileRefusal::AlreadyInstalled
    );
    assert_eq!(
        client_profile_refusal(
            authority
                .replace_client_profile_entered(
                    &target,
                    profile("client-b"),
                    Some(&registered_base()),
                    Arc::new(RefuseEntry)
                )
                .await
        ),
        McpOAuthClientProfileRefusal::NotAdmitted(
            meerkat_core::AdministrationEntryRefusal::NotAdministrator
        )
    );
    assert_eq!(
        installed_client_id(&authority, &target).await.as_deref(),
        Some("client-a")
    );
    authority
        .replace_client_profile_entered(
            &target,
            profile("client-b"),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    assert_eq!(
        installed_client_id(&authority, &target).await.as_deref(),
        Some("client-b")
    );
    authority
        .remove_client_profile_entered(&target, admit_all())
        .await
        .unwrap();
    assert_eq!(installed_client_id(&authority, &target).await, None);
    // Removing none succeeds.
    authority
        .remove_client_profile_entered(&target, admit_all())
        .await
        .unwrap();
}

/// The records a host's administration recorder received.
#[derive(Default)]
struct RecordedAdministrations(parking_lot::Mutex<Vec<meerkat_core::AdministrationRecord>>);

impl meerkat_core::AdministrationRecorder for RecordedAdministrations {
    fn record(&self, record: meerkat_core::AdministrationRecord) {
        self.0.lock().push(record);
    }
}

/// The administrator a host authenticated, in its own trust domain.
fn fixture_administrator() -> meerkat_core::PrincipalRef {
    meerkat_core::PrincipalRef::in_domain(
        meerkat_core::PrincipalKind::Human,
        "admin-7",
        meerkat_core::TrustDomainId::new("example-idp").unwrap(),
    )
    .unwrap()
}

/// A host's entry check that admits its authenticated administrator,
/// logged in at `login`, and states them on the admission with the host's
/// recorder.
struct StatingEntry {
    recorder: Arc<RecordedAdministrations>,
    login: &'static str,
}

impl meerkat_core::AdministrationEntry for StatingEntry {
    fn enter(
        &self,
    ) -> Result<meerkat_core::EnteredAdministration, meerkat_core::AdministrationEntryRefusal> {
        let administrator = meerkat_core::AdministeringPrincipal::new(fixture_administrator())
            .unwrap()
            .with_authentication_scope(
                &meerkat_core::approval::consent::HostAuthenticationScope::new(self.login),
            );
        Ok(
            meerkat_core::EnteredAdministration::admitted().administered_by(
                administrator,
                Arc::clone(&self.recorder) as Arc<dyn meerkat_core::AdministrationRecorder>,
            ),
        )
    }
}

/// Each profile update the host admitted with a stated administrator
/// settles one typed record to the recorder on its admission: the
/// administrator, the digest of their login, the slot's install, replace or
/// removal, and its committed outcome. A refused update records nothing, and
/// no record carries the client secret.
#[tokio::test]
async fn client_profile_admission_settles_to_the_host_recorder() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-recorded");
    let redirect = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    let profile = |client: &str| {
        McpOAuthClientProfile::new(
            base.clone(),
            client,
            redirect.clone(),
            method,
            McpOAuthClientSecret::new(FIXED_CLIENT_SECRET),
        )
    };
    let recorder = Arc::new(RecordedAdministrations::default());
    let stating = |login: &'static str| {
        Arc::new(StatingEntry {
            recorder: Arc::clone(&recorder),
            login,
        }) as Arc<dyn meerkat_core::AdministrationEntry>
    };

    authority
        .install_client_profile_entered(
            &target,
            profile("client-a"),
            Some(&registered_base()),
            stating("login-1"),
        )
        .await
        .unwrap();
    assert_eq!(
        client_profile_refusal(
            authority
                .replace_client_profile_entered(
                    &target,
                    profile("client-b"),
                    Some(&registered_base()),
                    Arc::new(RefuseEntry)
                )
                .await
        ),
        McpOAuthClientProfileRefusal::NotAdmitted(
            meerkat_core::AdministrationEntryRefusal::NotAdministrator
        )
    );
    authority
        .replace_client_profile_entered(
            &target,
            profile("client-b"),
            Some(&registered_base()),
            stating("login-2"),
        )
        .await
        .unwrap();
    authority
        .remove_client_profile_entered(&target, stating("login-3"))
        .await
        .unwrap();

    let records = std::mem::take(&mut *recorder.0.lock());
    assert_eq!(
        records.len(),
        3,
        "one record per admitted update, none for the refused one"
    );
    let scoped = target.scoped_to(authority.realm()).unwrap();
    let (realm, server, slot) = (
        scoped.realm().cloned(),
        "fixed-recorded".to_owned(),
        scoped
            .auth_binding_ref()
            .unwrap()
            .binding
            .as_str()
            .to_owned(),
    );
    let expected = [
        (
            meerkat_core::AdministeredChange::McpOauthClientProfileInstall {
                realm: realm.clone(),
                server: server.clone(),
                slot: slot.clone(),
            },
            "login-1",
        ),
        (
            meerkat_core::AdministeredChange::McpOauthClientProfileReplace {
                realm: realm.clone(),
                server: server.clone(),
                slot: slot.clone(),
            },
            "login-2",
        ),
        (
            meerkat_core::AdministeredChange::McpOauthClientProfileRemove {
                realm,
                server,
                slot,
            },
            "login-3",
        ),
    ];
    for (record, (change, login)) in records.iter().zip(expected) {
        assert_eq!(record.administrator, fixture_administrator());
        assert_eq!(
            record.authentication_scope_digest,
            Some(meerkat_core::approval::consent::HostAuthenticationScope::new(login).digest())
        );
        assert_eq!(record.change, Some(change));
        assert_eq!(
            record.outcome,
            meerkat_core::AdministrationOutcome::Committed
        );
    }
    let rendered = serde_json::to_string(&records).unwrap();
    assert!(
        !rendered.contains(FIXED_CLIENT_SECRET),
        "the client secret never reaches a record"
    );
}

/// A host's entry check that reports when the update's owner entered it,
/// then waits (blocking, as an entry check that reads its state at once
/// does) until it is released, and admits the host's administrator as
/// [`StatingEntry`] does.
struct HeldStatingEntry {
    recorder: Arc<RecordedAdministrations>,
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl meerkat_core::AdministrationEntry for HeldStatingEntry {
    fn enter(
        &self,
    ) -> Result<meerkat_core::EnteredAdministration, meerkat_core::AdministrationEntryRefusal> {
        let entered = self.entered.lock().take();
        if let Some(entered) = entered {
            let _ = entered.send(());
        }
        let release = self.release.lock().take();
        if let Some(release) = release {
            let _ = release.recv();
        }
        StatingEntry {
            recorder: Arc::clone(&self.recorder),
            login: "login-1",
        }
        .enter()
    }
}

/// A caller that stops waiting while its profile update is at the update's
/// entry does not lose the record: the credential mutation owner's own task
/// admits the update, writes it, and hands the recorder exactly one record
/// when it settles, committed. The entry check blocks the owner's task, so
/// the runtime has more than one worker.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_profile_admission_settles_to_the_host_recorder_after_the_caller_stopped_waiting() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-abandoned");
    let redirect = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    let recorder = Arc::new(RecordedAdministrations::default());
    let (entered, on_entered) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let entry = Arc::new(HeldStatingEntry {
        recorder: Arc::clone(&recorder),
        entered: Mutex::new(Some(entered)),
        release: Mutex::new(Some(released)),
    });
    let caller = tokio::spawn({
        let (authority, target) = (authority.clone(), target.clone());
        let profile = McpOAuthClientProfile::new(
            base.clone(),
            "client-a",
            redirect,
            method,
            McpOAuthClientSecret::new(FIXED_CLIENT_SECRET),
        );
        async move {
            authority
                .install_client_profile_entered(&target, profile, Some(&registered_base()), entry)
                .await
        }
    });

    // The owner's task is at the update's entry; the caller stops waiting.
    on_entered.await.unwrap();
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    assert!(
        recorder.0.lock().is_empty(),
        "nothing is recorded before the update settles"
    );

    // Released, the owner admits and writes the update, and the record
    // arrives when it settles.
    release.send(()).unwrap();
    let records = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let records = std::mem::take(&mut *recorder.0.lock());
            if !records.is_empty() {
                return records;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the settled update is recorded");
    assert_eq!(records.len(), 1, "one record for the update");
    assert_eq!(records[0].administrator, fixture_administrator());
    assert_eq!(
        records[0].outcome,
        meerkat_core::AdministrationOutcome::Committed
    );
    assert!(matches!(
        records[0].change,
        Some(meerkat_core::AdministeredChange::McpOauthClientProfileInstall { .. })
    ));
    assert_eq!(
        installed_client_id(&authority, &target).await.as_deref(),
        Some("client-a"),
        "the owner wrote the update its caller stopped waiting for"
    );
    assert!(
        recorder.0.lock().is_empty(),
        "no other record arrives for the update"
    );
}

/// A configured server URL can carry credentials in its userinfo or its
/// query. No client-profile record carries them: the install, replace and
/// removal of such a slot are each recorded without them.
#[tokio::test]
async fn client_profile_records_carry_no_credential_from_the_server_url() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = McpServerIdentity::from_server_config(
        "fixed-canary",
        "https://svc:CANARY_PW@mcp.example.com/mcp?tenant_key=CANARY_Q",
    )
    .with_expected_account("fixture-account-42")
    .unwrap();
    let redirect = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    let profile = |client: &str| {
        McpOAuthClientProfile::new(
            base.clone(),
            client,
            redirect.clone(),
            method,
            McpOAuthClientSecret::new(FIXED_CLIENT_SECRET),
        )
    };
    let recorder = Arc::new(RecordedAdministrations::default());
    let stating = |login: &'static str| {
        Arc::new(StatingEntry {
            recorder: Arc::clone(&recorder),
            login,
        }) as Arc<dyn meerkat_core::AdministrationEntry>
    };

    authority
        .install_client_profile_entered(
            &target,
            profile("client-a"),
            Some(&registered_base()),
            stating("login-1"),
        )
        .await
        .unwrap();
    authority
        .replace_client_profile_entered(
            &target,
            profile("client-b"),
            Some(&registered_base()),
            stating("login-2"),
        )
        .await
        .unwrap();
    authority
        .remove_client_profile_entered(&target, stating("login-3"))
        .await
        .unwrap();

    let records = std::mem::take(&mut *recorder.0.lock());
    assert_eq!(records.len(), 3, "one record per admitted update");
    for record in &records {
        let rendered = serde_json::to_string(record).unwrap();
        assert!(
            !rendered.contains("CANARY_PW") && !rendered.contains("CANARY_Q"),
            "no record carries the server URL's userinfo or query: {rendered}"
        );
    }
}

/// Without a profile nothing changes: a dynamically registered credential
/// stores no profile, and its token requests are a public client's. A
/// profile installed later leaves it alone: it keeps refreshing as the
/// public client it was registered as, and a new login over it needs a
/// disconnect first.
#[tokio::test]
async fn a_dynamically_registered_credential_is_untouched_by_a_later_profile() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "dcr-untouched");
    let start = authority
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .unwrap();
    let stored = store
        .load(&target.token_key().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(stored.metadata["client"].get("client_profile").is_none());
    assert_eq!(
        stored.metadata["client"]["token_endpoint_auth_method"],
        "none"
    );
    assert!(stored.metadata["discovery"]["registration_endpoint"].is_string());
    assert_eq!(state.token_authorizations.lock()[0], None);
    assert!(
        state.token_requests.lock()[0]
            .get("client_secret")
            .is_none()
    );

    let redirect = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    authority
        .install_client_profile_entered(
            &target,
            fixed_client_profile(
                &base,
                &redirect,
                McpOAuthClientAuthMethod::ClientSecretPost,
                FIXED_CLIENT_SECRET,
            ),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    expire_stored_credential(&authority, store.as_ref(), &target).await;
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
    {
        let requests = state.token_requests.lock();
        assert_eq!(requests[1]["grant_type"], "refresh_token");
        assert_eq!(requests[1]["client_id"], "client-123");
        assert!(requests[1].get("client_secret").is_none());
    }
    assert_eq!(state.token_authorizations.lock()[1], None);
    let refused = authority
        .login_start_registered(&target, &registered_base(), None)
        .await;
    assert!(
        matches!(refused, Err(McpOAuthError::DisconnectRequired { .. })),
        "{refused:?}"
    );
}

// --- Central callback: one registered redirect for every slot ----------------

fn authorize_query(start: &McpOAuthLoginStart) -> HashMap<String, String> {
    reqwest::Url::parse(&start.authorize_url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

/// Two credential slots of one host-registered client, the same server in two
/// realms, whose profiles both name the host's registered base itself: the
/// central callback.
async fn central_callback_slots(
    authority: &FixtureAuthority,
    base: &str,
    target: &McpServerIdentity,
) -> [McpOAuthAuthority; 2] {
    let slots = ["realm-a", "realm-b"].map(|realm| {
        authority
            .native
            .clone()
            .in_realm(meerkat_core::connection::RealmId::parse(realm).unwrap())
    });
    for slot in &slots {
        slot.install_client_profile_entered(
            target,
            fixed_client_profile(
                base,
                REGISTERED_BASE,
                McpOAuthClientAuthMethod::ClientSecretPost,
                FIXED_CLIENT_SECRET,
            ),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("each slot names the central callback");
    }
    slots
}

/// The central callback: two slots of one host-registered client (the same
/// server in two realms) both name the host's registered base itself. Each
/// login is admitted on exactly the base, with its own state and custody,
/// and both complete through that one callback URI into their own slots.
#[tokio::test]
async fn two_realm_slots_complete_through_one_central_callback() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "fixed-central");
    let [slot_a, slot_b] = central_callback_slots(&authority, &base, &target).await;

    let mut starts = Vec::new();
    for slot in [&slot_a, &slot_b] {
        assert_eq!(
            slot.registered_login_redirect_uri(&target, &registered_base())
                .await
                .unwrap()
                .as_deref(),
            Some(REGISTERED_BASE)
        );
        let start = slot
            .login_start_registered(&target, &registered_base(), None)
            .await
            .expect("the slot starts on the central callback");
        assert_eq!(start.disposition, McpOAuthLoginDisposition::Started);
        assert_eq!(start.redirect_uri, REGISTERED_BASE);
        let query = authorize_query(&start);
        assert_eq!(query["redirect_uri"], REGISTERED_BASE);
        assert_eq!(query["client_id"], FIXED_CLIENT_ID);
        starts.push(start);
    }
    assert_ne!(starts[0].state, starts[1].state);
    assert_ne!(handle_of(&starts[0]), handle_of(&starts[1]));

    for (slot, start) in [&slot_a, &slot_b].into_iter().zip(&starts) {
        let callback = registered_callback(start, &start.state, &handle_of(start));
        assert_eq!(callback.redirect_uri, REGISTERED_BASE);
        slot.login_complete_registered(&target, callback)
            .await
            .expect("each slot completes through the central callback");
    }
    for realm in ["realm-a", "realm-b"] {
        let slot_target = target
            .clone()
            .in_realm(meerkat_core::connection::RealmId::parse(realm).unwrap());
        assert!(
            store
                .load(&slot_target.token_key().unwrap())
                .await
                .unwrap()
                .is_some(),
            "{realm}: the credential lands in its own slot"
        );
    }
    assert!(state.registration_requests.lock().is_empty());
    let requests = state.token_requests.lock();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request["redirect_uri"] == REGISTERED_BASE),
        "each code exchange names the central callback"
    );
}

/// On the central callback the host routes each callback by its state to
/// the ceremony it retained. A callback delivered to another slot, with its
/// own custody or the other slot's, is refused: nothing is exchanged and no
/// attempt is consumed, so each slot still completes with its own callback.
#[tokio::test]
async fn a_central_callback_routed_to_another_slot_is_refused_and_consumes_nothing() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = split_authority(&state, store.clone());
    let target = split_target(&base, "fixed-misrouted");
    let [slot_a, slot_b] = central_callback_slots(&authority, &base, &target).await;
    let start_a = slot_a
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();
    let start_b = slot_b
        .login_start_registered(&target, &registered_base(), None)
        .await
        .unwrap();

    for (slot, misrouted) in [
        // A's callback and custody, delivered to B's slot.
        (
            &slot_b,
            registered_callback(&start_a, &start_a.state, &handle_of(&start_a)),
        ),
        // A's state with B's custody.
        (
            &slot_b,
            registered_callback(&start_b, &start_a.state, &handle_of(&start_b)),
        ),
        // B's callback and custody, delivered to A's slot.
        (
            &slot_a,
            registered_callback(&start_b, &start_b.state, &handle_of(&start_b)),
        ),
    ] {
        let refused = slot.login_complete_registered(&target, misrouted).await;
        assert!(
            matches!(refused, Err(McpOAuthError::Flow(OAuthFlowError::Missing))),
            "{refused:?}"
        );
    }
    // B's own state with A's custody: refused at the custody check, which
    // leaves B's attempt pending as well.
    let refused = slot_b
        .login_complete_registered(
            &target,
            registered_callback(&start_b, &start_b.state, &handle_of(&start_a)),
        )
        .await;
    assert!(is_custody_refusal(&refused), "{refused:?}");
    assert!(
        state.token_requests.lock().is_empty(),
        "nothing was exchanged"
    );
    for slot in [&slot_a, &slot_b] {
        assert!(
            slot.pending_attempt(&target).unwrap().is_some(),
            "the slot's attempt is still pending"
        );
    }

    slot_a
        .login_complete_registered(
            &target,
            registered_callback(&start_a, &start_a.state, &handle_of(&start_a)),
        )
        .await
        .expect("A's attempt was not consumed");
    slot_b
        .login_complete_registered(
            &target,
            registered_callback(&start_b, &start_b.state, &handle_of(&start_b)),
        )
        .await
        .expect("B's attempt was not consumed");
    assert_eq!(state.token_requests.lock().len(), 2);
}

/// A profile's registered redirect is one of the host's own for its slot:
/// the base itself or the slot's derived redirect, byte for byte. Any other
/// (another path or host, the base with a slash added, another slot's
/// redirect) is refused at install and at replace and writes nothing, and a
/// host that serves no base takes no registered redirect.
#[tokio::test]
async fn a_profile_redirect_other_than_the_base_or_its_slot_redirect_is_refused() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-redirects");
    let derived = authority
        .registered_redirect_uri(&target, &registered_base())
        .unwrap();
    let other_slot = authority
        .registered_redirect_uri(
            &split_target(&base, "fixed-redirects-other"),
            &registered_base(),
        )
        .unwrap();
    let slashed = format!("{REGISTERED_BASE}/");
    let refused_redirects = [
        "https://host.example/mcp/oauth/other",
        "https://other.example/mcp/oauth/callback",
        slashed.as_str(),
        other_slot.as_str(),
    ];
    for redirect in refused_redirects {
        assert_eq!(
            client_profile_refusal(
                authority
                    .install_client_profile_entered(
                        &target,
                        fixed_client_profile(&base, redirect, method, FIXED_CLIENT_SECRET),
                        Some(&registered_base()),
                        admit_all(),
                    )
                    .await
            ),
            McpOAuthClientProfileRefusal::Invalid("redirect URI"),
            "{redirect}"
        );
    }
    assert_eq!(
        client_profile_refusal(
            authority
                .install_client_profile_entered(
                    &target,
                    fixed_client_profile(&base, REGISTERED_BASE, method, FIXED_CLIENT_SECRET),
                    None,
                    admit_all(),
                )
                .await
        ),
        McpOAuthClientProfileRefusal::Invalid("redirect URI"),
        "a host that serves no base has no registered redirect"
    );
    assert_eq!(
        authority.client_profile(&target).await.unwrap(),
        None,
        "nothing was written"
    );

    authority
        .install_client_profile_entered(
            &target,
            fixed_client_profile(&base, REGISTERED_BASE, method, FIXED_CLIENT_SECRET),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("the base itself is the slot's");
    authority
        .replace_client_profile_entered(
            &target,
            fixed_client_profile(&base, &derived, method, FIXED_CLIENT_SECRET),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .expect("the slot's derived redirect is the slot's");
    for redirect in refused_redirects {
        assert_eq!(
            client_profile_refusal(
                authority
                    .replace_client_profile_entered(
                        &target,
                        fixed_client_profile(&base, redirect, method, FIXED_CLIENT_SECRET),
                        Some(&registered_base()),
                        admit_all(),
                    )
                    .await
            ),
            McpOAuthClientProfileRefusal::Invalid("redirect URI"),
            "{redirect}"
        );
    }
    assert_eq!(
        authority
            .client_profile(&target)
            .await
            .unwrap()
            .map(|installed| installed.redirect_uri),
        Some(derived)
    );
}

/// A slot without a profile is unchanged: its registered login uses its own
/// derived redirect (the base followed by its binding slug), registered
/// dynamically for exactly that redirect, while another slot's profile
/// names the base itself.
#[tokio::test]
async fn a_dynamic_slot_keeps_its_derived_redirect_beside_a_central_profile() {
    let (base, state) = spawn_oauth_fixture().await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let central = split_target(&base, "central-profile");
    let dynamic = split_target(&base, "dynamic-slot");
    authority
        .install_client_profile_entered(
            &central,
            fixed_client_profile(
                &base,
                REGISTERED_BASE,
                McpOAuthClientAuthMethod::ClientSecretPost,
                FIXED_CLIENT_SECRET,
            ),
            Some(&registered_base()),
            admit_all(),
        )
        .await
        .unwrap();
    assert_eq!(
        authority
            .registered_login_redirect_uri(&central, &registered_base())
            .await
            .unwrap()
            .as_deref(),
        Some(REGISTERED_BASE)
    );

    let derived = authority
        .registered_redirect_uri(&dynamic, &registered_base())
        .unwrap();
    assert_eq!(
        derived
            .strip_prefix(&format!("{REGISTERED_BASE}/"))
            .map(|segment| !segment.is_empty() && !segment.contains('/')),
        Some(true),
        "the base followed by one path segment: {derived}"
    );
    assert_eq!(
        authority
            .registered_login_redirect_uri(&dynamic, &registered_base())
            .await
            .unwrap()
            .as_deref(),
        Some(derived.as_str())
    );
    let start = authority
        .login_start_registered(&dynamic, &registered_base(), None)
        .await
        .expect("a dynamic slot starts on its derived redirect");
    assert_eq!(start.redirect_uri, derived);
    let registration = state.registration_requests.lock()[0].clone();
    assert_eq!(registration["redirect_uris"], serde_json::json!([derived]));
}

/// The central callback is the host's configured base byte for byte. A base
/// with a path and no trailing slash is admitted, sent in the authorization
/// request and the code exchange, and completed exactly as configured, never
/// with a slash added; a base configured with a trailing slash keeps it, and
/// the form without it is not the base.
#[tokio::test]
async fn a_central_callback_is_the_configured_base_byte_for_byte() {
    const CENTRAL: &str = "https://host.example/services/mcp/callback";
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let central = McpRegisteredRedirectBase::parse(CENTRAL).unwrap();
    assert_eq!(central.as_str(), CENTRAL);
    let target = split_target(&base, "fixed-exact");
    let slashed = format!("{CENTRAL}/");
    assert_eq!(
        client_profile_refusal(
            authority
                .install_client_profile_entered(
                    &target,
                    fixed_client_profile(&base, &slashed, method, FIXED_CLIENT_SECRET),
                    Some(&central),
                    admit_all(),
                )
                .await
        ),
        McpOAuthClientProfileRefusal::Invalid("redirect URI"),
        "a slash added is not the base"
    );
    authority
        .install_client_profile_entered(
            &target,
            fixed_client_profile(&base, CENTRAL, method, FIXED_CLIENT_SECRET),
            Some(&central),
            admit_all(),
        )
        .await
        .unwrap();
    assert_eq!(
        authority
            .registered_login_redirect_uri(&target, &central)
            .await
            .unwrap()
            .as_deref()
            .map(str::as_bytes),
        Some(CENTRAL.as_bytes())
    );
    let start = authority
        .login_start_registered(&target, &central, None)
        .await
        .unwrap();
    assert_eq!(start.redirect_uri.as_bytes(), CENTRAL.as_bytes());
    assert_eq!(authorize_query(&start)["redirect_uri"], CENTRAL);
    authority
        .login_complete_registered(
            &target,
            registered_callback(&start, &start.state, &handle_of(&start)),
        )
        .await
        .expect("the login completes on exactly the configured base");
    assert_eq!(state.token_requests.lock()[0]["redirect_uri"], CENTRAL);

    // A base configured with a trailing slash: the slash is part of it.
    let slashed_base = McpRegisteredRedirectBase::parse(&slashed).unwrap();
    let other = split_target(&base, "fixed-exact-slashed");
    assert_eq!(
        client_profile_refusal(
            authority
                .install_client_profile_entered(
                    &other,
                    fixed_client_profile(&base, CENTRAL, method, FIXED_CLIENT_SECRET),
                    Some(&slashed_base),
                    admit_all(),
                )
                .await
        ),
        McpOAuthClientProfileRefusal::Invalid("redirect URI"),
        "a slash removed is not the base"
    );
    authority
        .install_client_profile_entered(
            &other,
            fixed_client_profile(&base, &slashed, method, FIXED_CLIENT_SECRET),
            Some(&slashed_base),
            admit_all(),
        )
        .await
        .unwrap();
    assert_eq!(
        authority
            .registered_login_redirect_uri(&other, &slashed_base)
            .await
            .unwrap(),
        Some(slashed)
    );
}

/// Another process logs `target` out and in again, as `rkat mcp logout` and
/// `rkat mcp login` beside a running host do: it clears the stored
/// credential, then stores `secret` under a publication of its own lease
/// handle (every process has its own), which never held the credential and
/// so publishes generation 1, later than every publication before it.
async fn log_in_again_in_another_process(
    store: &EphemeralTokenStore,
    target: &McpServerIdentity,
    secret: &str,
) {
    let key = target.token_key().unwrap();
    let lease_key = target.lease_key().unwrap();
    let mut tokens = store.load(&key).await.unwrap().unwrap();
    store
        .clear(&meerkat_core::AdmissionGuard::none(), &key)
        .await
        .unwrap();
    // A publication time later than the first process's.
    tokio::time::sleep(Duration::from_millis(20)).await;
    tokens.primary_secret = Some(secret.to_owned());
    let other_process = test_auth_lease();
    let transition = other_process
        .acquire_lease(
            &lease_key,
            meerkat_core::persisted_token_expires_at_epoch_secs(&tokens),
        )
        .unwrap();
    assert_eq!(
        transition.generation(),
        1,
        "a process that never held the credential publishes generation 1"
    );
    let published =
        meerkat_core::mark_tokens_lifecycle_published_for_transition(&key, &tokens, &transition)
            .unwrap();
    store
        .save(&meerkat_core::AdmissionGuard::none(), &key, &published)
        .await
        .unwrap();
}

/// A lease publication names one credential. This process logs in (its
/// lease publishes generation 1) and a call records that publication; then
/// another process logs the target out and in again with another credential
/// (its own generation 1). This process's next read adopts that credential
/// into its lease, which advances to generation 2 for the other
/// publication, and the publication the lease names now is not the
/// recorded one.
#[tokio::test]
async fn a_login_in_another_process_is_another_publication_at_the_same_generation() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        test_auth_lease(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    authority
        .interactive_login(&target, None)
        .await
        .expect("this process logs in");
    let recorded = authority
        .credential_publication(&target)
        .expect("the lease holds the login's credential");
    assert_eq!(recorded.generation(), 1);

    log_in_again_in_another_process(store.as_ref(), &target, "credential-of-the-other-login").await;

    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("credential-of-the-other-login"),
        "this process now serves the other login's credential"
    );
    let current = authority
        .credential_publication(&target)
        .expect("the lease holds the other login's credential");
    assert_eq!(
        current.generation(),
        2,
        "another publication advances the lease's generation"
    );
    assert_ne!(
        current, recorded,
        "a lease serving another credential names another publication"
    );
}

/// The same for a lease ahead of the other process: this process logged in
/// and published once more (generation 2) before another process logged the
/// target out and in again (its generation 1). This process's next read
/// adopts that publication into its lease, which advances to generation 3,
/// and the publication the lease names is not the recorded one.
#[tokio::test]
async fn a_login_in_another_process_is_another_publication_to_a_lease_ahead_of_it() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let lease_key = target.lease_key().unwrap();
    authority
        .interactive_login(&target, None)
        .await
        .expect("this process logs in");
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.primary_secret = Some("credential-of-this-process".to_owned());
    })
    .await;
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("credential-of-this-process")
    );
    let recorded = authority
        .credential_publication(&target)
        .expect("the lease holds this process's credential");
    assert_eq!(recorded.generation(), 2);
    let recorded_at = lease.snapshot(&lease_key).credential_published_at_millis;

    log_in_again_in_another_process(store.as_ref(), &target, "credential-of-the-other-login").await;

    // The read adopts the other login's publication into this lease; what
    // it then serves is not this row's subject.
    let _ = authority.stored_bearer_token(&target).await;
    assert_ne!(
        lease.snapshot(&lease_key).credential_published_at_millis,
        recorded_at,
        "the lease holds the other login's publication"
    );
    let current = authority
        .credential_publication(&target)
        .expect("the lease holds the other login's credential");
    assert_eq!(
        current.generation(),
        3,
        "another publication advances the lease's larger generation"
    );
    assert_ne!(
        current, recorded,
        "a lease holding another credential names another publication"
    );
}

/// A lease ahead of another process's login serves that login's credential.
/// This process logged in and published once more (generation 2) before
/// another process logged the target out and in again (its generation 1).
/// This process's next read adopts that publication and serves its
/// credential, and so does every read after it; the lease advances once,
/// to generation 3, on the read that adopts it.
#[tokio::test]
async fn a_lease_ahead_serves_a_login_from_another_process() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let lease_key = target.lease_key().unwrap();
    authority
        .interactive_login(&target, None)
        .await
        .expect("this process logs in");
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.primary_secret = Some("credential-of-this-process".to_owned());
    })
    .await;
    assert_eq!(
        lease.snapshot(&lease_key).generation,
        2,
        "this process's lease is ahead of a first login"
    );

    log_in_again_in_another_process(store.as_ref(), &target, "credential-of-the-other-login").await;

    for read in ["first", "second"] {
        assert_eq!(
            authority
                .stored_bearer_token(&target)
                .await
                .map_err(|error| error.to_string()),
            Ok(Some("credential-of-the-other-login".to_owned())),
            "the {read} read serves the other login's credential"
        );
        assert_eq!(
            lease.snapshot(&lease_key).generation,
            3,
            "the other login is another publication: the generation advances once, on the first read"
        );
    }
}

/// Store `tokens` for `target` under a publication of `lease`, as a login
/// in another process does: every process has its own lease handle.
async fn publish_in_process(
    store: &EphemeralTokenStore,
    target: &McpServerIdentity,
    lease: &TestAuthAuthority,
    tokens: &PersistedTokens,
) {
    let key = target.token_key().unwrap();
    let transition = lease
        .acquire_lease(
            &target.lease_key().unwrap(),
            meerkat_core::persisted_token_expires_at_epoch_secs(tokens),
        )
        .unwrap();
    let published =
        meerkat_core::mark_tokens_lifecycle_published_for_transition(&key, tokens, &transition)
            .unwrap();
    store
        .save(&meerkat_core::AdmissionGuard::none(), &key, &published)
        .await
        .unwrap();
}

/// A failed refresh after this process adopted another process's login
/// leaves that login's publication as it was. This process logs in
/// (generation 1); another process logs the target out and in again (its
/// own generation 1, a credential that has expired). This process adopts
/// it, refreshes it, and the refresh's save fails. The rollback stores the
/// other login's credential again, and both processes still name it their
/// current publication.
#[tokio::test]
async fn a_failed_refresh_after_adopting_another_login_keeps_its_publication() {
    let (base, state) = spawn_oauth_fixture().await;
    let inner = Arc::new(EphemeralTokenStore::new());
    let store = Arc::new(FailNextSaveStore {
        inner: Arc::clone(&inner),
        fail_next_save: AtomicBool::new(false),
    });
    let lease = test_auth_lease();
    let authority = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(store.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let key = target.token_key().unwrap();
    let lease_key = target.lease_key().unwrap();
    authority
        .interactive_login(&target, None)
        .await
        .expect("this process logs in");

    let mut tokens = inner.load(&key).await.unwrap().unwrap();
    inner
        .clear(&meerkat_core::AdmissionGuard::none(), &key)
        .await
        .unwrap();
    // A publication time later than this process's.
    tokio::time::sleep(Duration::from_millis(20)).await;
    tokens.primary_secret = Some("credential-of-the-other-login".to_owned());
    tokens.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
    let other = test_auth_lease();
    publish_in_process(inner.as_ref(), &target, &other, &tokens).await;

    store.fail_next_save.store(true, Ordering::SeqCst);
    authority
        .stored_bearer_token(&target)
        .await
        .expect_err("the refresh's save fails");
    assert!(
        !store.fail_next_save.load(Ordering::SeqCst),
        "the injected save failure was consumed by the refresh"
    );

    let restored = inner.load(&key).await.unwrap().unwrap();
    assert_eq!(
        restored.primary_secret.as_deref(),
        Some("credential-of-the-other-login")
    );
    assert_eq!(
        durable_marker::marker_relation_for_tokens_and_snapshot(
            &restored,
            &other.snapshot(&lease_key),
            &key
        ),
        durable_marker::AuthLeaseDurableMarkerRelation::Matches,
        "the process that published the credential still names it its current publication"
    );
    assert_eq!(
        durable_marker::marker_relation_for_tokens_and_snapshot(
            &restored,
            &lease.snapshot(&lease_key),
            &key
        ),
        durable_marker::AuthLeaseDurableMarkerRelation::Matches,
        "so does this process"
    );
    let publisher = FixtureAuthority::with_fixture_http(
        ProviderAuthPersistence::new(inner.clone(), Arc::new(InMemoryCoordinator::new())),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        other.clone(),
    );
    assert!(
        matches!(publisher.stored_bearer_token(&target).await, Ok(Some(_))),
        "the process that published the credential is served"
    );
}

/// A lease this process released serves a later login from another
/// process. This process logs in; another process logs the target out, and
/// this process's next read finds no credential, so its lease is released;
/// then another process logs in again. This process's next read serves that
/// login's credential, under a publication the lease never named before.
#[tokio::test]
async fn a_released_lease_serves_a_later_login_from_another_process() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let key = target.token_key().unwrap();
    let lease_key = target.lease_key().unwrap();
    authority
        .interactive_login(&target, None)
        .await
        .expect("this process logs in");
    let recorded = authority
        .credential_publication(&target)
        .expect("the lease holds the login's credential");

    let mut tokens = store.load(&key).await.unwrap().unwrap();
    store
        .clear(&meerkat_core::AdmissionGuard::none(), &key)
        .await
        .unwrap();
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .map_err(|error| error.to_string()),
        Ok(None),
        "after another process's logout this process reads no credential"
    );
    assert!(
        !lease.snapshot(&lease_key).credential_present,
        "and its lease holds none"
    );

    // A publication time later than every one before it.
    tokio::time::sleep(Duration::from_millis(20)).await;
    tokens.primary_secret = Some("credential-of-the-later-login".to_owned());
    publish_in_process(store.as_ref(), &target, &test_auth_lease(), &tokens).await;

    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .map_err(|error| error.to_string()),
        Ok(Some("credential-of-the-later-login".to_owned())),
        "this process serves the later login's credential"
    );
    assert_ne!(
        authority.credential_publication(&target).as_ref(),
        Some(&recorded),
        "the lease never names the earlier publication for another credential"
    );
}

/// The same for a lease ahead of the later login: this process logged in
/// and published once more (generation 2), found no credential after
/// another process's logout, and then another process logged in (its
/// generation 1). This process serves that login's credential, and its
/// lease advances once, to generation 3: the login is another publication
/// than the one it withdrew.
#[tokio::test]
async fn a_released_lease_ahead_serves_a_later_login_from_another_process() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let key = target.token_key().unwrap();
    let lease_key = target.lease_key().unwrap();
    authority
        .interactive_login(&target, None)
        .await
        .expect("this process logs in");
    republish_stored_tokens(&authority, store.as_ref(), &target, |tokens| {
        tokens.primary_secret = Some("credential-of-this-process".to_owned());
    })
    .await;
    assert_eq!(lease.snapshot(&lease_key).generation, 2);

    let mut tokens = store.load(&key).await.unwrap().unwrap();
    store
        .clear(&meerkat_core::AdmissionGuard::none(), &key)
        .await
        .unwrap();
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .map_err(|error| error.to_string()),
        Ok(None),
        "after another process's logout this process reads no credential"
    );

    // A publication time later than every one before it.
    tokio::time::sleep(Duration::from_millis(20)).await;
    tokens.primary_secret = Some("credential-of-the-later-login".to_owned());
    publish_in_process(store.as_ref(), &target, &test_auth_lease(), &tokens).await;

    for read in ["first", "second"] {
        assert_eq!(
            authority
                .stored_bearer_token(&target)
                .await
                .map_err(|error| error.to_string()),
            Ok(Some("credential-of-the-later-login".to_owned())),
            "the {read} read serves the later login's credential"
        );
        assert_eq!(
            lease.snapshot(&lease_key).generation,
            3,
            "the later login is another publication: the generation advances once, on the first read"
        );
    }
}

/// A release with no credential held keeps the bound the first release
/// left. This process logs in; another process logs the target out; this
/// process's read finds no credential (its lease is released), and its
/// lease is released again with no credential; then another process logs
/// in. This process serves that login's credential.
#[tokio::test]
async fn a_lease_released_twice_serves_a_later_login_from_another_process() {
    let (base, state) = spawn_oauth_fixture().await;
    let store = Arc::new(EphemeralTokenStore::new());
    let lease = test_auth_lease();
    let authority = FixtureAuthority::with_test_http(
        store.clone(),
        recording_browser(Arc::clone(&state)),
        Client::new(),
        lease.clone(),
    );
    let target = McpServerIdentity::from_server_config("glean", format!("{base}/mcp"))
        .with_expected_account("fixture-account-42")
        .unwrap();
    let key = target.token_key().unwrap();
    let lease_key = target.lease_key().unwrap();
    authority
        .interactive_login(&target, None)
        .await
        .expect("this process logs in");

    let mut tokens = store.load(&key).await.unwrap().unwrap();
    store
        .clear(&meerkat_core::AdmissionGuard::none(), &key)
        .await
        .unwrap();
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .map_err(|error| error.to_string()),
        Ok(None),
        "after another process's logout this process reads no credential"
    );
    lease
        .release_lease(&lease_key)
        .expect("a release with no credential held");
    assert!(!lease.snapshot(&lease_key).credential_present);

    // A publication time later than every one before it.
    tokio::time::sleep(Duration::from_millis(20)).await;
    tokens.primary_secret = Some("credential-of-the-later-login".to_owned());
    publish_in_process(store.as_ref(), &target, &test_auth_lease(), &tokens).await;

    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .map_err(|error| error.to_string()),
        Ok(Some("credential-of-the-later-login".to_owned())),
        "this process serves the later login's credential"
    );
}

/// The `401` challenge of a server that names no protected resource
/// metadata.
const CHALLENGE_WITHOUT_RESOURCE_METADATA: &str = r#"Bearer realm="OAuth", error="invalid_token""#;

/// Whether the fixture was asked for `path`.
fn asked_for(state: &TestState, path: &str) -> bool {
    state.request_paths.lock().iter().any(|asked| asked == path)
}

/// A server of the earlier MCP authorization revision (2025-03-26) names no
/// protected resource: its challenge carries no `resource_metadata`, it has
/// no protected resource metadata document, and it serves RFC 8414
/// authorization-server metadata at its own origin. A login discovers that
/// origin's authorization server, registers there and completes against its
/// endpoints, with the configured server URL as the resource.
#[tokio::test]
async fn a_server_with_only_origin_authorization_server_metadata_logs_in() {
    for challenge in [Some(CHALLENGE_WITHOUT_RESOURCE_METADATA), None] {
        let (base, state) = spawn_oauth_fixture().await;
        state
            .protected_resource_absent
            .store(true, Ordering::SeqCst);
        let store = Arc::new(EphemeralTokenStore::new());
        let authority = split_authority(&state, store.clone());
        let target = split_target(&base, "origin-metadata");

        let start = authority
            .login_start(&target, SPLIT_REDIRECT, challenge)
            .await
            .expect("the origin's authorization-server metadata admits the login");
        assert!(
            start
                .authorize_url
                .starts_with(&format!("{base}/authorize?")),
            "the origin's authorization endpoint is used"
        );
        let authorize = reqwest::Url::parse(&start.authorize_url).unwrap();
        let parameter = |name: &str| {
            authorize
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        assert_eq!(
            parameter("resource"),
            Some(format!("{base}/mcp")),
            "the configured server URL is the resource"
        );
        assert_eq!(parameter("code_challenge_method").as_deref(), Some("S256"));
        assert_eq!(parameter("client_id").as_deref(), Some("client-123"));
        assert_eq!(
            state.registration_requests.lock().len(),
            1,
            "the client registers at the origin's registration endpoint"
        );
        let paths = state.request_paths.lock().clone();
        let resource_metadata = paths
            .iter()
            .position(|path| path == "/.well-known/oauth-protected-resource/mcp")
            .expect("the protected resource metadata is asked for first");
        let authorization_metadata = paths
            .iter()
            .position(|path| path == "/.well-known/oauth-authorization-server")
            .expect("the origin's authorization-server metadata is read");
        assert!(resource_metadata < authorization_metadata, "{paths:?}");

        let complete = authority
            .login_complete(&target, split_callback(&start, &start.state))
            .await
            .expect("the login completes against the origin's token endpoint");
        assert_eq!(complete.account_id.as_deref(), Some("fixture-account-42"));
        let token_requests = state.token_requests.lock().clone();
        assert_eq!(token_requests.len(), 1);
        assert_eq!(token_requests[0]["grant_type"], "authorization_code");
        assert_eq!(token_requests[0]["resource"], format!("{base}/mcp"));
        assert_eq!(
            authority
                .stored_bearer_token(&target)
                .await
                .unwrap()
                .as_deref(),
            Some("access-token")
        );
    }
}

/// Without protected resource metadata only the server's own origin can be
/// its authorization server: origin metadata that names another issuer is
/// refused before any registration and before any browser opens.
#[tokio::test]
async fn origin_authorization_server_metadata_naming_another_issuer_is_refused() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    *state.issuer_override.lock() = Some("http://127.0.0.1:9".to_owned());
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "origin-other-issuer");

    let refused = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await;

    let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
        panic!("expected the issuer refusal, got {refused:?}");
    };
    assert!(
        reason.contains(&format!(
            "authorization server metadata issuer 'http://127.0.0.1:9' does not match discovered issuer '{base}'"
        )),
        "{reason}"
    );
    assert!(authority.pending_attempt(&target).unwrap().is_none());
    assert!(state.registration_requests.lock().is_empty());
    assert!(state.token_requests.lock().is_empty());
    assert!(!asked_for(&state, "/authorize"));
}

/// A server with neither document is refused, and the refusal names both
/// the protected resource metadata and the authorization-server metadata
/// that were asked for.
#[tokio::test]
async fn a_server_with_neither_metadata_document_is_refused_naming_both() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    state
        .authorization_metadata_absent
        .store(true, Ordering::SeqCst);
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "no-metadata");

    let refused = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await;

    let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
        panic!("expected a discovery refusal, got {refused:?}");
    };
    assert!(reason.contains("oauth-protected-resource"), "{reason}");
    assert!(
        reason.contains("no authorization server metadata (RFC 8414 or OpenID Connect discovery)"),
        "{reason}"
    );
    assert!(reason.contains(&format!("origin '{base}'")), "{reason}");
    assert!(asked_for(
        &state,
        "/.well-known/oauth-protected-resource/mcp"
    ));
    assert!(asked_for(&state, "/.well-known/oauth-authorization-server"));
    assert!(asked_for(&state, "/.well-known/openid-configuration"));
    assert!(authority.pending_attempt(&target).unwrap().is_none());
    assert!(state.registration_requests.lock().is_empty());
    assert!(!asked_for(&state, "/authorize"));
}

/// Published protected resource metadata decides the authorization server:
/// the server's own origin metadata is never read when the document names
/// another issuer.
#[tokio::test]
async fn published_protected_resource_metadata_decides_the_authorization_server() {
    let (resource_base, resource_state) = spawn_oauth_fixture().await;
    let (issuer_base, issuer_state) = spawn_oauth_fixture().await;
    *resource_state.authorization_server_override.lock() = Some(issuer_base.clone());
    let authority = split_authority(&issuer_state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&resource_base, "published-resource");

    let start = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("the named authorization server admits the login");

    assert!(
        start
            .authorize_url
            .starts_with(&format!("{issuer_base}/authorize?")),
        "the authorization server the document names is used"
    );
    assert!(asked_for(
        &resource_state,
        "/.well-known/oauth-protected-resource/mcp"
    ));
    assert!(
        !asked_for(&resource_state, "/.well-known/oauth-authorization-server"),
        "the server's own origin metadata is not read"
    );
    assert!(resource_state.registration_requests.lock().is_empty());
    assert_eq!(issuer_state.registration_requests.lock().len(), 1);
}

/// A challenge that names protected resource metadata is followed and
/// nothing else: when that document is absent the login is refused, and
/// the server's own origin metadata is not read in its place.
#[tokio::test]
async fn a_challenge_naming_absent_resource_metadata_is_refused_without_origin_metadata() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "named-absent-resource");

    let refused = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(r#"Bearer resource_metadata="/.well-known/oauth-protected-resource/mcp""#),
        )
        .await;

    assert!(
        matches!(refused, Err(McpOAuthError::DiscoveryFailed { .. })),
        "{refused:?}"
    );
    assert!(asked_for(
        &state,
        "/.well-known/oauth-protected-resource/mcp"
    ));
    assert!(!asked_for(
        &state,
        "/.well-known/oauth-authorization-server"
    ));
    assert!(state.registration_requests.lock().is_empty());
    assert!(!asked_for(&state, "/authorize"));
}

/// Published protected resource metadata that names another resource is
/// refused as before: the server's own origin metadata is not read in its
/// place.
#[tokio::test]
async fn published_resource_metadata_for_another_resource_is_refused_without_origin_metadata() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.resource_override.lock() = Some(format!("{base}/other"));
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "other-resource");

    let refused = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await;

    let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
        panic!("expected the resource refusal, got {refused:?}");
    };
    assert!(reason.contains("does not match MCP server"), "{reason}");
    assert!(!asked_for(
        &state,
        "/.well-known/oauth-authorization-server"
    ));
    assert!(state.registration_requests.lock().is_empty());
}

/// A host-registered client stays bound to an authorization server its
/// server's protected resource metadata names: without that document its
/// login is refused, the server's own origin metadata is not read, and the
/// client's secret goes nowhere.
#[tokio::test]
async fn a_fixed_client_is_refused_without_protected_resource_metadata() {
    let method = McpOAuthClientAuthMethod::ClientSecretPost;
    let (base, state) = spawn_fixed_client_fixture(method).await;
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "fixed-no-resource");
    install_registered_fixed_client(&authority, &base, &target, method).await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    state.request_paths.lock().clear();

    let refused = authority
        .login_start_registered(
            &target,
            &registered_base(),
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await;

    let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
        panic!("expected a discovery refusal, got {refused:?}");
    };
    assert!(reason.contains("oauth-protected-resource"), "{reason}");
    assert!(asked_for(
        &state,
        "/.well-known/oauth-protected-resource/mcp"
    ));
    assert!(!asked_for(
        &state,
        "/.well-known/oauth-authorization-server"
    ));
    assert!(!asked_for(&state, "/.well-known/openid-configuration"));
    assert!(state.token_requests.lock().is_empty());
    assert!(!asked_for(&state, "/authorize"));
}

/// The origin's own issuer has two written forms with one RFC 8414
/// metadata URL: the origin, and the origin with one trailing slash. A
/// server that writes the second logs in as well, and the issuer is kept
/// as its metadata states it (the completion reads the same document again
/// for that issuer).
#[tokio::test]
async fn origin_authorization_server_metadata_may_state_its_issuer_with_one_trailing_slash() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    *state.issuer_override.lock() = Some(format!("{base}/"));
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "origin-slash-issuer");

    let start = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("the origin written with a trailing slash is the origin");
    assert!(
        start
            .authorize_url
            .starts_with(&format!("{base}/authorize?"))
    );
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("the completion finds the issuer as the metadata states it");
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
}

/// No other form is the origin: an issuer with a path, with two trailing
/// slashes or on another host is refused before any registration.
#[tokio::test]
async fn origin_authorization_server_metadata_with_a_path_or_another_host_is_refused() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "origin-not-the-issuer");
    let other_host = base.replace("127.0.0.1", "localhost");
    for issuer in [
        format!("{base}/tenant"),
        format!("{base}//"),
        format!("{base}/?tenant=1"),
        other_host,
    ] {
        *state.issuer_override.lock() = Some(issuer.clone());

        let refused = authority
            .login_start(
                &target,
                SPLIT_REDIRECT,
                Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
            )
            .await;

        let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
            panic!("expected the issuer refusal for {issuer}, got {refused:?}");
        };
        assert!(
            reason.contains(&format!(
                "authorization server metadata issuer '{issuer}' does not match discovered issuer '{base}'"
            )),
            "{reason}"
        );
        assert!(authority.pending_attempt(&target).unwrap().is_none());
    }
    assert!(state.registration_requests.lock().is_empty());
    assert!(!asked_for(&state, "/authorize"));
}

/// Published protected resource metadata names its issuer exactly: the
/// trailing-slash form is admitted only for a server's own origin when it
/// publishes no resource metadata.
#[tokio::test]
async fn a_published_issuer_is_still_matched_exactly() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.issuer_override.lock() = Some(format!("{base}/"));
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "published-exact-issuer");

    let refused = authority.login_start(&target, SPLIT_REDIRECT, None).await;

    let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
        panic!("expected the issuer refusal, got {refused:?}");
    };
    assert_eq!(
        reason,
        &format!(
            "authorization server metadata issuer '{base}/' does not match discovered issuer '{base}'"
        )
    );
    assert!(state.registration_requests.lock().is_empty());
}

/// A protected resource metadata URL that answers `status` is not an absent
/// document: the server may publish one, so the login is refused as before
/// and the server's own origin metadata is not read in its place.
async fn assert_unreadable_resource_metadata_is_refused(status: StatusCode) {
    let (base, state) = spawn_oauth_fixture().await;
    *state.protected_resource_answer.lock() = Some(status);
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "unreadable-resource");

    let refused = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await;

    let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
        panic!("expected the resource metadata refusal for {status}, got {refused:?}");
    };
    assert_eq!(
        reason, "no oauth-protected-resource metadata found",
        "{status}"
    );
    assert!(asked_for(
        &state,
        "/.well-known/oauth-protected-resource/mcp"
    ));
    assert!(
        !asked_for(&state, "/.well-known/oauth-authorization-server"),
        "{status}: the server's own origin metadata is not read"
    );
    assert!(!asked_for(&state, "/.well-known/openid-configuration"));
    assert!(!asked_for(&state, "/redirected"));
    assert!(authority.pending_attempt(&target).unwrap().is_none());
    assert!(state.registration_requests.lock().is_empty());
    assert!(!asked_for(&state, "/authorize"));
}

/// A server error of the protected resource metadata URL is not an absent
/// document.
#[tokio::test]
async fn a_resource_metadata_url_that_answers_a_server_error_is_not_absent() {
    for status in [
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        assert_unreadable_resource_metadata_is_refused(status).await;
    }
}

/// A protected resource metadata URL that demands authorization is not an
/// absent document.
#[tokio::test]
async fn a_resource_metadata_url_that_demands_authorization_is_not_absent() {
    for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        assert_unreadable_resource_metadata_is_refused(status).await;
    }
}

/// A protected resource metadata URL that redirects is not an absent
/// document, and the redirect is not followed.
#[tokio::test]
async fn a_resource_metadata_url_that_redirects_is_not_absent() {
    assert_unreadable_resource_metadata_is_refused(StatusCode::TEMPORARY_REDIRECT).await;
}

/// `410 Gone` says, like `404`, that the document is absent: the server's
/// own origin metadata is then read.
#[tokio::test]
async fn a_gone_resource_metadata_url_is_an_absent_document() {
    let (base, state) = spawn_oauth_fixture().await;
    *state.protected_resource_answer.lock() = Some(StatusCode::GONE);
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "gone-resource");

    let start = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("the origin's authorization-server metadata admits the login");

    assert!(
        start
            .authorize_url
            .starts_with(&format!("{base}/authorize?"))
    );
    assert!(asked_for(&state, "/.well-known/oauth-authorization-server"));
}

/// The origin's authorization-server metadata may come from OpenID Connect
/// discovery when its RFC 8414 document is absent, as for any issuer.
#[tokio::test]
async fn origin_authorization_server_metadata_may_come_from_openid_connect_discovery() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    state
        .authorization_metadata_via_openid_configuration
        .store(true, Ordering::SeqCst);
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "origin-openid-discovery");

    let start = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("OpenID Connect discovery at the origin supplies the metadata");
    assert!(
        start
            .authorize_url
            .starts_with(&format!("{base}/authorize?"))
    );
    let paths = state.request_paths.lock().clone();
    let rfc8414 = paths
        .iter()
        .position(|path| path == "/.well-known/oauth-authorization-server")
        .expect("RFC 8414 is tried first");
    let oidc = paths
        .iter()
        .position(|path| path == "/.well-known/openid-configuration")
        .expect("OpenID Connect discovery is tried next");
    assert!(rfc8414 < oidc, "{paths:?}");
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("the completion reads the same document again");
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
}

/// A second start joins the pending attempt of an origin whose issuer is
/// written with a trailing slash: the join reads the metadata again for the
/// issuer as the metadata states it.
#[tokio::test]
async fn a_second_start_joins_the_pending_attempt_of_a_trailing_slash_issuer() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    *state.issuer_override.lock() = Some(format!("{base}/"));
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "origin-slash-join");

    let first = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .unwrap();
    assert_eq!(first.disposition, McpOAuthLoginDisposition::Started);
    let joined = authority
        .login_start(
            &target,
            "http://127.0.0.1:10/mcp/oauth/callback",
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("the join finds the issuer as the metadata states it");
    assert_eq!(joined.disposition, McpOAuthLoginDisposition::Joined);
    assert_eq!(joined.state, first.state);
    assert_eq!(joined.authorize_url, first.authorize_url);
    assert_eq!(
        state.registration_requests.lock().len(),
        1,
        "a join registers no second client"
    );
    authority
        .login_complete(&target, split_callback(&joined, &joined.state))
        .await
        .expect("the joined projection completes the single attempt");
}

const ENDPOINT_PATH_RESOURCE_METADATA: &str = "/mcp/.well-known/oauth-protected-resource";
const ORIGIN_ROOT_RESOURCE_METADATA: &str = "/.well-known/oauth-protected-resource";

/// A server whose own endpoint guard answers the metadata location under
/// its endpoint path: the two well-known URLs at the origin root answer
/// `404`, the one under the endpoint path answers `401` with a challenge
/// that names no resource metadata, and the origin serves
/// authorization-server metadata. That `401` is the endpoint's guard, not a
/// document: the server publishes none, and the login completes against
/// the origin's endpoints.
#[tokio::test]
async fn an_endpoint_path_metadata_location_that_demands_authorization_is_absent() {
    let (base, state) = spawn_oauth_fixture().await;
    state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    *state.endpoint_path_resource_answer.lock() = Some(StatusCode::UNAUTHORIZED);
    let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&base, "guarded-endpoint-path");

    let start = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("the endpoint guard's answer is not a published document");
    assert!(
        start
            .authorize_url
            .starts_with(&format!("{base}/authorize?"))
    );
    for asked in [
        "/.well-known/oauth-protected-resource/mcp",
        ENDPOINT_PATH_RESOURCE_METADATA,
        ORIGIN_ROOT_RESOURCE_METADATA,
        "/.well-known/oauth-authorization-server",
    ] {
        assert!(asked_for(&state, asked), "{asked} was not asked for");
    }
    authority
        .login_complete(&target, split_callback(&start, &start.state))
        .await
        .expect("the login completes against the origin's token endpoint");
    assert_eq!(
        state.token_requests.lock()[0]["resource"],
        format!("{base}/mcp")
    );
    assert_eq!(
        authority
            .stored_bearer_token(&target)
            .await
            .unwrap()
            .as_deref(),
        Some("access-token")
    );
}

/// Under the endpoint path `403` and `405` are the endpoint's own answers
/// as well: the server publishes no document there.
#[tokio::test]
async fn an_endpoint_path_metadata_location_that_is_forbidden_or_not_allowed_is_absent() {
    for status in [StatusCode::FORBIDDEN, StatusCode::METHOD_NOT_ALLOWED] {
        let (base, state) = spawn_oauth_fixture().await;
        state
            .protected_resource_absent
            .store(true, Ordering::SeqCst);
        *state.endpoint_path_resource_answer.lock() = Some(status);
        let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
        let target = split_target(&base, "guarded-endpoint-path");

        let start = authority
            .login_start(
                &target,
                SPLIT_REDIRECT,
                Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
            )
            .await
            .unwrap_or_else(|error| panic!("{status} under the endpoint path: {error:?}"));

        assert!(
            start
                .authorize_url
                .starts_with(&format!("{base}/authorize?")),
            "{status}"
        );
        assert!(asked_for(&state, ENDPOINT_PATH_RESOURCE_METADATA));
        assert!(asked_for(&state, "/.well-known/oauth-authorization-server"));
    }
}

/// A server error or a redirect of the location under the endpoint path is
/// not an absent document there either: the login is refused and the
/// server's own origin metadata is not read.
#[tokio::test]
async fn an_endpoint_path_metadata_location_that_fails_or_redirects_is_not_absent() {
    for status in [
        StatusCode::INTERNAL_SERVER_ERROR,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::TEMPORARY_REDIRECT,
    ] {
        let (base, state) = spawn_oauth_fixture().await;
        state
            .protected_resource_absent
            .store(true, Ordering::SeqCst);
        *state.endpoint_path_resource_answer.lock() = Some(status);
        let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
        let target = split_target(&base, "failing-endpoint-path");

        let refused = authority
            .login_start(
                &target,
                SPLIT_REDIRECT,
                Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
            )
            .await;

        let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
            panic!("expected the resource metadata refusal for {status}, got {refused:?}");
        };
        assert_eq!(
            reason, "no oauth-protected-resource metadata found",
            "{status}"
        );
        assert!(asked_for(&state, ENDPOINT_PATH_RESOURCE_METADATA));
        assert!(!asked_for(
            &state,
            "/.well-known/oauth-authorization-server"
        ));
        assert!(!asked_for(&state, "/redirected"));
        assert!(state.registration_requests.lock().is_empty());
    }
}

/// At the origin root only `404` and `410` say a document is absent: a
/// root well-known URL that demands authorization, forbids or does not
/// allow the request refuses the login, whichever of the two root forms it
/// is, and the server's own origin metadata is not read.
#[tokio::test]
async fn an_origin_root_metadata_location_that_demands_authorization_is_not_absent() {
    for status in [
        StatusCode::UNAUTHORIZED,
        StatusCode::FORBIDDEN,
        StatusCode::METHOD_NOT_ALLOWED,
    ] {
        for path_inserted in [true, false] {
            let (base, state) = spawn_oauth_fixture().await;
            if path_inserted {
                *state.protected_resource_answer.lock() = Some(status);
            } else {
                state
                    .protected_resource_absent
                    .store(true, Ordering::SeqCst);
                *state.origin_root_resource_answer.lock() = Some(status);
            }
            let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
            let target = split_target(&base, "guarded-origin-root");

            let refused = authority
                .login_start(
                    &target,
                    SPLIT_REDIRECT,
                    Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
                )
                .await;

            let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
                panic!(
                    "expected the resource metadata refusal for {status} (path inserted: {path_inserted}), got {refused:?}"
                );
            };
            assert_eq!(
                reason, "no oauth-protected-resource metadata found",
                "{status}"
            );
            assert!(!asked_for(
                &state,
                "/.well-known/oauth-authorization-server"
            ));
            assert!(state.registration_requests.lock().is_empty());
        }
    }
}

/// A `401` under the endpoint path whose own challenge names resource
/// metadata is the server saying it publishes a document: it is not absent,
/// whether or not the caller passed the endpoint's challenge on. The login
/// is refused as before and the server's own origin metadata is not read.
#[tokio::test]
async fn an_endpoint_path_401_whose_challenge_names_resource_metadata_is_not_absent() {
    for challenge in [None, Some(CHALLENGE_WITHOUT_RESOURCE_METADATA)] {
        let (base, state) = spawn_oauth_fixture().await;
        state
            .protected_resource_absent
            .store(true, Ordering::SeqCst);
        *state.endpoint_path_resource_answer.lock() = Some(StatusCode::UNAUTHORIZED);
        state
            .endpoint_path_challenge_names_resource_metadata
            .store(true, Ordering::SeqCst);
        let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
        let target = split_target(&base, "guarded-document");

        let refused = authority
            .login_start(&target, SPLIT_REDIRECT, challenge)
            .await;

        let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
            panic!("expected the resource metadata refusal, got {refused:?}");
        };
        assert_eq!(reason, "no oauth-protected-resource metadata found");
        assert!(asked_for(&state, ENDPOINT_PATH_RESOURCE_METADATA));
        assert!(!asked_for(
            &state,
            "/.well-known/oauth-authorization-server"
        ));
        assert!(!asked_for(&state, "/guarded/resource-metadata"));
        assert!(authority.pending_attempt(&target).unwrap().is_none());
        assert!(state.registration_requests.lock().is_empty());
        assert!(!asked_for(&state, "/authorize"));
    }
}

/// A later location that serves the document is followed although the
/// location under the endpoint path answers its guard's `401`: the
/// authorization server that document names is used, and the server's own
/// origin metadata is not read.
#[tokio::test]
async fn a_document_at_the_origin_root_is_followed_past_a_guarded_endpoint_path() {
    let (resource_base, resource_state) = spawn_oauth_fixture().await;
    let (issuer_base, issuer_state) = spawn_oauth_fixture().await;
    resource_state
        .protected_resource_absent
        .store(true, Ordering::SeqCst);
    *resource_state.endpoint_path_resource_answer.lock() = Some(StatusCode::UNAUTHORIZED);
    *resource_state
        .origin_root_resource_authorization_server
        .lock() = Some(issuer_base.clone());
    let authority = split_authority(&issuer_state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&resource_base, "root-document");

    let start = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("the document at the origin root names the authorization server");

    assert!(
        start
            .authorize_url
            .starts_with(&format!("{issuer_base}/authorize?")),
        "the authorization server the document names is used"
    );
    let paths = resource_state.request_paths.lock().clone();
    let guarded = paths
        .iter()
        .position(|path| path == ENDPOINT_PATH_RESOURCE_METADATA)
        .expect("the location under the endpoint path is asked");
    let root = paths
        .iter()
        .position(|path| path == ORIGIN_ROOT_RESOURCE_METADATA)
        .expect("the origin-root location is asked");
    assert!(guarded < root, "{paths:?}");
    assert!(!asked_for(
        &resource_state,
        "/.well-known/oauth-authorization-server"
    ));
    assert_eq!(issuer_state.registration_requests.lock().len(), 1);
}

/// When two locations serve different documents the earlier location wins:
/// the origin-root URL with the server's path inserted is asked first, and
/// a later location is not asked once it serves a document.
#[tokio::test]
async fn the_earlier_of_two_locations_that_serve_a_document_is_followed() {
    let (resource_base, resource_state) = spawn_oauth_fixture().await;
    let (other_base, other_state) = spawn_oauth_fixture().await;
    *resource_state
        .origin_root_resource_authorization_server
        .lock() = Some(other_base.clone());
    let authority = split_authority(&resource_state, Arc::new(EphemeralTokenStore::new()));
    let target = split_target(&resource_base, "two-documents");

    let start = authority
        .login_start(
            &target,
            SPLIT_REDIRECT,
            Some(CHALLENGE_WITHOUT_RESOURCE_METADATA),
        )
        .await
        .expect("the first location's document names the authorization server");

    assert!(
        start
            .authorize_url
            .starts_with(&format!("{resource_base}/authorize?")),
        "the earlier location's document is the one followed"
    );
    assert!(asked_for(
        &resource_state,
        "/.well-known/oauth-protected-resource/mcp"
    ));
    assert!(!asked_for(&resource_state, ENDPOINT_PATH_RESOURCE_METADATA));
    assert!(!asked_for(&resource_state, ORIGIN_ROOT_RESOURCE_METADATA));
    assert!(other_state.registration_requests.lock().is_empty());
    assert!(other_state.request_paths.lock().is_empty());
}

/// Any mention of resource metadata in the challenge of a `401` under the
/// endpoint path counts as naming a document, whatever the letter case of
/// the parameter's name and however its value is written: the login is
/// refused and the server's own origin metadata is not read.
#[tokio::test]
async fn an_endpoint_path_401_that_mentions_resource_metadata_in_any_form_is_not_absent() {
    for challenge in [
        r#"Bearer error="invalid_token", Resource_Metadata="/guarded/resource-metadata""#,
        r#"Bearer RESOURCE_METADATA="/guarded/resource-metadata""#,
        r#"Bearer error="invalid_token", resource_metadata="/guarded/resource-metadata"#,
        "Bearer resource_metadata=/guarded/resource-metadata",
    ] {
        let (base, state) = spawn_oauth_fixture().await;
        state
            .protected_resource_absent
            .store(true, Ordering::SeqCst);
        *state.endpoint_path_resource_answer.lock() = Some(StatusCode::UNAUTHORIZED);
        *state.endpoint_path_challenge.lock() = Some(challenge);
        let authority = split_authority(&state, Arc::new(EphemeralTokenStore::new()));
        let target = split_target(&base, "guarded-document-form");

        let refused = authority.login_start(&target, SPLIT_REDIRECT, None).await;

        let Err(McpOAuthError::DiscoveryFailed { reason, .. }) = &refused else {
            panic!("expected the resource metadata refusal for {challenge:?}, got {refused:?}");
        };
        assert_eq!(
            reason, "no oauth-protected-resource metadata found",
            "{challenge:?}"
        );
        assert!(asked_for(&state, ENDPOINT_PATH_RESOURCE_METADATA));
        assert!(
            !asked_for(&state, "/.well-known/oauth-authorization-server"),
            "{challenge:?}"
        );
        assert!(state.registration_requests.lock().is_empty());
    }
}
