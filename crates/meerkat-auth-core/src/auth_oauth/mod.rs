//! OAuth 2.0 helpers.
//!
//! PKCE, authorize URL, token-exchange, loopback callback, device-code.
//! Used by per-provider OAuth runtimes in Phase 4b (OpenAI ChatGPT,
//! Anthropic Claude.ai, Google Code Assist).
//!
//! Reference-CLI parity:
//! - Codex ChatGPT OAuth: `codex-rs/login/src/server.rs`
//! - Claude Code Claude.ai OAuth: `src/services/oauth/client.ts`
//! - Gemini CLI Google OAuth: `packages/core/src/code_assist/oauth2.ts`

pub mod jwt;

#[cfg(feature = "oauth")]
pub mod callback;
#[cfg(feature = "oauth")]
pub mod device_code;
#[cfg(feature = "oauth")]
pub mod pkce;
#[cfg(feature = "oauth")]
pub mod token_exchange;

#[cfg(feature = "oauth")]
pub use callback::{
    LoopbackBinding, LoopbackClosed, LoopbackHandle, LoopbackOutcome, LoopbackWaitEnd,
    bind_loopback_callback, bind_loopback_callback_with_redirect, run_loopback_callback,
};
#[cfg(feature = "oauth")]
pub use device_code::{
    DeviceCodeResponse, DevicePollOutcome, poll_device_code, request_device_code,
};
#[cfg(feature = "oauth")]
pub use pkce::{PkceChallenge, PkcePair};
#[cfg(feature = "oauth")]
pub use token_exchange::{
    OAuthClientAuthentication, TokenRequestFailure, TokenRequestProgress,
    exchange_authorization_code, exchange_authorization_code_with_client_auth,
    exchange_authorization_code_with_state, exchange_refresh_token,
    exchange_refresh_token_with_client_auth, exchange_refresh_token_with_progress,
};

use meerkat_core::auth::{RefreshError, RefreshFailureObservation};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Encoding expected by the provider token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OAuthTokenRequestFormat {
    #[default]
    FormUrlEncoded,
    Json,
}

/// OAuth endpoint configuration. Each provider's concrete runtime
/// (Phase 4b) embeds one of these with static URLs and client_id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthEndpoints {
    pub client_id: String,
    /// Authorization URL (browser flow).
    pub authorize_url: String,
    /// Token exchange URL.
    pub token_url: String,
    /// Device-code endpoint (optional; only for flows that support it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_code_url: Option<String>,
    /// Redirect URI for loopback browser flow.
    pub redirect_uri: String,
    /// Scopes to request.
    pub scopes: Vec<String>,
    /// Provider-specific authorize-query params that are part of the public
    /// login contract, not token-exchange headers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_authorize_params: Vec<(String, String)>,
    /// Provider-specific token request body encoding.
    #[serde(default)]
    pub token_request_format: OAuthTokenRequestFormat,
    /// Some providers require the browser callback state to be echoed in the
    /// authorization-code token exchange request.
    #[serde(default)]
    pub include_state_in_token_exchange: bool,
    /// Provider/resource-specific token request params.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_token_params: Vec<(String, String)>,
    /// Scopes to request during refresh-token exchange.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refresh_scopes: Vec<String>,
    /// Optional "beta" or "x-" headers required during OAuth requests
    /// (e.g., Claude Code's `oauth-2025-04-20` beta header).
    #[serde(default)]
    pub extra_headers: Vec<(String, String)>,
}

impl OAuthEndpoints {
    /// Build the authorize URL with PKCE + state. Callers open this URL in
    /// the browser; the user lands on the OAuth provider's consent screen.
    #[cfg(feature = "oauth")]
    pub fn authorize_url_with_pkce(&self, pkce: &PkceChallenge, state: &str) -> String {
        let mut query = vec![
            ("response_type", "code".to_string()),
            ("client_id", self.client_id.clone()),
            ("redirect_uri", self.redirect_uri.clone()),
            ("code_challenge", pkce.code.clone()),
            ("code_challenge_method", pkce.method.to_string()),
            ("state", state.to_string()),
        ];
        if !self.scopes.is_empty() {
            query.push(("scope", self.scopes.join(" ")));
        }
        query.extend(
            self.extra_authorize_params
                .iter()
                .map(|(key, value)| (key.as_str(), value.clone())),
        );
        let qs = query
            .iter()
            .map(|(k, v)| format!("{k}={}", urlencoding::encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        if self.authorize_url.contains('?') {
            format!("{}&{qs}", self.authorize_url)
        } else {
            format!("{}?{qs}", self.authorize_url)
        }
    }
}

/// Successful OAuth token exchange result. `Debug` redacts the tokens.
#[derive(Clone)]
pub struct OAuthTokenResult {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub expires_in_secs: Option<u64>,
    pub scope: Option<String>,
}

impl std::fmt::Debug for OAuthTokenResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthTokenResult")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("id_token", &self.id_token.as_ref().map(|_| "<redacted>"))
            .field("expires_in_secs", &self.expires_in_secs)
            .field("scope", &self.scope)
            .finish()
    }
}

impl OAuthTokenResult {
    pub fn expires_at_from(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<chrono::DateTime<chrono::Utc>>, OAuthError> {
        let Some(expires_in_secs) = self.expires_in_secs else {
            return Ok(None);
        };
        let signed_seconds = i64::try_from(expires_in_secs)
            .map_err(|_| OAuthError::TokenExpiryOutOfRange { expires_in_secs })?;
        let lifetime = chrono::Duration::try_seconds(signed_seconds)
            .ok_or(OAuthError::TokenExpiryOutOfRange { expires_in_secs })?;
        now.checked_add_signed(lifetime)
            .map(Some)
            .ok_or(OAuthError::TokenExpiryOutOfRange { expires_in_secs })
    }
}

/// OAuth flow errors.
///
/// `Display` and `Debug` never render a token endpoint's response body: an
/// authorization server may echo the grant (a refresh token, a code) or other
/// secrets in it, and these errors flow into tool errors, agent-visible
/// connection notices and logs. Only the status and the RFC 6749 `error`
/// code (when it is a well-formed code) are shown; the raw body stays in the
/// field for host code that deliberately reads it.
#[derive(Error)]
pub enum OAuthError {
    #[error("user denied authorization")]
    UserDenied,
    #[error("callback parse error: {0}")]
    CallbackParse(String),
    #[error(
        "token endpoint error: status={status}{code}",
        code = token_endpoint_error_code_display(body)
    )]
    TokenEndpoint { status: u16, body: String },
    #[error("token expires_in is out of range: {expires_in_secs}")]
    TokenExpiryOutOfRange { expires_in_secs: u64 },
    #[error("network error: {0}")]
    Network(String),
    #[error("timeout")]
    Timeout,
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),
    #[error("state mismatch (possible CSRF)")]
    StateMismatch,
    #[error("device flow still pending (poll again)")]
    AuthorizationPending,
    #[error("device flow slow down (increase poll interval)")]
    SlowDown,
    #[error("device flow access denied")]
    AccessDenied,
    #[error("device flow expired")]
    ExpiredToken,
    /// A credential endpoint answered with a redirect. It is refused before
    /// any header or body is read, so neither `Location` nor the body is
    /// kept or rendered.
    #[error(
        "credential endpoint answered with a redirect (status {status}); redirects are refused"
    )]
    RedirectRefused { status: u16 },
    /// The redirect-free credential HTTP client could not be built; no
    /// request is sent with another client.
    #[error(transparent)]
    HttpClientUnavailable(#[from] CredentialHttpClientUnavailable),
    /// The host egress profile refused the endpoint's resolved destination;
    /// nothing was connected. A local refusal, never evidence about the
    /// credential.
    #[error("credential endpoint refused by the host egress profile: {0}")]
    EgressRefused(crate::http_egress::HttpEgressRefusal),
}

/// The redirect-free HTTP client for server-to-server credential requests
/// could not be built. Nothing falls back to a default client, which would
/// follow redirects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the redirect-free credential HTTP client could not be built")]
pub struct CredentialHttpClientUnavailable;

/// The total bound of one request of [`credential_http_client`]: name
/// resolution, connect, TLS, the request, and the response headers and body.
/// A credential endpoint that accepts a request and never answers ends with a
/// timeout error ([`reqwest::Error::is_timeout`]) instead of holding its caller.
pub const CREDENTIAL_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// The connect bound of one request of [`credential_http_client`]: name
/// resolution, TCP and TLS.
pub const CREDENTIAL_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// HTTP client for server-to-server credential requests (token, refresh,
/// device-code and credential-exchange endpoints). It follows no redirects,
/// same-origin included: a credential request goes only to the endpoint it
/// names. Every request is bounded by [`CREDENTIAL_REQUEST_TIMEOUT`] in total
/// and [`CREDENTIAL_CONNECT_TIMEOUT`] to connect. A build failure is
/// returned, never replaced by a default client. Browser authorization
/// redirects and loopback callbacks are not requests of this client and are
/// unaffected.
pub fn credential_http_client() -> Result<reqwest::Client, CredentialHttpClientUnavailable> {
    bounded_credential_http_client(CREDENTIAL_REQUEST_TIMEOUT)
}

/// [`credential_http_client`] whose requests are bounded by `total` (and by
/// [`CREDENTIAL_CONNECT_TIMEOUT`] to connect, or `total` when shorter).
pub(crate) fn bounded_credential_http_client(
    total: std::time::Duration,
) -> Result<reqwest::Client, CredentialHttpClientUnavailable> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CREDENTIAL_CONNECT_TIMEOUT.min(total))
        .timeout(total)
        .build()
        .map_err(|_| CredentialHttpClientUnavailable)
}

/// Same-origin redirects a same-origin credential client follows at most.
pub const MAX_SAME_ORIGIN_REDIRECTS: usize = 3;

/// A failed credential request: a request that passed its client's bound is
/// [`OAuthError::Timeout`], anything else a network failure.
#[cfg(feature = "oauth")]
pub(crate) fn credential_request_error(error: reqwest::Error) -> OAuthError {
    if error.is_timeout() {
        OAuthError::Timeout
    } else {
        OAuthError::Network(error.to_string())
    }
}

/// A credential response body that could not be read or decoded: a body
/// still unread when its client's bound passed is [`OAuthError::Timeout`].
#[cfg(feature = "oauth")]
pub(crate) fn credential_decode_error(error: reqwest::Error) -> OAuthError {
    if error.is_timeout() {
        OAuthError::Timeout
    } else {
        OAuthError::Network(format!("decode: {error}"))
    }
}

/// Whether two URLs share an origin: scheme, host and port (explicit or the
/// scheme's default) all equal. A scheme change (for example https to http
/// on the same host and port) is a different origin.
pub fn same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

/// HTTP client for credential-bearing requests to a configured service that
/// may legitimately redirect within itself (for example a trailing-slash
/// `307`). It follows at most [`MAX_SAME_ORIGIN_REDIRECTS`] redirects, each
/// to the same origin as the hop before; anything else stops, and the
/// caller refuses the `3xx` answer by its status. Configured headers and
/// credentials therefore never leave the origin and never downgrade. A
/// build failure is returned, never replaced by a default client.
pub fn same_origin_credential_http_client()
-> Result<reqwest::Client, CredentialHttpClientUnavailable> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            // A revisited URL stops at once, so the final answer is the 3xx
            // and the caller sees that the call was redirected.
            let follow = attempt.previous().len() <= MAX_SAME_ORIGIN_REDIRECTS
                && !attempt.previous().contains(attempt.url())
                && attempt
                    .previous()
                    .last()
                    .is_some_and(|previous| same_origin(previous, attempt.url()));
            if follow {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| CredentialHttpClientUnavailable)
}

/// Refuse a redirect answer from a credential endpoint by its status alone,
/// before any header or body is read.
pub fn refuse_credential_redirect(status: reqwest::StatusCode) -> Result<(), OAuthError> {
    if status.is_redirection() {
        return Err(OAuthError::RedirectRefused {
            status: status.as_u16(),
        });
    }
    Ok(())
}

impl std::fmt::Debug for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TokenEndpoint { status, body } => f
                .debug_struct("TokenEndpoint")
                .field("status", status)
                .field("error", &well_formed_token_endpoint_error_code(body))
                .field("body", &format_args!("<redacted {} bytes>", body.len()))
                .finish(),
            Self::UserDenied => f.write_str("UserDenied"),
            Self::CallbackParse(detail) => f.debug_tuple("CallbackParse").field(detail).finish(),
            Self::TokenExpiryOutOfRange { expires_in_secs } => f
                .debug_struct("TokenExpiryOutOfRange")
                .field("expires_in_secs", expires_in_secs)
                .finish(),
            Self::Network(detail) => f.debug_tuple("Network").field(detail).finish(),
            Self::Timeout => f.write_str("Timeout"),
            Self::InvalidConfig(detail) => f.debug_tuple("InvalidConfig").field(detail).finish(),
            Self::StateMismatch => f.write_str("StateMismatch"),
            Self::AuthorizationPending => f.write_str("AuthorizationPending"),
            Self::SlowDown => f.write_str("SlowDown"),
            Self::AccessDenied => f.write_str("AccessDenied"),
            Self::ExpiredToken => f.write_str("ExpiredToken"),
            Self::RedirectRefused { status } => f
                .debug_struct("RedirectRefused")
                .field("status", status)
                .finish(),
            Self::HttpClientUnavailable(error) => {
                f.debug_tuple("HttpClientUnavailable").field(error).finish()
            }
            Self::EgressRefused(refusal) => f.debug_tuple("EgressRefused").field(refusal).finish(),
        }
    }
}

/// The RFC 6749 §5.2 `error` code of a token endpoint response body, only
/// when it is a well-formed code (short, lowercase ASCII letters, digits,
/// `_`, `-`, `.`). Anything else is not rendered, so a server cannot smuggle
/// a secret into an error message through the code field either.
fn well_formed_token_endpoint_error_code(body: &str) -> Option<String> {
    oauth_token_endpoint_error_code(body).filter(|code| {
        !code.is_empty()
            && code.len() <= 64
            && code.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-.".contains(&byte)
            })
    })
}

fn token_endpoint_error_code_display(body: &str) -> String {
    well_formed_token_endpoint_error_code(body)
        .map(|code| format!(" error={code}"))
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
struct OAuthTokenEndpointErrorBody {
    error: Option<String>,
}

pub fn oauth_token_endpoint_error_code(body: &str) -> Option<String> {
    let parsed: OAuthTokenEndpointErrorBody = serde_json::from_str(body).ok()?;
    parsed.error.map(|value| value.to_ascii_lowercase())
}

pub fn oauth_refresh_observation(error: &OAuthError) -> RefreshFailureObservation {
    match error {
        OAuthError::TokenEndpoint { status, body } => {
            RefreshFailureObservation::oauth_token_endpoint(
                *status,
                oauth_token_endpoint_error_code(body),
            )
        }
        OAuthError::UserDenied | OAuthError::AccessDenied => {
            RefreshFailureObservation::oauth_error_code("access_denied")
        }
        OAuthError::ExpiredToken => RefreshFailureObservation::oauth_error_code("expired_token"),
        OAuthError::StateMismatch => RefreshFailureObservation::local_credential_unusable(),
        OAuthError::CallbackParse(_)
        | OAuthError::TokenExpiryOutOfRange { .. }
        | OAuthError::Network(_)
        | OAuthError::Timeout
        | OAuthError::InvalidConfig(_)
        | OAuthError::RedirectRefused { .. }
        | OAuthError::HttpClientUnavailable(_)
        // A local egress refusal says nothing about the credential.
        | OAuthError::EgressRefused(_) => RefreshFailureObservation::transient(),
        OAuthError::AuthorizationPending => {
            RefreshFailureObservation::oauth_error_code("authorization_pending")
        }
        OAuthError::SlowDown => RefreshFailureObservation::oauth_error_code("slow_down"),
    }
}

pub fn oauth_refresh_error(error: OAuthError) -> RefreshError {
    let message = error.to_string();
    let observation = oauth_refresh_observation(&error);
    RefreshError::Observed {
        message,
        observation,
    }
}

#[cfg(feature = "oauth")]
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn oauth_token_result_debug_redacts_tokens() {
        const SECRET: &str = "sk-live-secret-value";
        let result = OAuthTokenResult {
            access_token: format!("access-{SECRET}"),
            refresh_token: Some(format!("refresh-{SECRET}")),
            id_token: Some(format!("id-{SECRET}")),
            expires_in_secs: Some(3600),
            scope: Some("openid".into()),
        };
        let rendered = format!("{result:?} {result:#?}");
        assert!(!rendered.contains(SECRET), "secret leaked: {rendered}");
        assert!(rendered.contains("openid"), "{rendered}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
    }

    #[test]
    fn authorize_url_includes_pkce_and_state() {
        let ep = OAuthEndpoints {
            client_id: "cid".into(),
            authorize_url: "https://example.com/oauth/authorize".into(),
            token_url: "https://example.com/oauth/token".into(),
            device_code_url: None,
            redirect_uri: "http://127.0.0.1:8777/callback".into(),
            scopes: vec!["read".into(), "write".into()],
            extra_authorize_params: Vec::new(),
            token_request_format: OAuthTokenRequestFormat::FormUrlEncoded,
            include_state_in_token_exchange: false,
            extra_token_params: Vec::new(),
            refresh_scopes: Vec::new(),
            extra_headers: Vec::new(),
        };
        let pkce = PkcePair::generate_s256();
        let url = ep.authorize_url_with_pkce(&pkce.challenge, "state-abc");
        assert!(url.starts_with("https://example.com/oauth/authorize?"));
        assert!(url.contains("response_type=code"));
        assert!(url.contains("client_id=cid"));
        assert!(url.contains(&format!("code_challenge={}", pkce.challenge.code)));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=state-abc"));
        assert!(url.contains("scope=read%20write"));
        // redirect_uri is URL-encoded.
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8777%2Fcallback"));
    }

    #[test]
    fn authorize_url_preserves_existing_query() {
        let ep = OAuthEndpoints {
            client_id: "cid".into(),
            authorize_url: "https://example.com/authorize?prompt=consent".into(),
            token_url: "https://example.com/token".into(),
            device_code_url: None,
            redirect_uri: "http://localhost/cb".into(),
            scopes: vec![],
            extra_authorize_params: Vec::new(),
            token_request_format: OAuthTokenRequestFormat::FormUrlEncoded,
            include_state_in_token_exchange: false,
            extra_token_params: Vec::new(),
            refresh_scopes: Vec::new(),
            extra_headers: Vec::new(),
        };
        let pkce = PkcePair::generate_s256();
        let url = ep.authorize_url_with_pkce(&pkce.challenge, "x");
        assert!(url.contains("prompt=consent&response_type=code"));
    }

    #[test]
    fn authorize_url_includes_extra_authorize_params() {
        let ep = OAuthEndpoints {
            client_id: "cid".into(),
            authorize_url: "https://example.com/oauth/authorize".into(),
            token_url: "https://example.com/oauth/token".into(),
            device_code_url: None,
            redirect_uri: "http://localhost:1455/auth/callback".into(),
            scopes: vec!["openid".into()],
            extra_authorize_params: vec![
                ("id_token_add_organizations".into(), "true".into()),
                ("codex_cli_simplified_flow".into(), "true".into()),
                ("originator".into(), "codex_cli_rs".into()),
            ],
            token_request_format: OAuthTokenRequestFormat::FormUrlEncoded,
            include_state_in_token_exchange: false,
            extra_token_params: Vec::new(),
            refresh_scopes: Vec::new(),
            extra_headers: Vec::new(),
        };
        let pkce = PkcePair::generate_s256();
        let url = ep.authorize_url_with_pkce(&pkce.challenge, "state-abc");

        assert!(url.contains("id_token_add_organizations=true"));
        assert!(url.contains("codex_cli_simplified_flow=true"));
        assert!(url.contains("originator=codex_cli_rs"));
    }

    fn token_result(expires_in_secs: Option<u64>) -> OAuthTokenResult {
        OAuthTokenResult {
            access_token: "access-token".to_string(),
            refresh_token: None,
            id_token: None,
            expires_in_secs,
            scope: None,
        }
    }

    #[test]
    fn token_expiry_rejects_lifetime_that_cannot_fit_signed_duration() {
        let result = token_result(Some(u64::MAX));
        let err = result
            .expires_at_from(chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap())
            .expect_err("oversized expires_in must not wrap negative");

        assert!(matches!(
            err,
            OAuthError::TokenExpiryOutOfRange {
                expires_in_secs: u64::MAX
            }
        ));
    }

    #[test]
    fn token_expiry_rejects_timestamp_overflow() {
        let result = token_result(Some(1));
        let err = result
            .expires_at_from(chrono::DateTime::<chrono::Utc>::MAX_UTC)
            .expect_err("expires_in must not overflow DateTime bounds");

        assert!(matches!(
            err,
            OAuthError::TokenExpiryOutOfRange { expires_in_secs: 1 }
        ));
    }

    /// A credential endpoint that accepts a request and never answers it
    /// ends the request at the client's bound. Virtual time.
    #[tokio::test(start_paused = true)]
    async fn the_credential_client_ends_a_request_its_endpoint_never_answers() {
        let address = super::redirect_fixture::spawn_slow_endpoint(None).await;
        let request = credential_http_client()
            .unwrap()
            .post(format!("http://{address}/token"))
            .send();
        let error = tokio::time::timeout(CREDENTIAL_REQUEST_TIMEOUT * 10, request)
            .await
            .expect("the client ends the request itself")
            .expect_err("a request its endpoint never answers ends");
        assert!(error.is_timeout(), "{error:?}");
    }

    /// The MCP transports' default client carries tool calls and event
    /// streams: no total bound cuts an answer, however slow. Virtual time.
    #[tokio::test(start_paused = true)]
    async fn the_same_origin_client_never_cuts_a_long_answer() {
        let address =
            super::redirect_fixture::spawn_slow_endpoint(Some(CREDENTIAL_REQUEST_TIMEOUT * 4))
                .await;
        let response = same_origin_credential_http_client()
            .unwrap()
            .post(format!("http://{address}/mcp"))
            .send()
            .await
            .expect("a slow answer still arrives");
        assert_eq!(response.text().await.unwrap(), "{}");
    }
}

#[cfg(test)]
mod token_endpoint_redaction_tests {
    use super::OAuthError;

    const CANARY: &str = "token-endpoint-body-canary";

    #[test]
    fn display_and_debug_show_status_and_code_never_the_body() {
        let error = OAuthError::TokenEndpoint {
            status: 400,
            body: format!(
                r#"{{"error":"invalid_request","error_description":"{CANARY}","refresh_token":"{CANARY}"}}"#
            ),
        };
        let display = error.to_string();
        assert_eq!(
            display,
            "token endpoint error: status=400 error=invalid_request"
        );
        let debug = format!("{error:?}");
        assert!(!debug.contains(CANARY), "{debug}");
        assert!(debug.contains("invalid_request"), "{debug}");
    }

    #[test]
    fn a_malformed_or_absent_error_code_is_not_rendered() {
        for body in [
            format!(r#"{{"error":"bad code {CANARY}"}}"#),
            format!(r#"{{"error":"{}"}}"#, "a".repeat(65)),
            CANARY.to_string(),
            String::new(),
        ] {
            let error = OAuthError::TokenEndpoint { status: 502, body };
            assert_eq!(error.to_string(), "token endpoint error: status=502");
            assert!(!format!("{error:?}").contains(CANARY));
        }
    }
}

/// Test fixture shared by the credential-route redirect regressions.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod redirect_fixture {
    /// A credential endpoint that answers every request with a `302` to a
    /// second listener, which counts the requests that reach it. The
    /// `Location` and the body carry canaries that must never be rendered.
    pub(crate) const LOCATION_CANARY: &str = "redirect-location-secret-canary";
    pub(crate) const BODY_CANARY: &str = "redirect-body-secret-canary";

    /// Read one whole HTTP/1.1 request (headers and its declared body).
    async fn read_request(stream: &mut tokio::net::TcpStream) {
        use tokio::io::AsyncReadExt;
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

    /// A credential endpoint that reads each request and then answers
    /// `200 {}` after `delay`, or never when `delay` is `None` (its
    /// connection stays open).
    pub(crate) async fn spawn_slow_endpoint(
        delay: Option<std::time::Duration>,
    ) -> std::net::SocketAddr {
        use tokio::io::AsyncWriteExt;
        let endpoint = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = endpoint.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = endpoint.accept().await {
                tokio::spawn(async move {
                    read_request(&mut stream).await;
                    match delay {
                        None => std::future::pending::<()>().await,
                        Some(delay) => tokio::time::sleep(delay).await,
                    }
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
                        )
                        .await;
                });
            }
        });
        address
    }

    pub(crate) async fn spawn_redirecting_endpoint()
    -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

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
