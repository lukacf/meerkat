//! The HTTP door's refusal of a request whose body uses an object key the
//! JSON layer reserves for itself.
//!
//! One layer in front of every route reads a JSON body once, as its sender
//! wrote it, and walks it for a key that begins with
//! `$serde_json::private::` before any handler parses it
//! ([`meerkat_core::ReservedJsonKey`]). Such a request is answered `400`,
//! whatever the route and wherever the key stands, and nothing of it
//! reaches a handler. It is the same refusal the stdio gateway gives a
//! line, and the reason is the same: a value with such a key is kept by a
//! store and is not read back as it was written.
//!
//! The layer is applied where a listener starts to serve
//! ([`refusing_reserved_json_keys`]), so a new group of routes cannot be
//! served without it. It therefore runs in front of the routes' own checks,
//! the host check of an open Console included: a request those checks
//! would have refused unread is read up to the limit and walked first, and
//! nothing of it is stored.
//!
//! Only a body with a JSON content type is read: the handlers' extractor
//! takes no other as JSON. An upload is neither buffered nor walked here;
//! the JSON part of a multipart request is walked by its handler before it
//! is parsed.

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use meerkat::surface::{RefusedJsonRpcLine, RefusedJsonRpcLineKind};
use serde_json::{Value, json};

/// The most a JSON body may hold for a handler to take it: the limit the
/// handlers' extractor applies (the library's default; no JSON route sets
/// another). A longer body is passed on as far as it was read, unwalked: no
/// handler takes it, and its route answers it as too large, as before.
pub(crate) const JSON_BODY_LIMIT: usize = 2 * 1024 * 1024;

/// `app`, refusing every request whose JSON body uses a reserved key before
/// a route of `app` runs.
pub fn refusing_reserved_json_keys(app: Router) -> Router {
    app.layer(axum::middleware::from_fn(refuse_reserved_json_keys))
}

async fn refuse_reserved_json_keys(request: Request, next: Next) -> Response {
    if !carries_json(request.headers()) {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let mut stream = body.into_data_stream();
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return console_error("invalid_request_body", "the request body could not be read");
        };
        bytes.extend_from_slice(&chunk);
        if bytes.len() > JSON_BODY_LIMIT {
            return next
                .run(Request::from_parts(parts, Body::from(bytes)))
                .await;
        }
    }
    if let Some(found) = meerkat_core::ReservedJsonKey::in_request_bytes(&bytes) {
        return refused_body_answer(&bytes, found);
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

/// Whether the request declares a JSON body, as the handlers' extractor
/// reads the declaration: `application/json`, or an `application` type
/// with a `+json` suffix.
fn carries_json(headers: &HeaderMap) -> bool {
    let Some(content_type) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    essence == "application/json"
        || (essence.starts_with("application/") && essence.ends_with("+json"))
}

/// The answer to a refused body: `400`. A body that reads as a JSON-RPC
/// request with an id is answered as one, under that id; any other body is
/// answered with the Console's error body.
fn refused_body_answer(bytes: &[u8], found: meerkat_core::ReservedJsonKey) -> Response {
    let refused = std::str::from_utf8(bytes)
        .ok()
        .and_then(RefusedJsonRpcLine::of);
    match refused {
        Some(refused) if refused.kind() == RefusedJsonRpcLineKind::Request => {
            (StatusCode::BAD_REQUEST, Json(json_rpc_refusal(&refused))).into_response()
        }
        _ => console_error(
            "reserved_json_key",
            &format!("the request body uses {found}; the request was not taken"),
        ),
    }
}

/// The JSON-RPC error that answers a refused JSON-RPC message: under the
/// message's own id when it is a request, and with a null id when it is
/// not one or its id cannot be read.
pub(crate) fn json_rpc_refusal(refused: &RefusedJsonRpcLine) -> Value {
    refused.answer().unwrap_or_else(|| {
        json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32600, "message": refused.message() }
        })
    })
}

fn console_error(error: &str, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json::<Value>(json!({ "error": error, "message": message })),
    )
        .into_response()
}
