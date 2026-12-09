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
