//! Exercise the real credential management and MCP routes in Console
//! fixtures, including across unit test partitions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::http_console::console_token_lapse_tests::console_rpc_as;
use axum::{
    Router,
    http::{HeaderMap, StatusCode, header},
};
use serde_json::{Value, json};

pub(crate) const DOOR: &str = "/console/mcp";
pub(crate) const REVISION: &str = "2025-06-18";

/// One `POST` of `message` to `uri` as an MCP client sends it: the status,
/// the headers and the body (null for a body that is no JSON). The request
/// names `host`, or `localhost` when none is given: every client names the
/// host it addresses, and the protocol layer refuses a request that names
/// none.
pub(crate) async fn door_request(
    app: &Router,
    token: Option<&str>,
    uri: &str,
    host: Option<&str>,
    message: &Value,
) -> (StatusCode, HeaderMap, Value) {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::HOST, host.unwrap_or("localhost"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    if message["method"] != "initialize" {
        request = request.header("MCP-Protocol-Version", REVISION);
    }
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(axum::body::Body::from(message.to_string()))
                .expect("door request"),
        )
        .await
        .expect("door response");
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), 8 << 20)
        .await
        .expect("door body");
    (
        status,
        headers,
        serde_json::from_slice(&body).unwrap_or(Value::Null),
    )
}

/// One MCP request through the door as `token`: its answer.
pub(crate) async fn door_answer(
    app: &Router,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> Value {
    let (status, _, answer) = door_request(
        app,
        token,
        DOOR,
        None,
        &json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{method}: {answer}");
    answer
}

/// What the tool `name` answers `token` for `arguments`: the Console's
/// result, or the Console's error. Either way the answer carries the same
/// JSON twice: as structured content and as its one block of text.
pub(crate) async fn tool_answer(
    app: &Router,
    token: Option<&str>,
    name: &str,
    arguments: Value,
) -> Result<Value, Value> {
    let answer = door_answer(
        app,
        token,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
    .await;
    assert!(answer["error"].is_null(), "{name}: {answer}");
    let result = &answer["result"];
    let structured = &result["structuredContent"];
    let (tool, ..) = super::test_catalog()
        .find(|(tool, ..)| tool.name.as_ref() == name)
        .expect("discovered tool");
    let schema = tool.output_schema.as_deref().expect("tool output schema");
    let validator =
        jsonschema::Validator::new(&Value::Object(schema.clone())).expect("valid output schema");
    assert!(
        validator.is_valid(structured),
        "{name} did not match its output schema"
    );
    let blocks = result["content"]
        .as_array()
        .unwrap_or_else(|| panic!("{name} answers content: {answer}"));
    assert_eq!(blocks.len(), 1, "{name}: {answer}");
    assert_eq!(blocks[0]["type"], "text", "{name}: {answer}");
    let text: Value = serde_json::from_str(blocks[0]["text"].as_str().unwrap_or_default())
        .unwrap_or_else(|error| panic!("{name} answers JSON as text ({error}): {answer}"));
    assert_eq!(&text, structured, "{name}: {answer}");
    if result["isError"] == json!(true) {
        assert!(structured["result"].is_null(), "{name}: {answer}");
        Err(structured["error"].clone())
    } else {
        assert!(structured["error"].is_null(), "{name}: {answer}");
        Ok(structured["result"].clone())
    }
}

pub(crate) async fn manage_request(
    app: &Router,
    login: &str,
    scope: &str,
    mut body: Value,
    site: &str,
) -> (StatusCode, Value) {
    use tower::ServiceExt as _;
    body["expected_caller_scope"] = json!(scope);
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/console/mcp/token")
        .header(header::AUTHORIZATION, format!("Bearer {login}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-meerkat-console", "personal-mcp")
        .header("sec-fetch-site", site)
        .body(axum::body::Body::from(body.to_string()))
        .expect("personal token request");
    let response = app.clone().oneshot(req).await.expect("response");
    let status = response.status();
    if status == StatusCode::OK {
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

pub(crate) async fn management(app: &Router, login: &str, body: Value) -> (StatusCode, Value) {
    let who = console_rpc_as(app, Some(login), "meta/console/whoami", json!({})).await;
    let scope = who["result"]["caller_scope"]
        .as_str()
        .expect("signed-in caller");
    manage_request(app, login, scope, body, "same-origin").await
}

pub(crate) async fn create_personal(
    app: &Router,
    login: &str,
    permissions: &[&str],
    expiration: Value,
) -> Value {
    let (status, token) = management(app, login, json!({
        "action":"create", "name":"Test client", "permissions":permissions, "expiration":expiration,
    })).await;
    assert_eq!(status, StatusCode::OK);
    token
}
