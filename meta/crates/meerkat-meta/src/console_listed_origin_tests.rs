//! The Console's routes and the origins a launch lists
//! (`console_allowed_origins`): every shared route answers the preflight of a
//! listed origin, refuses a listed origin while access control is off, and
//! answers it, readable by its page, while access control is on. Every
//! other request is answered as a router that lists no origin answers it.
//! The experience document carries the gateways the host lists.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::json;
use tower::ServiceExt;

use super::console_human_admission_tests::{BOB, state};
use super::console_token_lapse_tests::{human_claims, now_seconds, token};
use super::*;
use crate::console_listed_gateways::{ConsoleAllowedOrigins, ConsoleListedGateways, ListedGateway};

/// The origin of another gateway's Console page, which the rows list.
const LISTED: &str = "https://console.example.com";
/// An origin no row lists.
const UNLISTED: &str = "https://other.example.com";
/// The host the rows' requests name.
const GATEWAY: &str = "gateway.example.com";

const LIVE_CALLBACK: &str = "/console/voice/transport-connected";

/// Every shared route of the Console's router, with the method it serves, in the
/// router's order. The list is the router's by a row of its own
/// (`the_rows_doors_are_the_routes_the_consoles_router_mounts_under_the_layer`).
/// The last is the MCP door's, which the router mounts where the launch
/// switched the door on: the rows' routers switch it on.
const DOORS: [(&str, &str); 17] = [
    ("GET", "/console/gating/stream"),
    ("GET", "/console/experience"),
    ("GET", "/console/modules"),
    ("GET", "/console/identities"),
    ("GET", "/console/timeline"),
    ("POST", "/console/mcp-apps/resolve"),
    ("POST", "/console/mcp-apps/read-resource"),
    ("POST", "/console/mcp-apps/call-tool"),
    ("GET", "/console/timeline/stream"),
    ("GET", "/console/identity/agent-a/stream"),
    ("POST", "/console/send"),
    ("POST", "/console/send/recover"),
    ("POST", "/console/rpc"),
    ("POST", "/console/rpc/multipart"),
    ("GET", "/blobs/blob-1"),
    ("POST", LIVE_CALLBACK),
    ("POST", "/console/mcp"),
];

// The source guard sees every mount, including those behind feature flags.
// Exercise the origin policy on exactly the routes present in this build.
fn mounted_doors() -> impl Iterator<Item = (&'static str, &'static str)> {
    DOORS
        .into_iter()
        .filter(|(_, path)| cfg!(feature = "openai-live") || *path != LIVE_CALLBACK)
}

/// An answer's status, its header lines in order of name, and its body.
type Answer = (StatusCode, Vec<(String, String)>, String);

/// A token of the Console human BOB, issued a minute ago.
fn bob() -> String {
    let mut claims = human_claims();
    claims["iat"] = json!(now_seconds() - 60);
    token(claims, Some(now_seconds() + 3600))
}

/// An access controller with access control on or off, BOB its
/// administrator.
fn access_control(enabled: bool) -> AccessController {
    AccessController::new(crate::access::AccessControlConfig {
        enabled,
        admins: vec![BOB.to_string()],
        ..crate::access::AccessControlConfig::default()
    })
    .expect("an access configuration that names an administrator")
}

/// The Console's router of a launch that lists `LISTED`, under `access`,
/// with the MCP door on.
fn listing_router(access: Option<&AccessController>) -> Router {
    console_json_router_with_state(ConsoleJsonState {
        access: access.cloned(),
        allowed_origins: ConsoleAllowedOrigins::parse([LISTED]).expect("a listed origin"),
        mcp_door: ConsoleMcpDoor::On,
        ..state()
    })
}

/// The Console's router of a launch that lists no origin, under `access`,
/// with the MCP door on.
fn plain_router(access: Option<&AccessController>) -> Router {
    console_json_router_with_state(ConsoleJsonState {
        access: access.cloned(),
        mcp_door: ConsoleMcpDoor::On,
        ..state()
    })
}

/// A request to the gateway, from `origin` and with `bearer` as its bearer
/// token when they are given.
fn request(
    method: &str,
    path: &str,
    origin: Option<&str>,
    bearer: Option<&str>,
) -> axum::http::request::Builder {
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, GATEWAY);
    if let Some(origin) = origin {
        request = request.header(header::ORIGIN, origin);
    }
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    request
}

/// `request` with no body.
fn bare(request: axum::http::request::Builder) -> axum::http::Request<axum::body::Body> {
    request.body(axum::body::Body::empty()).expect("a request")
}

/// `request` as a call of `method` on a JSON-RPC route.
fn rpc_call(
    request: axum::http::request::Builder,
    method: &str,
) -> axum::http::Request<axum::body::Body> {
    request
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({ "jsonrpc": "2.0", "id": "test", "method": method, "params": {} }).to_string(),
        ))
        .expect("a request")
}

/// `request` as a call of the MCP door's tool list, with the headers an MCP
/// client sends.
fn door_call(request: axum::http::request::Builder) -> axum::http::Request<axum::body::Body> {
    request
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-06-18")
        .body(axum::body::Body::from(
            json!({ "jsonrpc": "2.0", "id": "test", "method": "tools/list", "params": {} })
                .to_string(),
        ))
        .expect("a request")
}

/// The preflight a browser sends before `method` on `path` from `origin`.
fn preflight(method: &str, path: &str, origin: &str) -> axum::http::Request<axum::body::Body> {
    bare(
        request("OPTIONS", path, Some(origin), None)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, method),
    )
}

/// `router`'s answer to `request`. The deadline only bounds a broken run:
/// no row asks for a stream that stays open.
async fn answer(router: &Router, request: axum::http::Request<axum::body::Body>) -> Answer {
    let response = router.clone().oneshot(request).await.expect("an answer");
    let status = response.status();
    let mut headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
    headers.sort();
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        axum::body::to_bytes(response.into_body(), 1 << 20),
    )
    .await
    .expect("the answer's body ends")
    .expect("a body");
    (
        status,
        headers,
        String::from_utf8(body.to_vec()).expect("a text body"),
    )
}

/// `router`'s answer to a call of `meta/access/status` from `origin` with
/// `bearer` as its bearer token: a call its route serves with no runtime.
async fn status_call(router: &Router, origin: Option<&str>, bearer: &str) -> Answer {
    answer(
        router,
        rpc_call(
            request("POST", "/console/rpc", origin, Some(bearer)),
            "meta/access/status",
        ),
    )
    .await
}

/// The status and the JSON document `router` answers a read of `path` with
/// no `Origin`.
async fn document(router: &Router, path: &str, bearer: Option<&str>) -> (StatusCode, Value) {
    let (status, _, body) = answer(router, bare(request("GET", path, None, bearer))).await;
    let document = serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("{path}: a JSON document ({error}): {body}"));
    (status, document)
}

fn line(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// The headers that let the listed page read an answer: the origin by name,
/// never the wildcard, credentials allowed, and `Vary` naming `Origin`.
fn assert_readable_by_the_listed_page(headers: &[(String, String)], what: &str) {
    for readable in [
        line("access-control-allow-origin", LISTED),
        line("access-control-allow-credentials", "true"),
        line("vary", "Origin"),
    ] {
        assert!(
            headers.contains(&readable),
            "{what}: {readable:?}: {headers:?}"
        );
    }
    assert!(
        headers.iter().all(|(_, value)| value != "*"),
        "{what}: the wildcard is never sent: {headers:?}"
    );
}

/// The refusal a listed origin is answered while access control is off:
/// its three members and nothing else, readable by the listed page.
fn assert_remote_reach_refused(answer: &Answer, what: &str) {
    let (status, headers, body) = answer;
    let refusal: Value = serde_json::from_str(body)
        .unwrap_or_else(|error| panic!("{what}: a JSON refusal ({error}): {body}"));
    assert_eq!(
        (
            *status,
            refusal["error"].as_str(),
            refusal["reason"].as_str(),
            refusal["message"].is_string(),
            refusal.as_object().map(serde_json::Map::len),
        ),
        (
            StatusCode::FORBIDDEN,
            Some("remote_reach_refused"),
            Some("access_control_off"),
            true,
            Some(3),
        ),
        "{what}: {body}"
    );
    assert_readable_by_the_listed_page(headers, what);
}

/// A listed gateway can never obtain a personal token through the browser.
#[tokio::test]
async fn personal_token_management_refuses_a_listed_origin_preflight() {
    let router = listing_router(Some(&access_control(true)));
    let req = bare(
        request("OPTIONS", "/console/mcp/token", Some(LISTED), None)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
            .header(
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                "content-type,x-meerkat-console",
            ),
    );
    let (status, headers, _) = answer(&router, req).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(
        headers
            .iter()
            .all(|(name, _)| !name.starts_with("access-control-"))
    );
}

/// File requests stay at the issuing gateway. A listed origin gets neither
/// a successful preflight nor permission to read a refused POST.
#[tokio::test]
async fn file_routes_do_not_grant_a_listed_origin_access() {
    let enforcing = access_control(true);
    for access in [None, Some(&enforcing)] {
        let router = listing_router(access);
        for path in [
            "/console/files/v1/list",
            "/console/files/v1/chunks/upload/1/0",
        ] {
            for (req, expected) in [
                (
                    preflight("POST", path, LISTED),
                    StatusCode::METHOD_NOT_ALLOWED,
                ),
                (
                    bare(request("POST", path, Some(LISTED), None)),
                    StatusCode::UNAUTHORIZED,
                ),
            ] {
                let (status, headers, _) = answer(&router, req).await;
                assert_eq!(status, expected, "{path}");
                assert!(
                    headers
                        .iter()
                        .all(|(name, _)| !name.starts_with("access-control-")),
                    "{path}: {headers:?}"
                );
            }
        }
    }
}

/// Every shared route of the Console answers the preflight of a listed origin:
/// 204, no body and exactly the six headers of the contract beside what the
/// route answers every `OPTIONS` request with, whether the gateway has an
/// access controller or none. The preflight of an origin that is not listed
/// is answered as a router that lists no origin answers a preflight: the
/// route serves no `OPTIONS`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_console_door_answers_a_listed_origins_preflight() {
    let enforcing = access_control(true);
    for (access, setting) in [(None, "absent"), (Some(&enforcing), "on")] {
        let listing = listing_router(access);
        let plain = plain_router(access);
        for (method, path) in mounted_doors() {
            let what = format!("access control {setting}: {method} {path}");
            let unlisted = answer(&listing, preflight(method, path, UNLISTED)).await;
            assert_eq!(
                unlisted,
                answer(&plain, preflight(method, path, LISTED)).await,
                "{what}"
            );
            let (status, of_the_route, _) = unlisted;
            assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{what}");
            assert!(
                of_the_route
                    .iter()
                    .all(|(name, _)| !name.starts_with("access-control-") && name != "vary"),
                "{what}: {of_the_route:?}"
            );

            let mut headers = vec![
                line("access-control-allow-credentials", "true"),
                line(
                    "access-control-allow-headers",
                    "content-type, last-event-id",
                ),
                line("access-control-allow-methods", "GET, POST"),
                line("access-control-allow-origin", LISTED),
                line("access-control-max-age", "600"),
                line(
                    "vary",
                    "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
                ),
            ];
            headers.extend(of_the_route);
            headers.sort();
            assert_eq!(
                answer(&listing, preflight(method, path, LISTED)).await,
                (StatusCode::NO_CONTENT, headers, String::new()),
                "{what}"
            );
        }
    }
}

/// While access control is off (no controller, or a disabled one) every
/// route of the Console refuses a request from a listed origin with one
/// answer, before the route runs: 403 `remote_reach_refused`, reason
/// `access_control_off`, readable by the listed page. A signed-in caller is
/// refused as one with no credential is, and the RPC routes answer this
/// form too, not a JSON-RPC error. The same request with no `Origin` gets
/// the route's own answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_console_door_refuses_a_listed_origin_while_access_control_is_off() {
    let disabled = access_control(false);
    let bob = bob();
    for (access, setting) in [(None, "absent"), (Some(&disabled), "disabled")] {
        let listing = listing_router(access);
        for (method, path) in mounted_doors() {
            let what = format!("access control {setting}: {method} {path}");
            let (_, _, of_the_route) =
                answer(&listing, bare(request(method, path, None, None))).await;
            assert!(
                !of_the_route.contains("remote_reach_refused"),
                "{what}: the route's own answer: {of_the_route}"
            );
            for bearer in [None, Some(bob.as_str())] {
                assert_remote_reach_refused(
                    &answer(&listing, bare(request(method, path, Some(LISTED), bearer))).await,
                    &what,
                );
            }
        }
        // A call the route would serve, and a send it would take up.
        for call in ["meta/access/status", "meta/console/send"] {
            let what = format!("access control {setting}: {call}");
            let refused = answer(
                &listing,
                rpc_call(
                    request("POST", "/console/rpc", Some(LISTED), Some(&bob)),
                    call,
                ),
            )
            .await;
            assert_remote_reach_refused(&refused, &what);
            assert!(
                !refused.2.contains("jsonrpc"),
                "{what}: the refusal is no JSON-RPC answer: {}",
                refused.2
            );
        }
    }
}

/// Neither a listed origin nor a signed-in user enables a provider callback.
/// This router has no voice controller. Only builds that mount the route
/// answer under the listed-origin layer.
#[tokio::test]
async fn a_listed_origin_cannot_enable_the_live_callback() {
    let listing = listing_router(Some(&access_control(true)));
    let bob = bob();
    for bearer in [None, Some(bob.as_str())] {
        let (status, headers, body) = answer(
            &listing,
            bare(request("POST", LIVE_CALLBACK, Some(LISTED), bearer)),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        if cfg!(feature = "openai-live") {
            assert_readable_by_the_listed_page(&headers, LIVE_CALLBACK);
        } else {
            assert!(
                headers
                    .iter()
                    .all(|(name, _)| !name.starts_with("access-control-"))
            );
        }
    }
}

/// While access control is on, a request from a listed origin is answered
/// by its route as the caller its credential names: a signed-in person's
/// read, RPC call and call of the MCP door are served, and a request with no
/// credential gets the route's own 401. Each answer names the listed origin,
/// never the wildcard, allows credentials and varies by `Origin`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listed_origins_read_and_rpc_call_are_answered_as_their_caller() {
    let access = access_control(true);
    let listing = listing_router(Some(&access));
    let bob = bob();

    let (status, headers, body) = answer(
        &listing,
        bare(request(
            "GET",
            "/console/experience",
            Some(LISTED),
            Some(&bob),
        )),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_readable_by_the_listed_page(&headers, "the experience");
    let experience: Value = serde_json::from_str(&body).expect("an experience document");
    assert!(experience.is_object(), "{body}");

    let (status, headers, body) = status_call(&listing, Some(LISTED), &bob).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_readable_by_the_listed_page(&headers, "the RPC call");
    let answered: Value = serde_json::from_str(&body).expect("a JSON-RPC answer");
    assert_eq!(
        (
            answered["result"]["enabled"].clone(),
            answered["result"]["can_administer"].clone()
        ),
        (json!(true), json!(true)),
        "the call is served as BOB, an administrator: {answered:#}"
    );

    // The MCP door, which the rows' routers switch on, is a route like the
    // others: a call of its tool list is served to BOB.
    let (status, headers, body) = answer(
        &listing,
        door_call(request("POST", "/console/mcp", Some(LISTED), Some(&bob))),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_readable_by_the_listed_page(&headers, "the MCP door's call");
    let answered: Value = serde_json::from_str(&body).expect("the door's JSON answer");
    assert!(
        answered["result"]["tools"].is_array(),
        "the door lists its tools: {answered:#}"
    );

    // The experience and RPC routes answer the same refusal without a
    // credential. Only the listed page may read it.
    assert_a_refusal_of_no_caller_is_readable_by_the_listed_page_alone(
        &listing,
        |origin| bare(request("GET", "/console/experience", Some(origin), None)),
        "GET /console/experience",
    )
    .await;
    assert_a_refusal_of_no_caller_is_readable_by_the_listed_page_alone(
        &listing,
        |origin| {
            rpc_call(
                request("POST", "/console/rpc", Some(origin), None),
                "meta/access/status",
            )
        },
        "POST /console/rpc",
    )
    .await;
    // Streamable HTTP must reject an invalid Origin with 403 before
    // authentication, even on a call with a valid bearer.
    let mcp = |origin, bearer| door_call(request("POST", "/console/mcp", Some(origin), bearer));
    let (status, headers, body) = answer(&listing, mcp(LISTED, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(headers.contains(&line("www-authenticate", "Bearer")));
    assert_readable_by_the_listed_page(&headers, "the MCP door's refusal");
    for bearer in [None, Some(bob.as_str())] {
        let (status, headers, body) = answer(&listing, mcp(UNLISTED, bearer)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert!(body.is_empty());
        assert!(headers.iter().all(|(name, _)| {
            !name.starts_with("access-control-") && name != "www-authenticate"
        }));
    }
}

/// A route's own refusal of a request that names no caller, asked from the
/// listed origin and from one that is not listed: the same 401 and the same
/// body, and the listed origin's answer carries the route's headers and the
/// three that let its page read it, the other's none of the three.
async fn assert_a_refusal_of_no_caller_is_readable_by_the_listed_page_alone(
    router: &Router,
    unsigned: impl Fn(&str) -> axum::http::Request<axum::body::Body>,
    what: &str,
) {
    let (status, headers, body) = answer(router, unsigned(LISTED)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}: {body}");
    assert_readable_by_the_listed_page(&headers, what);

    let (unlisted_status, of_the_route, unlisted_body) = answer(router, unsigned(UNLISTED)).await;
    assert_eq!(
        (unlisted_status, unlisted_body),
        (status, body),
        "{what}: an origin that is not listed"
    );
    let mut readable = of_the_route;
    readable.extend([
        line("access-control-allow-origin", LISTED),
        line("access-control-allow-credentials", "true"),
        line("vary", "Origin"),
    ]);
    readable.sort();
    assert_eq!(headers, readable, "{what}");
}

/// Access control is read at each request: a listed origin that is refused
/// while it is off is answered once it is switched on, and refused again at
/// the first request after it is switched off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_access_control_decides_a_listed_origins_next_request() {
    let access = access_control(false);
    let listing = listing_router(Some(&access));
    let bob = bob();

    assert_remote_reach_refused(
        &status_call(&listing, Some(LISTED), &bob).await,
        "before access control is on",
    );

    access
        .set_enabled(true)
        .expect("access control is switched on");
    let (status, headers, body) = status_call(&listing, Some(LISTED), &bob).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_readable_by_the_listed_page(&headers, "while access control is on");

    access
        .set_enabled(false)
        .expect("access control is switched off");
    assert_remote_reach_refused(
        &status_call(&listing, Some(LISTED), &bob).await,
        "after access control is switched off",
    );
}

/// A request with no `Origin`, with the origin of the gateway's own page,
/// with an origin that is not listed or with `null` is answered by every
/// route as a router that lists no origin answers it: the same status, the
/// same headers and the same body, whether access control is on or absent,
/// with a credential or without one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_of_no_listed_origin_is_answered_as_without_the_list() {
    let enforcing = access_control(true);
    let bob = bob();
    let own = format!("https://{GATEWAY}");
    let origins = [None, Some(own.as_str()), Some(UNLISTED), Some("null")];
    for (access, setting) in [(None, "absent"), (Some(&enforcing), "on")] {
        let listing = listing_router(access);
        let plain = plain_router(access);
        for origin in origins {
            for (method, path) in mounted_doors() {
                let what = format!("access control {setting}: {origin:?}: {method} {path}");
                let answered = answer(&listing, bare(request(method, path, origin, None))).await;
                assert_eq!(
                    answered,
                    answer(&plain, bare(request(method, path, origin, None))).await,
                    "{what}"
                );
                assert!(
                    answered
                        .1
                        .iter()
                        .all(|(name, _)| !name.starts_with("access-control-")),
                    "{what}: {:?}",
                    answered.1
                );
            }
            // A signed-in call, which its route serves.
            let what = format!("access control {setting}: {origin:?}: a signed-in call");
            let answered = status_call(&listing, origin, &bob).await;
            assert_eq!(answered.0, StatusCode::OK, "{what}: {}", answered.2);
            assert_eq!(answered, status_call(&plain, origin, &bob).await, "{what}");
        }
    }
}

/// The experience document carries the gateways the host lists as its
/// `gateways` key, in the host's order and with each base URL in its
/// serialized form; a host that lists none serves no such key. The modules
/// read and a refused read carry none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_experience_carries_the_gateways_the_host_lists() {
    let listed = ConsoleListedGateways::new([
        ListedGateway::new("west", "West region", "https://west.example.com").expect("a gateway"),
        ListedGateway::new("lab-2", "Lab", "HTTP://127.0.0.1:9100").expect("a gateway"),
    ])
    .expect("a list of two gateways");
    let listing = console_json_router_with_state(ConsoleJsonState {
        listed_gateways: listed,
        ..state()
    });
    let plain = console_json_router_with_state(state());
    let bob = bob();

    let (status, experience) = document(&listing, "/console/experience", Some(&bob)).await;
    assert_eq!(status, StatusCode::OK, "{experience:#}");
    assert_eq!(
        experience["gateways"],
        json!([
            { "id": "west", "name": "West region", "base_url": "https://west.example.com" },
            { "id": "lab-2", "name": "Lab", "base_url": "http://127.0.0.1:9100" },
        ])
    );

    let (status, experience) = document(&plain, "/console/experience", Some(&bob)).await;
    assert_eq!(status, StatusCode::OK, "{experience:#}");
    assert_eq!(experience.get("gateways"), None, "a host that lists none");

    let (status, modules) = document(&listing, "/console/modules", Some(&bob)).await;
    assert_eq!(status, StatusCode::OK, "{modules:#}");
    assert_eq!(modules.get("gateways"), None, "the modules read");

    let (status, refused) = document(&listing, "/console/experience", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused:#}");
    assert_eq!(refused.get("gateways"), None, "a refused read");
}

/// What the rows' list of the router's routes ([`DOORS`]) leaves out, read
/// off the source that builds the Console's router: the routes the source
/// mounts, in its order, each path parameter written as the rows write it,
/// and the place of the layer that answers listed origins, which holds the
/// routes mounted before it and none mounted after. Empty when the list is
/// the router's and only the file and credential routes follow the layer.
fn door_findings(source: &str) -> Vec<String> {
    door_findings_with_files(source, include_str!("http_console/files.rs"))
}

const FILE_MERGE: &str = "let router = router.merge(files::routes());";
const LOCAL_POSTS: [&str; 3] = [
    "/console/files/v1/{operation}",
    "/console/files/v1/chunks/{upload_id}/{attempt}/{offset}",
    "/console/mcp/token",
];

fn door_findings_with_files(source: &str, files: &str) -> Vec<String> {
    let Some(start) = source.find("fn console_json_router_with_state(") else {
        return vec!["no function builds the console's router".to_string()];
    };
    let body = &source[start..];
    let body = &body[..body.find("\n}\n").unwrap_or(body.len())];
    // Read the file routes at their mount point. Expand exactly one merge
    // so the same inventory and layer checks also cover that router. A
    // second merge in either source still fails the guard below.
    let Some((before, after)) = body.split_once(FILE_MERGE) else {
        return vec!["the file router is not mounted".to_string()];
    };
    let Some((_, file_routes)) = files.split_once("fn routes() -> Router<ConsoleJsonState> {")
    else {
        return vec!["no function builds the file router".to_string()];
    };
    let Some((file_routes, _)) = file_routes.split_once("\n}\n") else {
        return vec!["cannot read the file router".to_string()];
    };
    let body = format!("{before}{file_routes}{after}");
    let mut findings = Vec::new();
    let mut mounted: Vec<(String, String)> = Vec::new();
    let mut last_shared = None;
    let mut local = Vec::new();
    for (at, mount) in body.match_indices(".route(") {
        let rest = &body[at + mount.len()..];
        let Some((path, handler)) = rest
            .split_once('"')
            .and_then(|(_, quoted)| quoted.split_once('"'))
        else {
            findings.push("a route is mounted without a path".to_string());
            continue;
        };
        let handler = &handler[..handler.find(".route(").unwrap_or(handler.len())];
        let method = if handler.contains("post(") {
            "POST"
        } else if handler.contains("get(") {
            "GET"
        } else {
            "?"
        };
        if LOCAL_POSTS.contains(&path) {
            local.push((at, method, path));
            continue;
        }
        last_shared = Some(at);
        mounted.push((
            method.to_string(),
            path.replace("{identity}", "agent-a")
                .replace("{blob_id}", "blob-1"),
        ));
    }
    let listed: Vec<(String, String)> = DOORS
        .iter()
        .map(|(method, path)| ((*method).to_string(), (*path).to_string()))
        .collect();
    if mounted != listed {
        findings.push(format!(
            "the router mounts {mounted:?}, the rows list {listed:?}"
        ));
    }
    let layered = matches!(
        (
            last_shared,
            body.find("answering_listed_origins("),
            body.find(".with_state("),
        ),
        (Some(last_route), Some(layer), Some(state)) if last_route < layer &&
            local.iter().map(|(_, _, path)| *path).eq(LOCAL_POSTS) &&
            local.iter().all(|(at, method, _)| layer < *at && *at < state && *method == "POST")
    );
    if !layered {
        findings.push(
            "the layer that answers listed origins is not applied after the last shared route and \
             before the router takes its state"
                .to_string(),
        );
    }
    // After expanding the file router, only direct routes are accounted for.
    for joined in [
        ".merge(",
        ".nest(",
        ".nest_service(",
        ".route_service(",
        ".fallback(",
        ".fallback_service(",
    ] {
        if body.contains(joined) {
            findings.push(format!(
                "the router takes routes through `{joined}`, which this reading does not follow"
            ));
        }
    }
    findings
}

/// A router source in the form [`door_findings`] reads: `routes` mounted in
/// their order, and the layer applied before the route of index
/// `layer_before` (after the last route when that is their count, nowhere
/// when it is `None`).
fn router_source(routes: &[(&str, &str)], layer_before: Option<usize>) -> String {
    let layer = "    let router = answering_listed_origins(router, &state.allowed_origins);\n";
    let mut source =
        String::from("fn console_json_router_with_state(state: ConsoleJsonState) -> Router {\n");
    source.push_str("    let router = Router::new();\n");
    for (index, (method, path)) in routes.iter().enumerate() {
        if layer_before == Some(index) {
            source.push_str(layer);
        }
        let mount = if *method == "GET" { "get" } else { "post" };
        source.push_str(&format!(
            "    let router = router.route(\"{path}\", {mount}(handler));\n"
        ));
    }
    if layer_before == Some(routes.len()) {
        source.push_str(layer);
    }
    source.push_str("    let router = router.merge(files::routes());\n");
    source.push_str(
        "    let router = router.route(\"/console/mcp/token\", post(mcp_tokens::manage));\n",
    );
    source.push_str("    served_hosts_only(router.with_state(state), open)\n}\n");
    source
}

/// The rows above ask every route of the Console's router because their
/// list is the router's: the source that builds the router mounts exactly
/// the listed routes, in the listed order, and applies the layer that
/// answers listed origins after the last of them. A route mounted later
/// joins the list, and with it every row above, or fails this row. So does
/// any further router merged or nested into either router, a route service
/// or a fallback.
#[test]
fn the_rows_doors_are_the_routes_the_consoles_router_mounts_under_the_layer() {
    assert_eq!(
        door_findings(include_str!("http_console.rs")),
        Vec::<String>::new()
    );
}

/// The reading of the router's source finds a route the rows do not list,
/// a route mounted after the layer, a router without the layer, and a
/// router merged into this one. It finds nothing in a source that mounts
/// the listed routes under the layer.
#[test]
fn the_door_guard_finds_a_route_outside_the_list_or_the_layer() {
    assert_eq!(
        door_findings(&router_source(&DOORS, Some(DOORS.len()))),
        Vec::<String>::new(),
        "the listed routes under the layer"
    );

    // A listed origin must never receive credential-management access.
    let no_personal =
        router_source(&DOORS, Some(DOORS.len())).replace("/console/mcp/token", "/other");
    assert!(!door_findings(&no_personal).is_empty());
    let listed_personal = router_source(&DOORS, Some(DOORS.len())).replace(
        "    let router = answering_listed_origins(",
        "    let router = router.route(\"/console/mcp/token\", post(mcp_tokens::manage));\n    let router = answering_listed_origins(",
    );
    assert!(!door_findings(&listed_personal).is_empty());
    let mut one_more = DOORS.to_vec();
    one_more.push(("GET", "/console/later"));
    let findings = door_findings(&router_source(&one_more, Some(one_more.len())));
    assert_eq!(
        findings.len(),
        1,
        "a route the rows do not list: {findings:?}"
    );
    assert!(
        findings[0].starts_with("the router mounts "),
        "{findings:?}"
    );

    assert_eq!(
        door_findings(&router_source(&DOORS, Some(DOORS.len() - 1))),
        [
            "the layer that answers listed origins is not applied after the last shared route and \
          before the router takes its state"
        ],
        "the last route is mounted after the layer"
    );

    let findings = door_findings(&router_source(&DOORS, None));
    assert_eq!(
        findings.len(),
        1,
        "a router without the layer: {findings:?}"
    );
    assert!(findings[0].starts_with("the layer "), "{findings:?}");

    // Another router merged in would escape the inventory.
    let merged = router_source(&DOORS, Some(DOORS.len())).replace(
        "    served_hosts_only(",
        "    let router = router.merge(another_router());\n    served_hosts_only(",
    );
    assert_eq!(
        door_findings(&merged),
        ["the router takes routes through `.merge(`, which this reading does not follow"],
        "a router merged in after the layer"
    );

    assert_eq!(
        door_findings("fn another_router() {}\n"),
        ["no function builds the console's router"]
    );
}

#[test]
fn the_door_guard_checks_the_file_router_and_its_position() {
    let router = router_source(&DOORS, Some(DOORS.len()));
    let files = include_str!("http_console/files.rs");
    let missing = router.replace(FILE_MERGE, "");
    assert!(!door_findings(&missing).is_empty());
    let moved = missing.replace(
        "let router = answering_listed_origins(",
        "let router = router.merge(files::routes());\n    let router = answering_listed_origins(",
    );
    assert!(!door_findings(&moved).is_empty());
    let duplicate = router.replace(FILE_MERGE, &FILE_MERGE.repeat(2));
    assert!(!door_findings(&duplicate).is_empty());
    for changed in [
        files.replace("post(control)", "get(control)"),
        files.replace("/chunks/", "/other/"),
        files.replace(
            "Router::new()",
            "Router::new().route(\"/other\", post(other))",
        ),
        files.replace("Router::new()", "Router::new().merge(other())"),
    ] {
        assert!(!door_findings_with_files(&router, &changed).is_empty());
    }
}
