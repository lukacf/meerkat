//! The door's refusal of a request whose body uses an object key the JSON
//! layer reserves for itself.
//!
//! In front of every route's handler, the body of a request is read once,
//! as its sender wrote it, and walked for a key that begins with
//! `$serde_json::private::` before any handler parses it
//! ([`meerkat_core::ReservedJsonKey`]). Such a request is answered `400` in
//! the server's error envelope, whatever the route and wherever the key
//! stands, and nothing of it reaches a handler. Every free value a request
//! carries (an event's payload, an app context, an output schema, a tool
//! definition's schema, a schedule's payload, a flow's parameters) is
//! covered by this one walk.
//!
//! The walk is one layer over the router, and a layer of their own for the
//! two webhook routes, inside their secret check: a webhook request without
//! the configured secret is answered `401` and its body is not read.

use axum::body::Body;
use axum::extract::Request;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::StreamExt;

use crate::ApiError;

/// The most a request body may hold for a handler to take it: the limit the
/// handlers' extractors apply (the library's default; no route sets
/// another). A longer body is passed on as far as it was read, unwalked: no
/// handler takes it, and a route with a body answers it as before.
pub(crate) const REQUEST_BODY_LIMIT: usize = 2 * 1024 * 1024;

/// Refuse a request whose body uses a reserved JSON key, before its route's
/// handler runs.
pub(crate) async fn refuse_reserved_json_keys(request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let mut stream = body.into_data_stream();
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = match chunk {
            Ok(chunk) => chunk,
            Err(_) => {
                return ApiError::BadRequest("the request body could not be read".to_string())
                    .into_response();
            }
        };
        bytes.extend_from_slice(&chunk);
        if bytes.len() > REQUEST_BODY_LIMIT {
            return next
                .run(Request::from_parts(parts, Body::from(bytes)))
                .await;
        }
    }
    if let Some(found) = meerkat_core::ReservedJsonKey::in_request_bytes(&bytes) {
        return ApiError::BadRequest(format!(
            "the request body uses {found}; the request was not taken"
        ))
        .into_response();
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Router;
    use axum::body::Bytes;
    use axum::extract::DefaultBodyLimit;
    use axum::http::StatusCode;
    use axum::routing::post;
    use tower::ServiceExt as _;

    /// A limit a host sets over the router, above the walk's own.
    const RAISED_LIMIT: usize = 8 * 1024 * 1024;

    /// One route behind the walk that answers the body it was handed and
    /// counts that it ran. `limit` is the body limit a host sets over the
    /// router, where it sets one.
    fn echo(limit: Option<usize>) -> (Router, Arc<AtomicUsize>) {
        let handled = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&handled);
        let router = Router::new()
            .route(
                "/echo",
                post(move |body: Bytes| {
                    let counted = Arc::clone(&counted);
                    async move {
                        counted.fetch_add(1, Ordering::SeqCst);
                        body
                    }
                }),
            )
            .layer(axum::middleware::from_fn(refuse_reserved_json_keys));
        let router = match limit {
            Some(limit) => router.layer(DefaultBodyLimit::max(limit)),
            None => router,
        };
        (router, handled)
    }

    /// `text` as a request body: in one piece, or in pieces of 64 KiB as a
    /// connection hands a body over.
    fn body_of(text: &str, in_pieces: bool) -> Body {
        if !in_pieces {
            return Body::from(text.to_string());
        }
        let pieces: Vec<Result<Bytes, std::io::Error>> = text
            .as_bytes()
            .chunks(64 * 1024)
            .map(|piece| Ok(Bytes::copy_from_slice(piece)))
            .collect();
        Body::from_stream(futures::stream::iter(pieces))
    }

    async fn post_echo(router: &Router, body: Body) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method("POST")
            .uri("/echo")
            .header("content-type", "application/json")
            .body(body)
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let answer = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, answer.to_vec())
    }

    /// A text of about three times the walk's own limit.
    fn long_text() -> String {
        "x".repeat(3 * 1024 * 1024)
    }

    /// The start of an answer, for a failure's message.
    fn start_of(answer: &[u8]) -> String {
        String::from_utf8_lossy(&answer[..answer.len().min(200)]).into_owned()
    }

    /// A body longer than the walk buffers is passed on whole: where a host
    /// raises the limit over the router, its handler is handed the body
    /// byte for byte, in one piece or in many.
    #[tokio::test]
    async fn the_reserved_key_walk_passes_a_longer_clean_body_on_byte_for_byte() {
        let (router, handled) = echo(Some(RAISED_LIMIT));
        let body = format!(
            r#"{{"text":"{}","more":[1,2,{{"deep":"café ü"}}]}}"#,
            long_text()
        );
        for in_pieces in [false, true] {
            let (status, answer) = post_echo(&router, body_of(&body, in_pieces)).await;
            assert_eq!(
                status,
                StatusCode::OK,
                "in pieces: {in_pieces}: {}",
                start_of(&answer)
            );
            assert!(
                answer == body.as_bytes(),
                "in pieces: {in_pieces}: the handler is handed the body whole ({} of {} bytes)",
                answer.len(),
                body.len()
            );
        }
        assert_eq!(handled.load(Ordering::SeqCst), 2);
    }

    /// Under the default limit a longer body is its route's to answer, as
    /// before: too large, whether it holds a reserved key or not, in one
    /// piece or in many, and its handler does not run.
    #[tokio::test]
    async fn the_reserved_key_walk_leaves_a_body_over_the_default_limit_to_its_route() {
        let (router, handled) = echo(None);
        let clean = format!(r#"{{"text":"{}"}}"#, long_text());
        let with_key = format!(
            r#"{{"text":"{}","$serde_json::private::RawValue":"{{}}"}}"#,
            long_text()
        );
        for body in [&clean, &with_key] {
            for in_pieces in [false, true] {
                let (status, answer) = post_echo(&router, body_of(body, in_pieces)).await;
                assert_eq!(
                    status,
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "in pieces: {in_pieces}: {}",
                    start_of(&answer)
                );
            }
        }
        assert_eq!(handled.load(Ordering::SeqCst), 0);
    }

    /// Where a host raises the limit, a longer body is walked to its end as
    /// it passes: a reserved key anywhere in it, in front of the walk's own
    /// limit or behind it, ends the body, so its handler is never handed
    /// it. The answer names the namespace and holds nothing of the body.
    #[tokio::test]
    async fn the_reserved_key_walk_follows_a_longer_body_to_its_end() {
        let (router, handled) = echo(Some(RAISED_LIMIT));
        let padding = " ".repeat(3 * 1024 * 1024);
        let object = r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#;
        for (case, body) in [
            (
                "the key in front of the walk's limit, a long text behind it",
                format!(r#"{{"first":{object},"text":"{}"}}"#, long_text()),
            ),
            (
                "the key behind a long text",
                format!(r#"{{"text":"{}","last":{object}}}"#, long_text()),
            ),
            (
                "the key behind padding",
                format!(r#"{padding}{{"wrapped":[1,{object}]}}"#),
            ),
        ] {
            for in_pieces in [false, true] {
                let (status, answer) = post_echo(&router, body_of(&body, in_pieces)).await;
                let said = String::from_utf8_lossy(&answer).into_owned();
                assert_eq!(
                    status,
                    StatusCode::BAD_REQUEST,
                    "{case}, in pieces: {in_pieces}: {}",
                    start_of(&answer)
                );
                assert!(
                    said.contains("a key that begins with `$serde_json::private::`"),
                    "{case}, in pieces: {in_pieces}: the answer names the namespace: {}",
                    start_of(&answer)
                );
                assert!(
                    !said.contains("private-notes") && !said.contains("RawValue"),
                    "{case}, in pieces: {in_pieces}: the answer holds nothing of the body"
                );
            }
        }
        assert_eq!(
            handled.load(Ordering::SeqCst),
            0,
            "no handler is handed a body with a reserved key"
        );
    }
}
