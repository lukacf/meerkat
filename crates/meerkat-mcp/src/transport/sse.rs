use super::protected::{
    ProtectedMetadataState, answer_for_undecoded, has_protected_metadata, protected_http_client,
    protected_sse_stream, serialize_bounded_message,
};
use futures::StreamExt;
use futures::{Future, stream::BoxStream};
use http::Uri;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap};
use sse_stream::{Error as SseError, Sse};
use std::sync::Arc;

use meerkat_auth_core::http_egress::HttpEgressError;
use rmcp::model::{ClientJsonRpcMessage, ServerJsonRpcMessage};
use rmcp::service::RoleClient;
use rmcp::transport::Transport;
use rmcp::transport::common::http_header::{
    EVENT_STREAM_MIME_TYPE, HEADER_LAST_EVENT_ID, JSON_MIME_TYPE,
};

use super::EgressGuard;
use super::streamable_http::{RequestDispatch, RequestDisposition, request_dispatch};

#[derive(thiserror::Error, Debug)]
pub enum SseTransportError<E: std::error::Error + Send + Sync + 'static> {
    #[error("SSE error: {0}")]
    Sse(#[from] SseError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Client error: {0}")]
    Client(E),
    #[error("unexpected end of stream")]
    UnexpectedEndOfStream,
    #[error("Unexpected content type: {0:?}")]
    UnexpectedContentType(Option<String>),
    #[error("Invalid uri: {0}")]
    InvalidUri(#[from] http::uri::InvalidUri),
    #[error("Invalid uri parts: {0}")]
    InvalidUriParts(#[from] http::uri::InvalidUriParts),
    #[error("MCP SSE message endpoint is not on the configured origin")]
    CrossOriginMessageEndpoint,
}

pub trait SseClient: Clone + Send + Sync + 'static {
    type Error: std::error::Error + Send + Sync + 'static;

    /// What the transports of this client's connection share.
    fn protected_metadata(&self) -> ProtectedMetadataState {
        ProtectedMetadataState::default()
    }

    fn post_message(
        &self,
        uri: Uri,
        message: ClientJsonRpcMessage,
        auth_token: Option<String>,
    ) -> impl Future<Output = Result<(), SseTransportError<Self::Error>>> + Send + '_;

    fn get_stream(
        &self,
        uri: Uri,
        last_event_id: Option<String>,
        auth_token: Option<String>,
    ) -> impl Future<
        Output = Result<BoxStream<'static, Result<Sse, SseError>>, SseTransportError<Self::Error>>,
    > + Send
    + '_;
}

#[derive(Debug, Clone)]
pub struct SseClientConfig {
    pub sse_endpoint: Arc<str>,
    pub use_message_endpoint: Option<String>,
}

impl Default for SseClientConfig {
    fn default() -> Self {
        Self {
            sse_endpoint: "".into(),
            use_message_endpoint: None,
        }
    }
}

pub struct SseClientTransport<C: SseClient> {
    client: C,
    message_endpoint: Uri,
    source_endpoint: Uri,
    stream: Option<BoxStream<'static, Result<Sse, SseError>>>,
    /// The connection's shared state, for what this transport logs.
    shared: ProtectedMetadataState,
}

impl<C: SseClient> Transport<RoleClient> for SseClientTransport<C> {
    type Error = SseTransportError<C::Error>;

    async fn receive(&mut self) -> Option<ServerJsonRpcMessage> {
        let stream = self.stream.as_mut()?;
        loop {
            let next = stream.next().await;
            match next {
                Some(Ok(event)) => {
                    let is_message = matches!(event.event.as_deref(), None | Some("" | "message"));
                    if let Some(data) = event.data {
                        // Asked of the event's data before anything of it is
                        // decoded. This transport decodes the data of every
                        // event, whatever its kind, so it asks every event:
                        // one that uses a key in the namespace the JSON
                        // layer reserves for itself, or whose arrays and
                        // objects nest deeper than the bound on nesting, is
                        // not decoded.
                        let refused =
                            meerkat_core::ReservedJsonKey::in_request_bytes(data.as_bytes())
                                .is_some();
                        let decoded = if refused {
                            None
                        } else {
                            serde_json::from_str::<ServerJsonRpcMessage>(&data).ok()
                        };
                        match decoded {
                            Some(message) => return Some(message),
                            // An event of another kind, or one without data,
                            // whose data is no message: passed over, as
                            // before.
                            None if !refused && (!is_message || data.trim().is_empty()) => {}
                            // An answer this host did not decode ends its
                            // request with the fixed error in its place. Any
                            // other message it did not decode ends none and
                            // is logged by its size.
                            None => match answer_for_undecoded(data.as_bytes()) {
                                Some(error) => return Some(error),
                                None => self.shared.log_refused("sse", data.len()),
                            },
                        }
                    }
                }
                Some(Err(_)) | None => return None,
            }
        }
    }

    fn send(
        &mut self,
        item: rmcp::service::TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        let client = self.client.clone();
        let uri = self.message_endpoint.clone();
        let source = self.source_endpoint.clone();
        async move {
            // `start_with_client` refused another origin; every message,
            // ordinary or protected, is still checked before it is posted.
            if !same_origin(&source, &uri) {
                return Err(SseTransportError::CrossOriginMessageEndpoint);
            }
            client.post_message(uri, item, None).await
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.stream.take();
        Ok(())
    }
}

impl<C: SseClient> SseClientTransport<C> {
    pub async fn start_with_client(
        client: C,
        config: SseClientConfig,
    ) -> Result<Self, SseTransportError<C::Error>> {
        let sse_endpoint = config.sse_endpoint.as_ref().parse::<http::Uri>()?;

        let mut sse_stream = client.get_stream(sse_endpoint.clone(), None, None).await?;
        let message_endpoint = if let Some(endpoint) = config.use_message_endpoint.clone() {
            let ep = endpoint.parse::<http::Uri>()?;
            let mut sse_endpoint_parts = sse_endpoint.clone().into_parts();
            sse_endpoint_parts.path_and_query = ep.into_parts().path_and_query;
            Uri::from_parts(sse_endpoint_parts)?
        } else {
            loop {
                let sse = sse_stream
                    .next()
                    .await
                    .ok_or(SseTransportError::UnexpectedEndOfStream)??;
                let Some("endpoint") = sse.event.as_deref() else {
                    continue;
                };
                let ep = sse.data.unwrap_or_default();
                break message_endpoint(sse_endpoint.clone(), ep)?;
            }
        };
        // Every message goes to the message endpoint, so it must be on the
        // configured origin (scheme, host and effective port). An endpoint on
        // another origin is refused here, before initialize or any post.
        if !same_origin(&sse_endpoint, &message_endpoint) {
            return Err(SseTransportError::CrossOriginMessageEndpoint);
        }

        Ok(Self {
            shared: client.protected_metadata(),
            client,
            message_endpoint,
            source_endpoint: sse_endpoint,
            stream: Some(sse_stream),
        })
    }
}

fn same_origin(left: &Uri, right: &Uri) -> bool {
    fn port(uri: &Uri) -> Option<u16> {
        uri.port_u16().or_else(|| match uri.scheme_str() {
            Some("http") => Some(80),
            Some("https") => Some(443),
            _ => None,
        })
    }
    left.scheme_str() == right.scheme_str()
        && left
            .host()
            .zip(right.host())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        && port(left) == port(right)
}

fn message_endpoint<E: std::error::Error + Send + Sync + 'static>(
    base: http::Uri,
    endpoint: String,
) -> Result<http::Uri, SseTransportError<E>> {
    if endpoint.starts_with("http://") || endpoint.starts_with("https://") {
        return Ok(endpoint.parse::<http::Uri>()?);
    }

    let mut base_parts = base.into_parts();

    if endpoint.starts_with('?') {
        if let Some(base_path_and_query) = &base_parts.path_and_query {
            let base_path = base_path_and_query.path();
            base_parts.path_and_query = Some(format!("{base_path}{endpoint}").parse()?);
        } else {
            base_parts.path_and_query = Some(format!("/{endpoint}").parse()?);
        }
    } else {
        let path_to_use = if endpoint.starts_with('/') {
            endpoint
        } else {
            format!("/{endpoint}")
        };
        base_parts.path_and_query = Some(path_to_use.parse()?);
    }

    Ok(http::Uri::from_parts(base_parts)?)
}

/// Shared HTTP client for SSE connections.
///
/// Reuses a single `reqwest::Client` for connection pooling and better performance.
/// A default client is created via `new()`, or pass an existing client via `with_client()`.
#[derive(Clone)]
pub(crate) struct ReqwestSseClient {
    /// Follows only same-origin redirects. A build failure is kept, and every
    /// request fails with it; nothing falls back to a default client.
    client: Result<reqwest::Client, meerkat_auth_core::auth_oauth::CredentialHttpClientUnavailable>,
    headers: HeaderMap,
    protected_metadata: ProtectedMetadataState,
    /// The host egress profile every request is admitted by, the
    /// server-selected message endpoint included; a required profile also
    /// supplies the clients.
    egress: EgressGuard,
}

impl std::fmt::Debug for ReqwestSseClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReqwestSseClient")
            .field("headers", &super::RedactedHeaders(&self.headers))
            .finish_non_exhaustive()
    }
}

/// Lazy-initialized shared client for SSE transports. Requests carry the
/// configured headers and any bearer, so it follows only same-origin
/// redirects.
static DEFAULT_SSE_CLIENT: std::sync::LazyLock<
    Result<reqwest::Client, meerkat_auth_core::auth_oauth::CredentialHttpClientUnavailable>,
> = std::sync::LazyLock::new(meerkat_auth_core::auth_oauth::same_origin_credential_http_client);

/// A redirect answer the client's configured redirect policy did not follow
/// (for example another origin, the hop limit, a protected call, or a
/// missing or invalid `Location`), refused by its status before any header
/// or body is read.
fn refuse_redirect(status: reqwest::StatusCode) -> Result<(), SseTransportError<reqwest::Error>> {
    if status.is_redirection() {
        return Err(SseTransportError::Io(std::io::Error::other(format!(
            "MCP server answered with a redirect (status {}) that the configured redirect policy does not follow; refused",
            status.as_u16()
        ))));
    }
    Ok(())
}

impl ReqwestSseClient {
    /// Create a new SSE client using the shared default reqwest::Client
    pub(crate) fn new(headers: HeaderMap) -> Self {
        Self {
            client: DEFAULT_SSE_CLIENT.clone(),
            headers,
            protected_metadata: Default::default(),
            egress: EgressGuard::default(),
        }
    }

    /// Create an SSE client with a custom reqwest::Client
    #[allow(dead_code)]
    pub(crate) fn with_client(client: reqwest::Client, headers: HeaderMap) -> Self {
        Self {
            client: Ok(client),
            headers,
            protected_metadata: Default::default(),
            egress: EgressGuard::default(),
        }
    }

    /// Apply the host egress profile of this attempt to every request.
    pub(crate) fn with_egress(mut self, egress: EgressGuard) -> Self {
        self.egress = egress;
        self
    }

    /// The ordinary client: the required profile's own, or the existing
    /// trusted-host client. A required profile never falls back to it; an
    /// unbuildable one leaves a tool call affirmatively unsent.
    fn client(
        &self,
        dispatch: Option<&RequestDispatch>,
    ) -> Result<&reqwest::Client, SseTransportError<reqwest::Error>> {
        match self.egress.ordinary_client() {
            Some(Ok(client)) => Ok(client),
            Some(Err(reason)) => Err(egress_error(
                self.egress
                    .refuse(dispatch, HttpEgressError::Unavailable(reason)),
            )),
            None => self.client.as_ref().map_err(|_| {
                SseTransportError::Io(std::io::Error::other("MCP HTTP client unavailable"))
            }),
        }
    }

    /// The protected-call client: the required profile's own, or the
    /// existing static one.
    fn protected_client(
        &self,
        dispatch: Option<&RequestDispatch>,
    ) -> Result<&reqwest::Client, SseTransportError<reqwest::Error>> {
        match self.egress.protected_client() {
            Some(Ok(client)) => Ok(client),
            Some(Err(reason)) => Err(egress_error(
                self.egress
                    .refuse(dispatch, HttpEgressError::Unavailable(reason)),
            )),
            None => Ok(protected_http_client()?),
        }
    }

    pub(crate) fn with_protected_metadata(mut self, state: ProtectedMetadataState) -> Self {
        self.protected_metadata = state;
        self
    }

    fn apply_headers(&self, mut builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        for (name, value) in &self.headers {
            builder = builder.header(name, value);
        }
        builder
    }
}

/// The transport error of a request the host egress profile did not admit.
fn egress_error(error: HttpEgressError) -> SseTransportError<reqwest::Error> {
    SseTransportError::Io(std::io::Error::other(format!(
        "MCP request not admitted by the host egress profile: {error}"
    )))
}

impl From<reqwest::Error> for SseTransportError<reqwest::Error> {
    fn from(e: reqwest::Error) -> Self {
        SseTransportError::Client(e)
    }
}

impl SseClient for ReqwestSseClient {
    type Error = reqwest::Error;

    fn protected_metadata(&self) -> ProtectedMetadataState {
        self.protected_metadata.clone()
    }

    async fn post_message(
        &self,
        uri: Uri,
        mut message: ClientJsonRpcMessage,
        auth_token: Option<String>,
    ) -> Result<(), SseTransportError<Self::Error>> {
        // The actual URI, the server-selected message endpoint included, is
        // admitted before anything is prepared; a refused tools/call is
        // affirmatively unsent.
        let dispatch = request_dispatch(&message);
        let target = uri.to_string();
        if let Err(error) = self.egress.admit(&target) {
            if let Some(dispatch) = &dispatch {
                dispatch.record(RequestDisposition::RefusedEgress(error));
            }
            return Err(egress_error(error));
        }
        let protected = has_protected_metadata(&message);
        let client = if protected {
            self.protected_client(dispatch.as_ref())?
        } else {
            self.client(dispatch.as_ref())?
        };
        let bytes = serialize_bounded_message(&mut message)?;
        let mut request_builder = client
            .post(target.as_str())
            .header(CONTENT_TYPE, JSON_MIME_TYPE)
            .body(bytes);
        request_builder = self.apply_headers(request_builder);
        if let Some(auth_header) = auth_token {
            request_builder = request_builder.bearer_auth(auth_header);
        }
        let response = match request_builder.send().await {
            Ok(response) => response,
            Err(error) => {
                // The clients' own resolver refused the destination: nothing
                // was connected for this request.
                if let Some(refusal) = self.egress.observe_send_error(&error)
                    && let Some(dispatch) = &dispatch
                {
                    dispatch.record(RequestDisposition::RefusedEgress(HttpEgressError::Refused(
                        refusal,
                    )));
                }
                return Err(error.into());
            }
        };
        // Every unfollowed redirect, protected or not, is refused here.
        refuse_redirect(response.status())?;
        response
            .error_for_status()
            .map_err(SseTransportError::from)
            .map(drop)
    }

    async fn get_stream(
        &self,
        uri: Uri,
        last_event_id: Option<String>,
        auth_token: Option<String>,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, SseTransportError<Self::Error>> {
        let target = uri.to_string();
        self.egress.admit(&target).map_err(egress_error)?;
        let mut request_builder = self
            .client(None)?
            .get(target.as_str())
            .header(ACCEPT, EVENT_STREAM_MIME_TYPE);
        request_builder = self.apply_headers(request_builder);
        if let Some(auth_header) = auth_token {
            request_builder = request_builder.bearer_auth(auth_header);
        }
        if let Some(last_event_id) = last_event_id {
            request_builder = request_builder.header(HEADER_LAST_EVENT_ID, last_event_id);
        }
        let response = request_builder.send().await.map_err(|error| {
            self.egress.observe_send_error(&error);
            SseTransportError::from(error)
        })?;
        refuse_redirect(response.status())?;
        let response = response.error_for_status()?;
        match response.headers().get(reqwest::header::CONTENT_TYPE) {
            Some(ct) => {
                if !ct.as_bytes().starts_with(EVENT_STREAM_MIME_TYPE.as_bytes()) {
                    return Err(SseTransportError::UnexpectedContentType(Some(
                        String::from_utf8_lossy(ct.as_bytes()).to_string(),
                    )));
                }
            }
            None => {
                return Err(SseTransportError::UnexpectedContentType(None));
            }
        }
        let event_stream = protected_sse_stream(response, self.protected_metadata.clone(), true);
        Ok(event_stream)
    }
}
