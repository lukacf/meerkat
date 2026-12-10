//! OAuth token exchange: authorization_code + refresh_token grants.

use reqwest::Client;

use super::{OAuthEndpoints, OAuthError, OAuthTokenRequestFormat, OAuthTokenResult};

#[derive(serde::Deserialize)]
struct TokenResponseWire {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
}

/// How a token request authenticates the OAuth client (RFC 6749 section
/// 2.3.1). A confidential client's secret goes only where its method puts it
/// and nowhere else; `Debug` never shows it.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum OAuthClientAuthentication<'a> {
    /// A public client: its `client_id` in the request body, no secret.
    Public,
    /// `client_secret_basic`: HTTP Basic authentication with the
    /// form-encoded client id and secret, and no client credentials in the
    /// body.
    SecretBasic(&'a str),
    /// `client_secret_post`: `client_id` and `client_secret` in the body.
    SecretPost(&'a str),
}

impl<'a> OAuthClientAuthentication<'a> {
    /// The body form the existing exchange functions take: a secret, when
    /// given, is sent as `client_secret` in the body.
    fn from_posted_secret(client_secret: Option<&'a str>) -> Self {
        client_secret.map_or(Self::Public, Self::SecretPost)
    }

    /// Where this method puts the client's credentials.
    fn credentials(self, client_id: &str) -> ClientCredentials<'a> {
        match self {
            Self::Public => ClientCredentials {
                body_client_id: Some(client_id.to_owned()),
                body_client_secret: None,
                basic_secret: None,
            },
            Self::SecretPost(secret) => ClientCredentials {
                body_client_id: Some(client_id.to_owned()),
                body_client_secret: Some(secret.to_owned()),
                basic_secret: None,
            },
            Self::SecretBasic(secret) => ClientCredentials {
                body_client_id: None,
                body_client_secret: None,
                basic_secret: Some(secret),
            },
        }
    }
}

/// The client credentials of one token request: in the body, or the secret
/// HTTP Basic authentication carries with the client id.
struct ClientCredentials<'a> {
    body_client_id: Option<String>,
    body_client_secret: Option<String>,
    basic_secret: Option<&'a str>,
}

impl std::fmt::Debug for OAuthClientAuthentication<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Public => "Public",
            Self::SecretBasic(_) => "SecretBasic(<redacted>)",
            Self::SecretPost(_) => "SecretPost(<redacted>)",
        })
    }
}

/// Exchange an authorization code (with PKCE verifier) for a token bundle.
pub async fn exchange_authorization_code(
    http: &Client,
    endpoints: &OAuthEndpoints,
    code: &str,
    pkce_verifier: &str,
    client_secret: Option<&str>,
) -> Result<OAuthTokenResult, OAuthError> {
    exchange_authorization_code_with_state(
        http,
        endpoints,
        code,
        pkce_verifier,
        client_secret,
        None,
    )
    .await
}

/// Exchange an authorization code while echoing the callback state for
/// providers that require it in the token request.
pub async fn exchange_authorization_code_with_state(
    http: &Client,
    endpoints: &OAuthEndpoints,
    code: &str,
    pkce_verifier: &str,
    client_secret: Option<&str>,
    state: Option<&str>,
) -> Result<OAuthTokenResult, OAuthError> {
    exchange_authorization_code_with_client_auth(
        http,
        endpoints,
        code,
        pkce_verifier,
        OAuthClientAuthentication::from_posted_secret(client_secret),
        state,
    )
    .await
}

/// [`exchange_authorization_code_with_state`] authenticating the client by
/// `client_auth`.
pub async fn exchange_authorization_code_with_client_auth(
    http: &Client,
    endpoints: &OAuthEndpoints,
    code: &str,
    pkce_verifier: &str,
    client_auth: OAuthClientAuthentication<'_>,
    state: Option<&str>,
) -> Result<OAuthTokenResult, OAuthError> {
    let credentials = client_auth.credentials(&endpoints.client_id);
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code.to_string()),
        ("redirect_uri", endpoints.redirect_uri.clone()),
    ];
    if let Some(client_id) = credentials.body_client_id {
        form.push(("client_id", client_id));
    }
    form.push(("code_verifier", pkce_verifier.to_string()));
    if let Some(secret) = credentials.body_client_secret {
        form.push(("client_secret", secret));
    }
    if endpoints.include_state_in_token_exchange {
        let state = state.ok_or_else(|| {
            OAuthError::InvalidConfig("provider requires state in token exchange".into())
        })?;
        form.push(("state", state.to_string()));
    }
    for (key, value) in &endpoints.extra_token_params {
        form.push((key.as_str(), value.clone()));
    }
    send_token_request(http, endpoints, &form, credentials.basic_secret).await
}

/// Exchange a refresh_token for a fresh access token.
pub async fn exchange_refresh_token(
    http: &Client,
    endpoints: &OAuthEndpoints,
    refresh_token: &str,
    client_secret: Option<&str>,
) -> Result<OAuthTokenResult, OAuthError> {
    exchange_refresh_token_with_client_auth(
        http,
        endpoints,
        refresh_token,
        OAuthClientAuthentication::from_posted_secret(client_secret),
    )
    .await
}

/// [`exchange_refresh_token`], whose failure also says how far the request
/// got ([`TokenRequestFailure`]). The request and the error are the same.
pub async fn exchange_refresh_token_with_progress(
    http: &Client,
    endpoints: &OAuthEndpoints,
    refresh_token: &str,
    client_secret: Option<&str>,
) -> Result<OAuthTokenResult, TokenRequestFailure> {
    send_refresh_token_request(
        http,
        endpoints,
        refresh_token,
        OAuthClientAuthentication::from_posted_secret(client_secret),
    )
    .await
}

/// [`exchange_refresh_token`] authenticating the client by `client_auth`.
pub async fn exchange_refresh_token_with_client_auth(
    http: &Client,
    endpoints: &OAuthEndpoints,
    refresh_token: &str,
    client_auth: OAuthClientAuthentication<'_>,
) -> Result<OAuthTokenResult, OAuthError> {
    send_refresh_token_request(http, endpoints, refresh_token, client_auth)
        .await
        .map_err(|failure| failure.error)
}

async fn send_refresh_token_request(
    http: &Client,
    endpoints: &OAuthEndpoints,
    refresh_token: &str,
    client_auth: OAuthClientAuthentication<'_>,
) -> Result<OAuthTokenResult, TokenRequestFailure> {
    let credentials = client_auth.credentials(&endpoints.client_id);
    let mut form = vec![
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", refresh_token.to_string()),
    ];
    if let Some(client_id) = credentials.body_client_id {
        form.push(("client_id", client_id));
    }
    if let Some(secret) = credentials.body_client_secret {
        form.push(("client_secret", secret));
    }
    if !endpoints.refresh_scopes.is_empty() {
        form.push(("scope", endpoints.refresh_scopes.join(" ")));
    }
    for (key, value) in &endpoints.extra_token_params {
        form.push((key.as_str(), value.clone()));
    }
    send_token_request_with_progress(http, endpoints, &form, credentials.basic_secret).await
}

/// How far a token request got before it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenRequestProgress {
    /// No connection carried the request to a response status: connecting
    /// failed (name resolution, TCP or TLS), or the connection broke first.
    NoConnection,
    /// No response status arrived for another reason: the host egress
    /// profile refused the destination and nothing was sent, the request
    /// passed its bound, or it failed before a status in a way that names no
    /// failed connection.
    NoStatus,
    /// The endpoint answered with this status.
    Status(u16),
}

/// A failed token request: the error the exchange functions return, and how
/// far the request got. The error alone does not say it: a request that
/// could not be sent and an answer that could not be decoded are both
/// [`OAuthError::Network`].
///
/// A caller that keeps a credential in use through a failed refresh can tell
/// an endpoint that gave no answer of its own from one that answered.
/// `meerkat-copilot` keeps a device sign-in's derived token serving, until
/// that token expires, only for these failures of the sign-in's own refresh:
///
/// - no status ([`TokenRequestProgress::NoConnection`] or
///   [`TokenRequestProgress::NoStatus`]) with [`OAuthError::Timeout`] or
///   [`OAuthError::Network`];
/// - [`TokenRequestProgress::Status`] 408, 429 or 5xx.
///
/// Every other failure keeps nothing serving there: a destination the host
/// egress profile refused ([`OAuthError::EgressRefused`], no status), a
/// redirect ([`OAuthError::RedirectRefused`]), any other status, and a
/// success status whose answer is neither a token nor an OAuth error (it
/// could not be decoded: [`OAuthError::Network`] with a status). A refresh
/// that fails after its grant was answered with a token (a lifetime out of
/// range, for one) is no failure of this type, and keeps nothing serving
/// either.
#[derive(Debug)]
#[non_exhaustive]
pub struct TokenRequestFailure {
    /// The error [`exchange_refresh_token`] returns for the same request.
    pub error: OAuthError,
    /// How far the request got.
    pub progress: TokenRequestProgress,
}

impl TokenRequestFailure {
    pub fn new(error: OAuthError, progress: TokenRequestProgress) -> Self {
        Self { error, progress }
    }
}

/// `basic_secret`: the client secret HTTP Basic authentication carries with
/// `endpoints.client_id` (RFC 6749 section 2.3.1: each form-encoded, then
/// joined by `:`). The header is marked sensitive.
async fn send_token_request(
    http: &Client,
    endpoints: &OAuthEndpoints,
    params: &[(&str, String)],
    basic_secret: Option<&str>,
) -> Result<OAuthTokenResult, OAuthError> {
    send_token_request_with_progress(http, endpoints, params, basic_secret)
        .await
        .map_err(|failure| failure.error)
}

/// [`send_token_request`], whose failure also says how far the request got.
async fn send_token_request_with_progress(
    http: &Client,
    endpoints: &OAuthEndpoints,
    params: &[(&str, String)],
    basic_secret: Option<&str>,
) -> Result<OAuthTokenResult, TokenRequestFailure> {
    let mut req = match endpoints.token_request_format {
        OAuthTokenRequestFormat::FormUrlEncoded => http.post(&endpoints.token_url).form(params),
        OAuthTokenRequestFormat::Json => {
            let body = params
                .iter()
                .map(|(key, value)| ((*key).to_string(), serde_json::Value::String(value.clone())))
                .collect::<serde_json::Map<_, _>>();
            http.post(&endpoints.token_url).json(&body)
        }
    };
    if let Some(secret) = basic_secret {
        req = req.basic_auth(
            urlencoding::encode(&endpoints.client_id),
            Some(urlencoding::encode(secret)),
        );
    }
    for (k, v) in &endpoints.extra_headers {
        req = req.header(k, v);
    }
    let resp = req.send().await.map_err(|e| {
        match crate::http_egress::egress_refusal_in(&e) {
            // The host egress profile's own resolver refused the endpoint:
            // nothing was connected.
            Some(refusal) => TokenRequestFailure::new(
                OAuthError::EgressRefused(refusal),
                TokenRequestProgress::NoStatus,
            ),
            None => {
                let progress = if connection_failed(&e) {
                    TokenRequestProgress::NoConnection
                } else {
                    TokenRequestProgress::NoStatus
                };
                TokenRequestFailure::new(super::credential_request_error(e), progress)
            }
        }
    })?;
    let status = resp.status();
    let answered = TokenRequestProgress::Status(status.as_u16());
    super::refuse_credential_redirect(status)
        .map_err(|error| TokenRequestFailure::new(error, answered))?;
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(TokenRequestFailure::new(
            OAuthError::TokenEndpoint {
                status: status.as_u16(),
                body,
            },
            answered,
        ));
    }
    let body = resp.bytes().await.map_err(|error| {
        TokenRequestFailure::new(super::credential_decode_error(error), answered)
    })?;
    let wire: TokenResponseWire = match serde_json::from_slice(&body) {
        Ok(wire) => wire,
        Err(_) => {
            return Err(TokenRequestFailure::new(
                undecoded_success_answer(status, &body),
                answered,
            ));
        }
    };
    Ok(OAuthTokenResult {
        access_token: wire.access_token,
        refresh_token: wire.refresh_token,
        id_token: wire.id_token,
        expires_in_secs: wire.expires_in,
        scope: wire.scope,
    })
}

/// A success status whose body is no token response. Some authorization
/// servers answer a refused grant that way, with the RFC 6749 section 5.2
/// `error` member: that answer is the endpoint's refusal
/// ([`OAuthError::TokenEndpoint`] with the status it came with), so that a
/// refresh reports the code to the credential lifecycle and not a network
/// failure. Only the code is kept of such a body. Any other body could not
/// be decoded; nothing of it is kept or rendered.
fn undecoded_success_answer(status: reqwest::StatusCode, body: &[u8]) -> OAuthError {
    let refusal = std::str::from_utf8(body)
        .ok()
        .and_then(super::oauth_token_endpoint_error_code);
    match refusal {
        Some(code) => OAuthError::TokenEndpoint {
            status: status.as_u16(),
            body: serde_json::json!({ "error": code }).to_string(),
        },
        None => OAuthError::Network("decode: error decoding response body".to_string()),
    }
}

/// Whether a request failed because no connection carried it to a status:
/// connecting failed (name resolution, TCP or TLS), or the established
/// connection broke (an I/O error of kind connection reset, connection
/// aborted, broken pipe or unexpected end of file anywhere in the error's
/// source chain). A peer that closes the connection without a reset leaves
/// no I/O error and is not one.
fn connection_failed(error: &reqwest::Error) -> bool {
    if error.is_connect() {
        return true;
    }
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
            )
        {
            return true;
        }
        source = cause.source();
    }
    false
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::auth_oauth::redirect_fixture::{
        BODY_CANARY, LOCATION_CANARY, spawn_redirecting_endpoint,
    };
    use crate::auth_oauth::{credential_http_client, poll_device_code, request_device_code};
    use std::sync::atomic::Ordering;

    fn endpoints(token_url: &str) -> OAuthEndpoints {
        OAuthEndpoints {
            client_id: "client".into(),
            authorize_url: "https://issuer.example/authorize".into(),
            token_url: token_url.into(),
            device_code_url: Some(token_url.into()),
            redirect_uri: "http://127.0.0.1:1/callback".into(),
            scopes: vec!["scope".into()],
            extra_authorize_params: Vec::new(),
            token_request_format: OAuthTokenRequestFormat::FormUrlEncoded,
            include_state_in_token_exchange: false,
            extra_token_params: Vec::new(),
            refresh_scopes: Vec::new(),
            extra_headers: Vec::new(),
        }
    }

    fn assert_refused(error: OAuthError) {
        assert!(
            matches!(error, OAuthError::RedirectRefused { status: 302 }),
            "{error:?}"
        );
        let rendered = format!("{error} {error:?}");
        assert!(!rendered.contains(LOCATION_CANARY), "{rendered}");
        assert!(!rendered.contains(BODY_CANARY), "{rendered}");
    }

    #[tokio::test]
    async fn credential_endpoints_never_follow_a_redirect() {
        let http = credential_http_client().unwrap();
        let (url, target_hits) = spawn_redirecting_endpoint().await;
        let endpoints = endpoints(&url);
        assert_refused(
            exchange_authorization_code(&http, &endpoints, "code", "verifier", None)
                .await
                .unwrap_err(),
        );
        assert_refused(
            exchange_refresh_token(&http, &endpoints, "refresh-secret", Some("client-secret"))
                .await
                .unwrap_err(),
        );
        assert_refused(request_device_code(&http, &endpoints).await.unwrap_err());
        assert_refused(
            poll_device_code(&http, &endpoints, "device-code", None)
                .await
                .err()
                .expect("a redirect answer is refused"),
        );
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "no grant, refresh token or device code reached the redirect target"
        );
    }

    /// A token endpoint that accepts the request and never answers ends the
    /// exchange as [`OAuthError::Timeout`]. Virtual time.
    #[tokio::test(start_paused = true)]
    async fn a_token_request_its_endpoint_never_answers_is_oauth_timeout() {
        let address = crate::auth_oauth::redirect_fixture::spawn_slow_endpoint(None).await;
        let http = credential_http_client().unwrap();
        let endpoints = endpoints(&format!("http://{address}/token"));
        let bound = crate::auth_oauth::CREDENTIAL_REQUEST_TIMEOUT * 10;
        let error = tokio::time::timeout(
            bound,
            exchange_authorization_code(&http, &endpoints, "code", "verifier", None),
        )
        .await
        .expect("the client ends the exchange itself")
        .unwrap_err();
        assert!(matches!(error, OAuthError::Timeout), "{error:?}");
        let error = tokio::time::timeout(
            bound,
            exchange_refresh_token(&http, &endpoints, "refresh-secret", None),
        )
        .await
        .expect("the client ends the refresh itself")
        .unwrap_err();
        assert!(matches!(error, OAuthError::Timeout), "{error:?}");
    }

    #[test]
    fn same_origin_compares_scheme_host_and_port() {
        use crate::auth_oauth::same_origin;
        let url = |raw: &str| reqwest::Url::parse(raw).unwrap();
        assert!(same_origin(
            &url("https://h.example/mcp"),
            &url("https://h.example/mcp/")
        ));
        assert!(same_origin(
            &url("https://h.example/a"),
            &url("https://h.example:443/b")
        ));
        // A downgrade on the same host and port is another origin.
        assert!(!same_origin(
            &url("https://h.example:8443/mcp"),
            &url("http://h.example:8443/mcp")
        ));
        assert!(!same_origin(
            &url("https://h.example/mcp"),
            &url("https://cdn.example/mcp")
        ));
        assert!(!same_origin(
            &url("https://h.example/mcp"),
            &url("https://h.example:444/mcp")
        ));
    }

    /// One token request as the endpoint received it: its `Authorization`
    /// header and its form body.
    type RecordedTokenRequest = (Option<String>, std::collections::BTreeMap<String, String>);

    type RecordedTokenRequests = std::sync::Arc<parking_lot::Mutex<Vec<RecordedTokenRequest>>>;

    async fn record_token_request(
        axum::extract::State(recorded): axum::extract::State<RecordedTokenRequests>,
        headers: axum::http::HeaderMap,
        axum::Form(body): axum::Form<std::collections::BTreeMap<String, String>>,
    ) -> axum::Json<serde_json::Value> {
        let authorization = headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        recorded.lock().push((authorization, body));
        axum::Json(serde_json::json!({
            "access_token": "access",
            "refresh_token": "refresh-next",
            "expires_in": 60
        }))
    }

    /// A token endpoint that records each request and answers a token.
    async fn spawn_recording_token_endpoint() -> (String, RecordedTokenRequests) {
        let recorded = RecordedTokenRequests::default();
        let app = axum::Router::new()
            .route("/token", axum::routing::post(record_token_request))
            .with_state(std::sync::Arc::clone(&recorded));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{address}/token"), recorded)
    }

    /// The client id and secret of a Basic header, decoded as an
    /// authorization server does (RFC 6749 section 2.3.1: each part
    /// form-encoded, then joined by `:`).
    fn basic_credentials(header: &str) -> (String, String) {
        use base64::Engine as _;
        let encoded = header.strip_prefix("Basic ").expect("a Basic header");
        let decoded = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .unwrap(),
        )
        .unwrap();
        // The client id's own `:` is encoded, so the first one separates.
        let (client_id, secret) = decoded.split_once(':').unwrap();
        (
            urlencoding::decode(client_id).unwrap().into_owned(),
            urlencoding::decode(secret).unwrap().into_owned(),
        )
    }

    const CLIENT_SECRET: &str = "s3cret/with+reserved=chars ~";

    #[tokio::test]
    async fn client_secret_basic_authenticates_in_the_header_only() {
        let (url, recorded) = spawn_recording_token_endpoint().await;
        let http = credential_http_client().unwrap();
        let mut endpoints = endpoints(&url);
        endpoints.client_id = "fixed.client:1".into();
        let auth = OAuthClientAuthentication::SecretBasic(CLIENT_SECRET);
        exchange_authorization_code_with_client_auth(
            &http, &endpoints, "code", "verifier", auth, None,
        )
        .await
        .unwrap();
        exchange_refresh_token_with_client_auth(&http, &endpoints, "refresh", auth)
            .await
            .unwrap();
        let recorded = recorded.lock().clone();
        assert_eq!(recorded.len(), 2);
        for (authorization, body) in &recorded {
            let authorization = authorization.as_deref().expect("HTTP Basic is sent");
            assert_eq!(
                basic_credentials(authorization),
                ("fixed.client:1".to_owned(), CLIENT_SECRET.to_owned())
            );
            assert!(!body.contains_key("client_id"), "{body:?}");
            assert!(!body.contains_key("client_secret"), "{body:?}");
        }
        assert_eq!(recorded[0].1["grant_type"], "authorization_code");
        assert_eq!(recorded[0].1["code_verifier"], "verifier");
        assert_eq!(recorded[1].1["grant_type"], "refresh_token");
        assert_eq!(recorded[1].1["refresh_token"], "refresh");
    }

    #[tokio::test]
    async fn client_secret_post_authenticates_in_the_body_only() {
        let (url, recorded) = spawn_recording_token_endpoint().await;
        let http = credential_http_client().unwrap();
        let endpoints = endpoints(&url);
        let auth = OAuthClientAuthentication::SecretPost(CLIENT_SECRET);
        exchange_authorization_code_with_client_auth(
            &http, &endpoints, "code", "verifier", auth, None,
        )
        .await
        .unwrap();
        exchange_refresh_token_with_client_auth(&http, &endpoints, "refresh", auth)
            .await
            .unwrap();
        // The existing form: a secret given to it is posted the same way.
        exchange_refresh_token(&http, &endpoints, "refresh", Some(CLIENT_SECRET))
            .await
            .unwrap();
        let recorded = recorded.lock().clone();
        assert_eq!(recorded.len(), 3);
        for (authorization, body) in &recorded {
            assert_eq!(authorization, &None);
            assert_eq!(body["client_id"], "client");
            assert_eq!(body["client_secret"], CLIENT_SECRET);
        }
    }

    #[tokio::test]
    async fn a_public_client_sends_its_id_and_no_secret() {
        let (url, recorded) = spawn_recording_token_endpoint().await;
        let http = credential_http_client().unwrap();
        let endpoints = endpoints(&url);
        exchange_authorization_code(&http, &endpoints, "code", "verifier", None)
            .await
            .unwrap();
        exchange_refresh_token_with_client_auth(
            &http,
            &endpoints,
            "refresh",
            OAuthClientAuthentication::Public,
        )
        .await
        .unwrap();
        for (authorization, body) in recorded.lock().iter() {
            assert_eq!(authorization, &None);
            assert_eq!(body["client_id"], "client");
            assert!(!body.contains_key("client_secret"), "{body:?}");
        }
    }

    #[test]
    fn client_authentication_debug_never_shows_the_secret() {
        for auth in [
            OAuthClientAuthentication::SecretBasic(CLIENT_SECRET),
            OAuthClientAuthentication::SecretPost(CLIENT_SECRET),
        ] {
            let rendered = format!("{auth:?} {auth:#?}");
            assert!(!rendered.contains("s3cret"), "{rendered}");
            assert!(rendered.contains("<redacted>"), "{rendered}");
        }
    }

    /// What a refusing endpoint says beside its code. No error may repeat it.
    const REFUSAL_DESCRIPTION: &str = "the endpoint's own words about the refused grant";

    /// A token endpoint that refuses every grant with a success status and
    /// the RFC 6749 section 5.2 `error` member `code`, as some providers
    /// answer a refused refresh.
    async fn spawn_endpoint_refusing_with_a_success_status(code: &'static str) -> String {
        let app = axum::Router::new().route(
            "/token",
            axum::routing::post(move || async move {
                axum::Json(serde_json::json!({
                    "error": code,
                    "error_description": REFUSAL_DESCRIPTION,
                }))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{address}/token")
    }

    /// A refused refresh that the endpoint answers with a success status is
    /// the OAuth error its `error` member carries: the lifecycle is told the
    /// code, not a network failure. Only the code is kept of the answer.
    #[tokio::test]
    async fn a_refusal_answered_with_a_success_status_is_the_oauth_error_it_carries() {
        use crate::auth_oauth::oauth_refresh_observation;
        use meerkat_core::auth::RefreshFailureObservation;

        for code in ["invalid_grant", "bad_refresh_token"] {
            let url = spawn_endpoint_refusing_with_a_success_status(code).await;
            let http = credential_http_client().unwrap();
            let endpoints = endpoints(&url);

            let refresh = exchange_refresh_token(&http, &endpoints, "refresh-secret", None)
                .await
                .unwrap_err();
            let exchange = exchange_authorization_code(&http, &endpoints, "code", "verifier", None)
                .await
                .unwrap_err();
            let progressed =
                exchange_refresh_token_with_progress(&http, &endpoints, "refresh-secret", None)
                    .await
                    .unwrap_err();
            assert_eq!(progressed.progress, TokenRequestProgress::Status(200));
            for error in [refresh, exchange, progressed.error] {
                assert!(
                    matches!(&error, OAuthError::TokenEndpoint { status: 200, .. }),
                    "{code}: the answer is the endpoint's refusal: {error:?}"
                );
                assert_eq!(
                    oauth_refresh_observation(&error),
                    RefreshFailureObservation::oauth_token_endpoint(200, Some(code.to_string())),
                    "{code}: the lifecycle is told the refusal's code"
                );
                let OAuthError::TokenEndpoint { body, .. } = &error else {
                    panic!("matched above");
                };
                let rendered = format!("{error} {error:?} {body}");
                assert!(
                    !rendered.contains(REFUSAL_DESCRIPTION),
                    "{code}: nothing of the answer but its code is kept: {rendered}"
                );
            }
        }
    }

    /// Control. A success status whose body is neither a token nor an OAuth
    /// error stays what it was: an answer that could not be decoded.
    #[tokio::test]
    async fn a_success_status_without_a_token_or_an_error_is_still_undecoded() {
        let app = axum::Router::new().route(
            "/token",
            axum::routing::post(|| async { axum::Json(serde_json::json!({"note": "no token"})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let http = credential_http_client().unwrap();
        let endpoints = endpoints(&format!("http://{address}/token"));
        let failure =
            exchange_refresh_token_with_progress(&http, &endpoints, "refresh-secret", None)
                .await
                .unwrap_err();
        assert!(
            matches!(&failure.error, OAuthError::Network(detail) if detail.starts_with("decode: ")),
            "{:?}",
            failure.error
        );
        assert_eq!(failure.progress, TokenRequestProgress::Status(200));
    }

    /// A request no connection carried got no status and says so; a refused
    /// one names the status; a redirect is refused by its status.
    #[tokio::test]
    async fn a_failed_token_request_says_how_far_it_got() {
        // A port nothing listens on: the listener is bound, then dropped.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let http = credential_http_client().unwrap();
        let unreachable = endpoints(&format!("http://{address}/token"));
        let failure =
            exchange_refresh_token_with_progress(&http, &unreachable, "refresh-secret", None)
                .await
                .unwrap_err();
        assert!(
            matches!(failure.error, OAuthError::Network(_)),
            "{:?}",
            failure.error
        );
        assert_eq!(failure.progress, TokenRequestProgress::NoConnection);

        let (redirecting, _target_hits) = spawn_redirecting_endpoint().await;
        let failure = exchange_refresh_token_with_progress(
            &http,
            &endpoints(&redirecting),
            "refresh-secret",
            None,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(failure.error, OAuthError::RedirectRefused { status: 302 }),
            "{:?}",
            failure.error
        );
        assert_eq!(failure.progress, TokenRequestProgress::Status(302));

        let app = axum::Router::new().route(
            "/token",
            axum::routing::post(|| async {
                (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    axum::Json(serde_json::json!({"error": "temporarily_unavailable"})),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let answering = endpoints(&format!("http://{address}/token"));
        let failure =
            exchange_refresh_token_with_progress(&http, &answering, "refresh-secret", None)
                .await
                .unwrap_err();
        assert!(
            matches!(failure.error, OAuthError::TokenEndpoint { status: 503, .. }),
            "{:?}",
            failure.error
        );
        assert_eq!(failure.progress, TokenRequestProgress::Status(503));
    }

    /// A request its endpoint accepts and never answers passed its bound
    /// with no status: a timeout, and no failed connection. Virtual time.
    #[tokio::test(start_paused = true)]
    async fn a_token_request_that_times_out_got_no_status() {
        let address = crate::auth_oauth::redirect_fixture::spawn_slow_endpoint(None).await;
        let http = credential_http_client().unwrap();
        let endpoints = endpoints(&format!("http://{address}/token"));
        let failure = tokio::time::timeout(
            crate::auth_oauth::CREDENTIAL_REQUEST_TIMEOUT * 10,
            exchange_refresh_token_with_progress(&http, &endpoints, "refresh-secret", None),
        )
        .await
        .expect("the client ends the refresh itself")
        .unwrap_err();
        assert!(
            matches!(failure.error, OAuthError::Timeout),
            "{:?}",
            failure.error
        );
        assert_eq!(failure.progress, TokenRequestProgress::NoStatus);
    }
}
