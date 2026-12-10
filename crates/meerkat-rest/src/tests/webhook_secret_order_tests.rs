//! The webhook secret is checked before a webhook's body is read.
//!
//! The two webhook routes take a JSON body. Where a secret is configured, a
//! request without it is refused as unauthorized whatever its body holds, and
//! the body is not parsed: the request never reaches its handler, which runs
//! only after its body was read. Where no secret is configured the routes
//! read the body as they always did. The secret is asked of a `POST` alone:
//! a request by another method is answered as a method the route does not
//! take, as it is without a secret.
//!
//! The rows drive the router in process. Every row keeps its realm state
//! under its own temporary directory.

use super::*;
use axum::body::Body;
use axum::http::{Request, header};
use tower::ServiceExt as _;

const SECRET: &str = "webhook-order-secret";
/// A well-formed session id that no realm of these rows holds.
const SESSION: &str = "01890a5d-ac96-774b-bcce-b302099a8057";
/// A body that is no JSON at all.
const NOT_JSON: &str = "{ this is not json";
/// A body the external-events route reads.
const EXTERNAL_EVENT: &str = r#"{"kind":"generic_json","event_type":"check","payload":{"a":1}}"#;

fn external_events() -> String {
    format!("/sessions/{SESSION}/external-events")
}

fn peer_response_terminal() -> String {
    format!("/sessions/{SESSION}/peer-response-terminal")
}

async fn app(temp: &TempDir, auth: webhook::WebhookAuth) -> Router {
    let mut state = load_rest_state_with_capacity(temp, 4).await;
    state.webhook_auth = auth;
    router(state)
}

fn secret_required() -> webhook::WebhookAuth {
    webhook::WebhookAuth::SharedSecret {
        secret: SECRET.to_string(),
    }
}

/// A webhook `POST` named `probe`, with `secret` in its header when given.
fn post(path: &str, probe: &str, secret: Option<&str>, body: &'static str) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header(webhook_handler_probe::HEADER, probe);
    if let Some(secret) = secret {
        request = request.header("x-webhook-secret", secret);
    }
    request.body(Body::from(body)).unwrap()
}

#[tokio::test]
async fn a_webhook_without_the_secret_is_refused_before_its_body_is_parsed() {
    let temp = TempDir::new().unwrap();
    let app = app(&temp, secret_required()).await;

    // Read first, a body that is no JSON would be answered as a bad request.
    for (index, path) in [external_events(), peer_response_terminal()]
        .iter()
        .enumerate()
    {
        for (secret, case) in [(None, "missing"), (Some("another-secret"), "wrong")] {
            let probe = format!("order-not-json-{index}-{case}");
            let response = app
                .clone()
                .oneshot(post(path, &probe, secret, NOT_JSON))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{path} with a {case} secret: the secret is asked for before the body is read"
            );
            assert!(
                !webhook_handler_probe::reached_handler(&probe),
                "{path} with a {case} secret: the request does not reach its handler"
            );
        }
    }

    // A body the route reads is refused as well, and its handler never runs:
    // nothing parsed it.
    let probe = "order-well-formed-missing";
    let response = app
        .clone()
        .oneshot(post(&external_events(), probe, None, EXTERNAL_EVENT))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        !webhook_handler_probe::reached_handler(probe),
        "a request without the secret does not reach its handler, so its body is never parsed"
    );
}

#[tokio::test]
async fn a_webhook_with_the_secret_has_its_body_read() {
    let temp = TempDir::new().unwrap();
    let app = app(&temp, secret_required()).await;

    for (index, path) in [external_events(), peer_response_terminal()]
        .iter()
        .enumerate()
    {
        let probe = format!("with-secret-not-json-{index}");
        let response = app
            .clone()
            .oneshot(post(path, &probe, Some(SECRET), NOT_JSON))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{path}: with the secret, a body that is no JSON is a bad request"
        );
    }

    let probe = "with-secret-well-formed";
    let response = app
        .clone()
        .oneshot(post(
            &external_events(),
            probe,
            Some(SECRET),
            EXTERNAL_EVENT,
        ))
        .await
        .unwrap();
    assert_ne!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        webhook_handler_probe::reached_handler(probe),
        "with the secret, the request reaches its handler"
    );
}

#[tokio::test]
async fn without_a_configured_secret_the_body_is_read_as_before() {
    let temp = TempDir::new().unwrap();
    let app = app(&temp, webhook::WebhookAuth::None).await;

    for (index, path) in [external_events(), peer_response_terminal()]
        .iter()
        .enumerate()
    {
        let probe = format!("no-secret-configured-not-json-{index}");
        let response = app
            .clone()
            .oneshot(post(path, &probe, None, NOT_JSON))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{path}: with no secret configured, a body that is no JSON is a bad request"
        );
    }

    let probe = "no-secret-configured-well-formed";
    let response = app
        .clone()
        .oneshot(post(&external_events(), probe, None, EXTERNAL_EVENT))
        .await
        .unwrap();
    assert_ne!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        webhook_handler_probe::reached_handler(probe),
        "with no secret configured, the request reaches its handler"
    );
}

/// A request to a webhook route by a method other than `POST`, with no body.
fn by_another_method(method: &str, path: &str, secret: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(secret) = secret {
        request = request.header("x-webhook-secret", secret);
    }
    request.body(Body::empty()).unwrap()
}

/// The secret is asked of a webhook's `POST` alone. A request by another
/// method is answered as a method the route does not take, naming the one it
/// takes, whether a secret is configured and whether the request carries it.
#[tokio::test]
async fn another_method_on_a_webhook_route_is_answered_405_whatever_the_secret() {
    for (auth, configured) in [
        (secret_required(), "a secret configured"),
        (webhook::WebhookAuth::None, "no secret configured"),
    ] {
        let temp = TempDir::new().unwrap();
        let app = app(&temp, auth).await;
        for path in [external_events(), peer_response_terminal()] {
            for method in ["GET", "PUT", "DELETE", "OPTIONS", "HEAD"] {
                for (secret, case) in [
                    (None, "no secret"),
                    (Some("another-secret"), "a wrong secret"),
                    (Some(SECRET), "the secret"),
                ] {
                    let response = app
                        .clone()
                        .oneshot(by_another_method(method, &path, secret))
                        .await
                        .unwrap();
                    assert_eq!(
                        response.status(),
                        StatusCode::METHOD_NOT_ALLOWED,
                        "{method} {path} with {case}, {configured}: the route takes POST alone"
                    );
                    assert_eq!(
                        response
                            .headers()
                            .get(header::ALLOW)
                            .and_then(|allow| allow.to_str().ok()),
                        Some("POST"),
                        "{method} {path} with {case}, {configured}: the answer names the method"
                    );
                }
            }
        }
    }
}

/// A body the external-events route reads, in which an object uses a key
/// the JSON layer reserves for itself.
const EVENT_WITH_A_RESERVED_KEY: &str = r#"{"kind":"generic_json","event_type":"check","payload":{"a":1,"$serde_json::private::RawValue":"{}"}}"#;

/// A webhook `POST` like [`post`], whose body records whether anything asked
/// it for its bytes.
fn post_recording(
    path: &str,
    probe: &str,
    secret: Option<&str>,
    body: &'static str,
) -> (Request<Body>, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    let read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let recorded = std::sync::Arc::clone(&read);
    let bytes = futures::stream::once(async move {
        recorded.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok::<_, std::io::Error>(axum::body::Bytes::from_static(body.as_bytes()))
    });
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header(webhook_handler_probe::HEADER, probe);
    if let Some(secret) = secret {
        request = request.header("x-webhook-secret", secret);
    }
    (request.body(Body::from_stream(bytes)).unwrap(), read)
}

/// The secret is asked for before anything reads a webhook's body: the
/// handler's own parse, and the walk for a key the JSON layer reserves for
/// itself, which reads the body of every other request in front of its
/// route. Where a secret is configured, a `POST` without it is answered
/// `401` whatever keys its body uses, and nothing asked the body for its
/// bytes. With the secret, and where none is configured, a body with such a
/// key is read and refused as a bad request before its handler runs.
#[tokio::test]
async fn a_webhook_without_the_secret_is_refused_unread_whatever_keys_its_body_uses() {
    use std::sync::atomic::Ordering;

    let temp = TempDir::new().unwrap();
    let with_a_secret = app(&temp, secret_required()).await;

    for (index, path) in [external_events(), peer_response_terminal()]
        .iter()
        .enumerate()
    {
        for (secret, case) in [(None, "missing"), (Some("another-secret"), "wrong")] {
            for (body, holds) in [
                (EVENT_WITH_A_RESERVED_KEY, "reserved-key"),
                (EXTERNAL_EVENT, "no-reserved-key"),
            ] {
                let probe = format!("unread-{index}-{case}-{holds}");
                let (request, read) = post_recording(path, &probe, secret, body);
                let response = with_a_secret.clone().oneshot(request).await.unwrap();
                assert_eq!(
                    response.status(),
                    StatusCode::UNAUTHORIZED,
                    "{path} with a {case} secret and a body with {holds}: the secret is asked \
                     for first"
                );
                assert!(
                    !read.load(Ordering::SeqCst),
                    "{path} with a {case} secret and a body with {holds}: nothing reads the body"
                );
                assert!(
                    !webhook_handler_probe::reached_handler(&probe),
                    "{path} with a {case} secret and a body with {holds}: the request does not \
                     reach its handler"
                );
            }
        }
    }

    // With the secret, and where no secret is configured, the body is read
    // and one with such a key is refused before its handler runs.
    let other_temp = TempDir::new().unwrap();
    let without_a_secret = app(&other_temp, webhook::WebhookAuth::None).await;
    for (router, secret, configured) in [
        (&with_a_secret, Some(SECRET), "with-the-secret"),
        (&without_a_secret, None, "no-secret-configured"),
    ] {
        for (index, path) in [external_events(), peer_response_terminal()]
            .iter()
            .enumerate()
        {
            let probe = format!("read-{index}-{configured}");
            let (request, read) = post_recording(path, &probe, secret, EVENT_WITH_A_RESERVED_KEY);
            let response = router.clone().oneshot(request).await.unwrap();
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "{path}, {configured}: a body with such a key is a bad request"
            );
            assert!(
                read.load(Ordering::SeqCst),
                "{path}, {configured}: the body is read"
            );
            assert!(
                !webhook_handler_probe::reached_handler(&probe),
                "{path}, {configured}: the request does not reach its handler"
            );
            let answer = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let answer = String::from_utf8_lossy(&answer);
            assert!(
                answer.contains("a key that begins with `$serde_json::private::`"),
                "{path}, {configured}: the answer names the namespace: {answer}"
            );
        }
    }
}
