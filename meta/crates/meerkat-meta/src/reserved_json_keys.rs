//! The HTTP door's refusal of a request whose body uses an object key the
//! JSON layer reserves for itself, or nests arrays and objects deeper than
//! a value is kept.
//!
//! One layer in front of every route walks a JSON body, as its sender wrote
//! it, before any handler parses it ([`meerkat_core::JsonEntryFault`]): for
//! a key that begins with `$serde_json::private::`, and for arrays and
//! objects nested deeper than [`meerkat_core::MAX_JSON_NESTING`], counted
//! from the body's own root. Such a request is refused, whatever the route
//! and wherever the key or the nesting stands, and nothing of it reaches a
//! handler. It is the same refusal the stdio gateway gives a line, and the
//! reason is the same: a value with such a key is kept by a store and is
//! not read back as it was written, and a value nested near the depth the
//! JSON layer reads is kept inside a document that cannot be read back.
//!
//! The layer is applied where a listener starts to serve
//! ([`refusing_reserved_json_keys`]), so a new group of routes cannot be
//! served without it. It therefore runs in front of the routes' own checks,
//! the host check of an open Console included: a request those checks
//! would have refused unread is read up to [`JSON_BODY_LIMIT`] and walked
//! first, and nothing of it is stored.
//!
//! A body within that limit is read whole and walked, and one with such a
//! fault is answered `400`. A longer body is passed on whole, as it was
//! read: under the default body limit its route answers it as too large and
//! reads no further. Where a host's own routes take a longer body, the rest
//! of the body is walked as the handler's reading asks for it, and a fault
//! anywhere in it ends the body with an error: the handler's reading of the
//! body fails and the handler does not run.
//!
//! Only a body with a JSON content type is read: the handlers' extractor
//! takes no other as JSON. An upload is neither buffered nor walked here;
//! the JSON part of a multipart request is walked by its handler before it
//! is parsed.

use std::fmt;

use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{BoxError, Json, Router};
use futures::{Stream, StreamExt};
use meerkat::surface::{RefusedJsonRpcLine, RefusedJsonRpcLineKind};
use meerkat_core::{JsonEntryFault, JsonEntryWalk};
use serde_json::{Value, json};

/// How much of a JSON body the walk buffers before any handler reads it:
/// the limit the handlers' extractor applies by default (no JSON route of
/// the gateways sets another). A body within it is refused or passed on as
/// a whole.
pub(crate) const JSON_BODY_LIMIT: usize = 2 * 1024 * 1024;

/// `app`, refusing every request whose JSON body uses a reserved key or
/// nests deeper than a value is kept, before a route of `app` is handed the
/// body.
pub fn refusing_reserved_json_keys(app: Router) -> Router {
    app.layer(axum::middleware::from_fn(refuse_reserved_json_keys))
}

/// A request body that is not taken for a reserved JSON key or for its
/// nesting. Its text is the refusal a caller reads.
#[derive(Debug)]
struct FaultInBody(JsonEntryFault);

impl fmt::Display for FaultInBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the request body uses {}; the request was not taken",
            self.0
        )
    }
}

impl std::error::Error for FaultInBody {}

async fn refuse_reserved_json_keys(request: Request, next: Next) -> Response {
    if !carries_json(request.headers()) {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let mut stream = body.into_data_stream();
    let mut head: Vec<u8> = Vec::new();
    while head.len() <= JSON_BODY_LIMIT {
        match stream.next().await {
            Some(Ok(piece)) => head.extend_from_slice(&piece),
            Some(Err(_)) => {
                return console_error("invalid_request_body", "the request body could not be read");
            }
            None => {
                // The whole body: walked before any handler parses it.
                if let Some(found) = JsonEntryFault::in_request_bytes(&head) {
                    return refused_body_answer(&head, found);
                }
                return next.run(Request::from_parts(parts, Body::from(head))).await;
            }
        }
    }
    // A longer body: passed on whole, and walked as it passes.
    let body = Body::from_stream(longer_body(Bytes::from(head), stream));
    next.run(Request::from_parts(parts, body)).await
}

/// Where the passing on of a longer body stands.
enum LongerBody {
    /// Nothing was passed on yet.
    Head { head: Bytes, rest: BodyDataStream },
    /// The part that was read went on. It is walked before anything more
    /// goes on; then the rest is, piece by piece.
    Rest {
        unwalked_head: Option<Bytes>,
        walk: JsonEntryWalk,
        rest: BodyDataStream,
    },
    /// The body ended, or was ended.
    Done,
}

/// A body longer than the walk buffers, passed on whole: the part that was
/// read, then the rest as its reader asks for it.
///
/// The part that was read goes first, unwalked. Under the default body
/// limit the route's reading stops at it and answers the body as too large,
/// as it did before; nothing more is read or walked. A reader that goes on
/// (a route that takes a longer body) is handed nothing further, and is not
/// told that the body ended, before the walk has read everything in front
/// of that place: a fault ends the body with an error in the place
/// of the piece that would follow. A handler whose extractor reads the
/// body to its end is therefore never handed a body with such a fault.
fn longer_body(
    head: Bytes,
    rest: BodyDataStream,
) -> impl Stream<Item = Result<Bytes, BoxError>> + Send {
    futures::stream::unfold(LongerBody::Head { head, rest }, |state| async move {
        match state {
            LongerBody::Head { head, rest } => Some((
                Ok(head.clone()),
                LongerBody::Rest {
                    unwalked_head: Some(head),
                    walk: JsonEntryWalk::new(),
                    rest,
                },
            )),
            LongerBody::Rest {
                unwalked_head,
                mut walk,
                mut rest,
            } => {
                if let Some(found) = unwalked_head.and_then(|head| walk.feed(&head)) {
                    return Some((Err(BoxError::from(FaultInBody(found))), LongerBody::Done));
                }
                match rest.next().await {
                    Some(Ok(piece)) => match walk.feed(&piece) {
                        Some(found) => {
                            Some((Err(BoxError::from(FaultInBody(found))), LongerBody::Done))
                        }
                        None => Some((
                            Ok(piece),
                            LongerBody::Rest {
                                unwalked_head: None,
                                walk,
                                rest,
                            },
                        )),
                    },
                    Some(Err(error)) => Some((Err(BoxError::from(error)), LongerBody::Done)),
                    None => None,
                }
            }
            LongerBody::Done => None,
        }
    })
}

/// Whether the request declares a JSON body, as the handlers' extractor
/// reads the declaration: the type is `application`, and the subtype is
/// `json`, or, cut at its last `+`, is `json` in front of the cut or behind
/// it (`application/json`, `application/vnd.api+json`, `application/json+x`).
/// A row holds this equal to the extractor over a list of content types.
/// For a declaration the extractor's own parser refuses as malformed, this
/// may still answer yes: such a body is walked and then refused by its
/// route.
pub(crate) fn carries_json(headers: &HeaderMap) -> bool {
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
        .trim_end()
        .to_ascii_lowercase();
    let Some(subtype) = essence.strip_prefix("application/") else {
        return false;
    };
    match subtype.rsplit_once('+') {
        Some((front, suffix)) => front == "json" || (!front.is_empty() && suffix == "json"),
        None => subtype == "json",
    }
}

/// The answer to a refused body: `400`. A body that reads as a JSON-RPC
/// request with an id is answered as one, under that id; any other body is
/// answered with the Console's error body, whose error names the fault.
fn refused_body_answer(bytes: &[u8], found: JsonEntryFault) -> Response {
    let refused = std::str::from_utf8(bytes)
        .ok()
        .and_then(RefusedJsonRpcLine::of);
    match refused {
        Some(refused) if refused.kind() == RefusedJsonRpcLineKind::Request => {
            (StatusCode::BAD_REQUEST, Json(json_rpc_refusal(&refused))).into_response()
        }
        _ => {
            let error = match found {
                JsonEntryFault::ReservedKey => "reserved_json_key",
                JsonEntryFault::NestedTooDeep => "json_nested_too_deep",
                _ => "invalid_request_body",
            };
            console_error(
                error,
                &format!("the request body uses {found}; the request was not taken"),
            )
        }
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
