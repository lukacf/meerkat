//! Shared HTTP client helpers.

use crate::error::LlmError;
#[cfg(not(target_arch = "wasm32"))]
use std::net::IpAddr;

/// A credential header value, marked sensitive: one a dynamic authorizer
/// supplies (an `Authorization` bearer, a session token) or a static API key
/// (an `Authorization` bearer, `x-api-key`, `api-key`). These values are
/// secrets, so the HTTP stack keeps them out of `Debug` output and out of
/// HTTP/2 header compression tables. A value that is not a valid header value
/// fails as `authentication_failed`, before any request is sent.
pub fn sensitive_header_value(value: &str) -> Result<reqwest::header::HeaderValue, LlmError> {
    let mut value = reqwest::header::HeaderValue::from_str(value).map_err(|_| {
        LlmError::AuthenticationFailed {
            message: "a credential header value is not a valid HTTP header value".to_string(),
        }
    })?;
    value.set_sensitive(true);
    Ok(value)
}

/// Execute the already-built immutable request at its actual HTTP boundary.
/// Auth/header awaits belong before this call. Entry failure prevents sending;
/// outcome failure appends one safe diagnostic and preserves the exact result.
/// The caller must forward diagnostics before handling the returned error, so
/// a transport failure cannot hide a failed audit observation. This local
/// output vector is not an audit journal, authority source, or retry state.
pub async fn execute_with_authorization(
    client: &reqwest::Client,
    request: reqwest::Request,
    check: Option<&meerkat_core::authorization::PreparedOperationCheck>,
    diagnostics: &mut Vec<crate::LlmEvent>,
    map_error: impl FnOnce(reqwest::Error) -> LlmError,
) -> Result<reqwest::Response, LlmError> {
    execute_with_authorization_counted(client, request, check, diagnostics, None, map_error).await
}

/// As [`execute_with_authorization`], with an optional run-local count of
/// actual inference dispatch attempts. Neither entry observation nor the HTTP
/// response is the counting boundary: a refused final check sends nothing,
/// and a dropped transport future can already have sent the request.
pub async fn execute_with_authorization_counted(
    client: &reqwest::Client,
    request: reqwest::Request,
    check: Option<&meerkat_core::authorization::PreparedOperationCheck>,
    diagnostics: &mut Vec<crate::LlmEvent>,
    counter: Option<&meerkat_core::ModelRequestCounter>,
    map_error: impl FnOnce(reqwest::Error) -> LlmError,
) -> Result<reqwest::Response, LlmError> {
    use meerkat_core::authorization::{OperationObservationPhase, OperationObservedOutcome};
    let current = check
        .map(|check| check.current())
        .transpose()
        .map_err(LlmError::from_operation_authorization)?;
    // A model request carries no operation review: its current decision may
    // enter only at R1, before any entry observation or send.
    let unreviewed = |check: &meerkat_core::authorization::PreparedOperationCheck| {
        check
            .require_unreviewed_entry()
            .map_err(|refusal| LlmError::OperationReviewRefused { refusal })
    };
    if let Some(check) = &current {
        unreviewed(check)?;
        check
            .observe_entry(meerkat_core::OperationEntryBoundary::ModelRequest)
            .map_err(LlmError::from_operation_observation)?;
    }
    // Observation staging can synchronize with its owner. Recheck after it,
    // while retaining the exact refreshed decision for this physical send.
    let current = current
        .as_ref()
        .map(|check| check.current())
        .transpose()
        .map_err(LlmError::from_operation_authorization)?;
    if let Some(check) = &current {
        unreviewed(check)?;
    }
    #[cfg(not(target_arch = "wasm32"))]
    let dispatch = counter.map(|counter| {
        counter.begin_dispatch(
            current
                .as_ref()
                .map(|check| check.binding().facts().operation_id.clone()),
        )
    });
    #[cfg(target_arch = "wasm32")]
    if let Some(counter) = counter {
        counter.mark_unobserved();
    }
    let result = client.execute(request).await;
    if let Some(check) = current {
        let outcome = match &result {
            Ok(response) => OperationObservedOutcome::HttpResponse {
                status: response.status().as_u16(),
            },
            Err(_) => OperationObservedOutcome::TransportError,
        };
        if check.observe_outcome(outcome).is_err() {
            diagnostics.push(crate::LlmEvent::OperationObservationFailed {
                operation_id: check.binding().facts().operation_id.clone(),
                phase: OperationObservationPhase::Outcome,
            });
        }
    }
    let response = result.map_err(map_error)?;
    #[cfg(not(target_arch = "wasm32"))]
    let response = {
        let mut response = response;
        if let Some(dispatch) = dispatch {
            response.extensions_mut().insert(dispatch);
        }
        response
    };
    Ok(response)
}

/// The handle attached to this exact native HTTP response at dispatch. A
/// provider must obtain it from the response whose body it actually parses,
/// after any refresh or replay. There is no corresponding browser witness.
pub fn response_model_request_dispatch(
    response: &reqwest::Response,
) -> Option<meerkat_core::ModelRequestDispatch> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        response
            .extensions()
            .get::<meerkat_core::ModelRequestDispatch>()
            .cloned()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = response;
        None
    }
}

/// Validate configured text-route syntax before projecting nonsecret target
/// facts. Query parameters are added only by the concrete provider owner.
/// This supplies no permission and never rewrites the configured URL.
pub fn validate_authorization_base_url(base_url: &str) -> Result<(), LlmError> {
    let refused = || {
        LlmError::operation_refused(
            meerkat_core::authorization::OperationRefusalKind::MalformedFacts,
        )
    };
    let url = reqwest::Url::parse(base_url).map_err(|_| refused())?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(refused());
    }
    Ok(())
}

/// Build the transport used for checked provider requests. It shares the
/// ordinary client's no-resend policy; explicit retries re-enter the check.
#[cfg(not(target_arch = "wasm32"))]
pub fn build_checked_http_client_for_base_url(
    builder: reqwest::ClientBuilder,
    base_url: &str,
) -> Result<reqwest::Client, LlmError> {
    build_http_client_for_base_url(builder, base_url)
}

/// Build a provider HTTP client for `base_url`.
///
/// Native clients neither follow redirects (same-origin included) nor let
/// reqwest retry a request. A 3xx or a retryable failure is returned to the
/// caller, so an explicit retry must pass through the provider send path
/// again. On wasm32 the browser owns the transport.
#[allow(dead_code)]
pub fn build_http_client_for_base_url(
    builder: reqwest::ClientBuilder,
    base_url: &str,
) -> Result<reqwest::Client, LlmError> {
    #[cfg(not(target_arch = "wasm32"))]
    let builder = builder
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never());
    // no_proxy is not available on wasm32 (browser handles proxies)
    #[cfg(not(target_arch = "wasm32"))]
    let builder = {
        let disable_proxy = cfg!(test) || is_loopback_base_url(base_url);
        if disable_proxy {
            builder.no_proxy()
        } else {
            builder
        }
    };
    #[cfg(target_arch = "wasm32")]
    let _ = base_url; // suppress unused warning

    builder.build().map_err(|e| LlmError::Unknown {
        message: format!("Failed to build HTTP client: {e}"),
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
fn is_loopback_base_url(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let normalized_host = host.trim_matches(&['[', ']'][..]);
    normalized_host.eq_ignore_ascii_case("localhost")
        || normalized_host
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::{is_loopback_base_url, validate_authorization_base_url};

    #[test]
    fn authorization_base_refuses_opaque_query_fragment_and_credentials() {
        for url in [
            "https://user:synthetic@example.invalid/api",
            "https://example.invalid/api?token=synthetic",
            "https://example.invalid/api?",
            "https://example.invalid/api#fragment",
            "file:///tmp/not-a-model",
        ] {
            assert!(matches!(
                validate_authorization_base_url(url),
                Err(crate::LlmError::OperationRefused { .. })
            ));
        }
        assert!(validate_authorization_base_url("https://example.invalid/declared/api").is_ok());
    }

    #[test]
    fn test_is_loopback_base_url_localhost() {
        assert!(is_loopback_base_url("http://localhost:8080"));
    }

    #[test]
    fn test_is_loopback_base_url_ipv4() {
        assert!(is_loopback_base_url("http://127.0.0.1:8080"));
    }

    #[test]
    fn test_is_loopback_base_url_ipv6() {
        assert!(is_loopback_base_url("http://[::1]:8080"));
    }

    #[test]
    fn test_is_loopback_base_url_non_loopback() {
        assert!(!is_loopback_base_url("https://api.openai.com"));
    }

    /// Return the connection only after a complete request head has arrived.
    #[cfg(not(target_arch = "wasm32"))]
    async fn accept_request(listener: &tokio::net::TcpListener) -> tokio::net::TcpStream {
        use tokio::io::AsyncReadExt;
        let (mut socket, _) = listener.accept().await.expect("accept request");
        let mut head = Vec::new();
        let mut buf = [0u8; 1024];
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = socket.read(&mut buf).await.expect("read request head");
            assert_ne!(n, 0, "peer closed before the request head arrived");
            head.extend_from_slice(&buf[..n]);
        }
        socket
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn ordinary_provider_client_leaves_resends_to_the_caller() {
        use reqwest::StatusCode;
        use std::cell::Cell;
        use tokio::io::AsyncWriteExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!(
            "http://{}/v1/messages",
            listener.local_addr().expect("addr")
        );
        // Make a transport retry deterministic, without depending on a particular
        // HTTP version or manufacturing a protocol-level failure.
        let retry = reqwest::retry::for_host("127.0.0.1")
            .no_budget()
            .max_retries_per_request(1)
            .classify_fn(|exchange| match exchange.status() {
                Some(StatusCode::SERVICE_UNAVAILABLE) => exchange.retryable(),
                _ => exchange.success(),
            });
        let builder = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .retry(retry);
        let client = super::build_http_client_for_base_url(builder, &url).expect("client");
        let received = Cell::new(0);
        let serve = async {
            for status in ["503 Service Unavailable", "200 OK"] {
                let mut socket = accept_request(&listener).await;
                received.set(received.get() + 1);
                let response =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                socket
                    .write_all(response.as_bytes())
                    .await
                    .expect("respond");
            }
        };
        let call = async {
            let post = || client.post(&url).body("{}").send();
            let first = post().await.expect("first response");
            assert_eq!(received.get(), 1, "one model call was transparently resent");
            assert_eq!(first.status(), StatusCode::SERVICE_UNAVAILABLE);
            let second = post().await.expect("explicit retry");
            assert_eq!(received.get(), 2);
            assert_eq!(second.status(), StatusCode::OK);
        };
        tokio::join!(serve, call);
    }

    /// Every provider client builds its HTTP client here, so a redirect from
    /// the configured endpoint to another host is never followed: the 3xx
    /// comes back to the provider instead of a request to the other host.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn provider_http_client_does_not_follow_a_cross_host_redirect() {
        let target = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind target");
        let target_addr = target.local_addr().expect("target addr");
        let origin = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind origin");
        let origin_addr = origin.local_addr().expect("origin addr");
        let origin_server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let mut socket = accept_request(&origin).await;
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/v1/messages\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("redirect");
        });
        let reached_target = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reached = std::sync::Arc::clone(&reached_target);
        let target_server = tokio::spawn(async move {
            if target.accept().await.is_ok() {
                reached.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });

        let base_url = format!("http://{origin_addr}");
        let client = super::build_http_client_for_base_url(reqwest::Client::builder(), &base_url)
            .expect("client");
        let response = client
            .post(format!("{base_url}/v1/messages"))
            .header("x-api-key", "sk-redirect-probe")
            .body("{}")
            .send()
            .await;
        // A followed redirect only completes `send` after the target accepted
        // the follow-up connection, so the flag is settled here.
        let followed = reached_target.load(std::sync::atomic::Ordering::SeqCst);
        origin_server.await.expect("origin served");
        target_server.abort();
        assert!(
            !followed,
            "the provider HTTP client followed a redirect to another host"
        );
        let response = response.expect("the configured endpoint answers");
        assert_eq!(response.status().as_u16(), 302);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod review_entry_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use meerkat_core::authorization::{
        OperationObservation, OperationObservationError, PreparedOperationCheck,
    };
    use meerkat_core::{
        AuthorizationOperation, MemorySearchScope, OperationAuthorizationError,
        OperationAuthorizationFacts, OperationExecutionScope, OperationId, OperationReviewRefusal,
        OperationReviewTier, PreparedAuthorizationBinding, PreparedOperationAuthorization,
        ReviewUnavailableKind, ReviewUnsatisfiedKind, SessionId, SourceAuthorizationFacts,
        SourceAuthorizationTarget, SourceAuthorizationUse, WorkAuthorization,
        WorkAuthorizationContext,
    };

    use crate::LlmError;

    struct Tiered {
        tier: OperationReviewTier,
        entries: Arc<AtomicUsize>,
    }

    impl PreparedOperationAuthorization for Tiered {
        fn review_tier(&self) -> OperationReviewTier {
            self.tier
        }

        fn check_current(
            &self,
            _: &PreparedAuthorizationBinding,
        ) -> Result<(), OperationAuthorizationError> {
            Ok(())
        }

        fn observe(
            &self,
            _: &PreparedAuthorizationBinding,
            observation: OperationObservation,
        ) -> Result<(), OperationObservationError> {
            // The transport names its own boundary.
            if matches!(
                observation,
                OperationObservation::Entry(meerkat_core::OperationEntryBoundary::ModelRequest)
            ) {
                self.entries.fetch_add(1, Ordering::AcqRel);
            }
            Ok(())
        }

        fn spend_at_entry(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
            Ok(())
        }
    }

    struct Owner(OperationReviewTier, Arc<AtomicUsize>);

    impl WorkAuthorization for Owner {
        fn prepare(
            &self,
            _: &PreparedAuthorizationBinding,
        ) -> Result<Arc<dyn PreparedOperationAuthorization>, OperationAuthorizationError> {
            Ok(Arc::new(Tiered {
                tier: self.0,
                entries: Arc::clone(&self.1),
            }))
        }
    }

    fn check(tier: OperationReviewTier, entries: &Arc<AtomicUsize>) -> PreparedOperationCheck {
        PreparedOperationCheck::prepare(
            WorkAuthorizationContext::new(
                Arc::new(Owner(tier, Arc::clone(entries))),
                OperationExecutionScope::Domain,
            ),
            PreparedAuthorizationBinding::new(OperationAuthorizationFacts {
                operation_id: OperationId::new(),
                execution_scope: OperationExecutionScope::Domain,
                run_id: None,
                context_revision: None,
                operation: AuthorizationOperation::Source(SourceAuthorizationFacts {
                    target: SourceAuthorizationTarget::Memory(MemorySearchScope::for_session(
                        SessionId::new(),
                    )),
                    usage: SourceAuthorizationUse::Read,
                }),
            }),
        )
        .unwrap()
    }

    /// A loopback provider that counts every accepted connection and drops
    /// it, so an entered request fails at the transport after arriving.
    async fn counting_provider() -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&accepted);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                counter.fetch_add(1, Ordering::AcqRel);
                drop(socket);
            }
        });
        (format!("http://127.0.0.1:{port}/"), accepted)
    }

    #[tokio::test]
    async fn model_entry_refuses_required_review_before_observation_or_send() {
        let client = reqwest::Client::new();
        for (tier, expected) in [
            (OperationReviewTier::R1, None),
            (
                OperationReviewTier::R2,
                Some(OperationReviewRefusal::Unavailable {
                    kind: ReviewUnavailableKind::UnsupportedEntry,
                }),
            ),
            (
                OperationReviewTier::R3,
                Some(OperationReviewRefusal::Unsatisfied {
                    kind: ReviewUnsatisfiedKind::HumanConsentRequired,
                }),
            ),
        ] {
            let entries = Arc::new(AtomicUsize::new(0));
            let check = check(tier, &entries);
            let (endpoint, accepted) = counting_provider().await;
            let request = client.get(endpoint).build().unwrap();
            let sent = Arc::new(AtomicUsize::new(0));
            let counter = meerkat_core::ModelRequestCounter::default();
            let mut diagnostics = Vec::new();
            let result = super::execute_with_authorization_counted(
                &client,
                request,
                Some(&check),
                &mut diagnostics,
                Some(&counter),
                |_| {
                    sent.fetch_add(1, Ordering::AcqRel);
                    LlmError::ConnectionReset
                },
            )
            .await;
            assert_eq!(counter.count(), Some(u64::from(expected.is_none())));
            let rows = counter.observed_requests();
            if expected.is_none() {
                assert_eq!(
                    rows[0].authorization_operation_id.as_ref(),
                    Some(&check.binding().facts().operation_id)
                );
                assert_eq!(rows[0].reported_usage, None);
            } else {
                assert!(
                    rows.is_empty(),
                    "a checked but refused operation is not a dispatch"
                );
            }
            match expected {
                // Positive control: R1 enters and reaches the transport.
                None => {
                    assert!(matches!(result, Err(LlmError::ConnectionReset)));
                    assert_eq!(entries.load(Ordering::Acquire), 1);
                    assert_eq!(sent.load(Ordering::Acquire), 1);
                    assert!(accepted.load(Ordering::Acquire) >= 1, "the request arrived");
                }
                Some(refusal) => {
                    assert!(
                        matches!(&result, Err(LlmError::OperationReviewRefused { refusal: actual }) if *actual == refusal),
                        "{tier:?}"
                    );
                    let error = result.unwrap_err();
                    assert!(!error.is_retryable());
                    assert_eq!(entries.load(Ordering::Acquire), 0);
                    assert_eq!(sent.load(Ordering::Acquire), 0);
                    tokio::task::yield_now().await;
                    assert_eq!(
                        accepted.load(Ordering::Acquire),
                        0,
                        "zero provider requests"
                    );
                }
            }
            assert!(diagnostics.is_empty());
        }
    }

    #[tokio::test]
    async fn counted_transport_dropped_http_request_stays_counted_without_a_response() {
        use std::time::Duration;
        use tokio::io::AsyncReadExt as _;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/inference", listener.local_addr().unwrap());
        let client = super::build_http_client_for_base_url(reqwest::Client::builder(), &endpoint)
            .expect("loopback client");
        let request = client.post(endpoint).body("{}").build().unwrap();
        let counter = meerkat_core::ModelRequestCounter::default();
        let mut diagnostics = Vec::new();
        {
            let send = super::execute_with_authorization_counted(
                &client,
                request,
                None,
                &mut diagnostics,
                Some(&counter),
                |_| LlmError::ConnectionReset,
            );
            tokio::pin!(send);
            assert_eq!(
                counter.count(),
                Some(0),
                "an unpolled request sends nothing"
            );
            let receive = async {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut byte = [0];
                socket.read_exact(&mut byte).await.unwrap();
                socket
            };
            let _socket = tokio::select! {
                result = &mut send => panic!("request finished without a response: {result:?}"),
                arrived = tokio::time::timeout(Duration::from_secs(5), receive) => arrived.expect("request arrived"),
            };
            assert_eq!(counter.count(), Some(1), "the pending send already entered");
        }
        assert_eq!(counter.count(), Some(1), "dropping the send cannot undo it");
    }

    /// The model-request review refusal keeps its type through the agent
    /// error and stays in the authority-unavailable class (never a
    /// permission refusal). This pins the conversion only; it does not prove
    /// agent continuation.
    #[test]
    fn review_refusal_keeps_its_type_in_the_authority_unavailable_class() {
        let refusal = OperationReviewRefusal::Unsatisfied {
            kind: ReviewUnsatisfiedKind::HumanConsentRequired,
        };
        let error = LlmError::OperationReviewRefused { refusal };
        assert!(!error.is_retryable());
        let agent = error.into_agent_error("fixture");
        assert_eq!(agent.operation_review_refusal(), Some(refusal));
        assert!(agent.operation_authorization_unavailable());
        assert!(
            agent.operation_refusal().is_none(),
            "not a permission refusal"
        );
    }
}
