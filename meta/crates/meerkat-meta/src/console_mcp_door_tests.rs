//! The Console's MCP door, `POST /console/mcp`: the Console's own
//! operations as MCP tools, for the caller the Console's own routes would
//! take the request for.
//!
//! The door is mounted only where the host switched it on. It resolves its
//! caller exactly as a Console write does and answers every tool through
//! the Console's own request door, so the rows below compare what a tool
//! answers with what `POST /console/rpc` answers the same caller for the
//! method the tool stands for: the Console is asked first, the door after
//! it. Only a scoped credential with explicit delegation may decide an approval.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use meerkat::{MemoryScheduleStore, ScheduleService};

use super::console_human_admission_tests::{BOB, state};
use super::console_side_chat_tests::seeded_member;
use super::console_sign_out_tests::{console_answer, login_token};
use super::console_token_lapse_tests::{durable_fences, now_seconds, token};
use super::*;
use crate::access::{AccessControlConfig, PRIVATE_TO_LABEL};
use crate::schedule_wiring::ScheduleFiringHostBinding;
use crate::side_chat::SIDE_CHAT_CREATOR_LABEL;
use crate::unified_runtime::{UnifiedRuntime, UnifiedRuntimeBuilder};

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), BoxError>;

use super::mcp_door::test_client::*;
/// The Console's own request door.
const CONSOLE: &str = "/console/rpc";

/// The tools that read.
const READS: [&str; 6] = [
    "meta_agent_status",
    "meta_list_agents",
    "meta_list_pending_approvals",
    "meta_list_schedules",
    "meta_read_timeline",
    "meta_whoami",
];
/// The tools that change something.
const WRITES: [&str; 5] = [
    "meta_create_schedule",
    "meta_delete_schedule",
    "meta_pause_schedule",
    "meta_resume_schedule",
    "meta_send_message",
];
/// The tools whose Console method is served for the mob a request names:
/// their schemas name `mob_id`. The Console answers who the caller is and
/// the approvals that wait from the host's own values, whatever mob a
/// request names, and lists the agents of the launch mob alone.
const SERVED_PER_MOB: [&str; 8] = [
    "meta_agent_status",
    "meta_create_schedule",
    "meta_delete_schedule",
    "meta_list_schedules",
    "meta_pause_schedule",
    "meta_read_timeline",
    "meta_resume_schedule",
    "meta_send_message",
];
/// The tools whose Console method reads over the host's values and takes
/// the `mobs` selector (every mob the caller may address): the approvals
/// that wait, and a timeline read that names no agent.
const READS_OVER_EVERY_MOB: [&str; 2] = ["meta_list_pending_approvals", "meta_read_timeline"];
/// Approval methods absent from the ordinary and legacy tool sets.
const APPROVALS: [&str; 3] = [
    "meta/gating/decide",
    "meta/memory/quarantine/decide",
    "meta/workgraph/goal/confirm",
];

/// A member private to another person.
const HELD: &str = "identity:alice-side";
/// A name no listener of the rows serves.
const FOREIGN_HOST: &str = "console.example.test";
/// The side chat the rows open on the agent `alpha`.
const SIDE_CHAT: &str = "alpha-side";

/// The arguments a client must give the tool `name`.
fn required_arguments(name: &str) -> &'static [&'static str] {
    match name {
        "meta_agent_status" | "meta_list_schedules" => &["identity"],
        "meta_send_message" => &["identity", "content"],
        "meta_create_schedule" => &["identity", "content", "trigger"],
        "meta_pause_schedule" | "meta_resume_schedule" | "meta_delete_schedule" => {
            &["identity", "schedule_id"]
        }
        _ => &[],
    }
}

/// The Console's router over `console` with the door switched on: the
/// switch is a member of the Console's state.
fn with_the_door(console: ConsoleJsonState) -> Router {
    console_json_router_with_state(ConsoleJsonState {
        mcp_door: ConsoleMcpDoor::On,
        ..console
    })
}

/// A service token, another principal than the signed-in person.
fn robot_token() -> String {
    token(
        json!({ "sub": "svc:robot", "email": "svc:robot", "actor_type": "service" }),
        Some(now_seconds() + 3600),
    )
}

/// A login token of the signed-in person.
fn person_token() -> String {
    login_token(Some("mcp-rows"), now_seconds() - 60)
}

/// The status of one request to the door that is not the protocol's own:
/// by the HTTP method `method`, with a body of the type `content_type`.
async fn door_status(
    app: &Router,
    token: Option<&str>,
    method: &str,
    content_type: Option<&str>,
    body: &str,
) -> StatusCode {
    status_at(app, DOOR, token, method, content_type, body).await
}

/// [`door_status`] of a request to `uri`.
async fn status_at(
    app: &Router,
    uri: &str,
    token: Option<&str>,
    method: &str,
    content_type: Option<&str>,
    body: &str,
) -> StatusCode {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "localhost")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", REVISION);
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    app.clone()
        .oneshot(
            request
                .body(axum::body::Body::from(body.to_string()))
                .expect("door request"),
        )
        .await
        .expect("door response")
        .status()
}

/// The first request of an MCP client that speaks `revision`.
fn initialize(revision: &str) -> Value {
    json!({
        "protocolVersion": revision,
        "capabilities": {},
        "clientInfo": { "name": "rows", "version": "0" },
    })
}

/// What `POST /console/rpc` answers `token` for `method`: the result, or
/// the error.
async fn console_door_answer(
    app: &Router,
    token: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value, Value> {
    let (status, answer) = console_answer(app, token, method, params).await;
    assert_eq!(status, StatusCode::OK, "{method}: {answer}");
    if answer["error"].is_null() {
        Ok(answer["result"].clone())
    } else {
        Err(answer["error"].clone())
    }
}

/// The tools the door lists, by name.
async fn listed(app: &Router, token: Option<&str>) -> Vec<Value> {
    let answer = door_answer(app, token, "tools/list", json!({})).await;
    let mut tools = answer["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("a tool list: {answer}"));
    tools.sort_by_key(|tool| tool["name"].as_str().unwrap_or_default().to_string());
    tools
}

/// The names the door lists.
async fn listed_names(app: &Router, token: Option<&str>) -> Vec<String> {
    listed(app, token)
        .await
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool's name").to_string())
        .collect()
}

/// A Console that requires sign-in and whose access rules are on and grant
/// nothing, over one member private to another person.
fn console_with_rules() -> ConsoleJsonState {
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["admin@example.test".to_string()],
        ..AccessControlConfig::default()
    })
    .expect("access rules");
    controller.record_agent_attributes(AgentResourceAttributes {
        identity: HELD.to_string(),
        agent_id: None,
        role: Some("worker".to_string()),
        labels: [(
            PRIVATE_TO_LABEL.to_string(),
            "console-caller:v1:alice".to_string(),
        )]
        .into_iter()
        .collect(),
    });
    ConsoleJsonState {
        access: Some(controller),
        ..state()
    }
}

/// A Console anyone may use without signing in.
fn open_console() -> ConsoleJsonState {
    let mut console = state();
    console.decisions.console.require_app_auth = false;
    console
}

/// A schedule trigger: every hour, from an hour from now.
fn hourly() -> Value {
    json!({
        "type": "interval",
        "start_at_utc": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
        "every_seconds": 3600,
    })
}

/// The tools with arguments for the agent `identity`, and the Console
/// request each must answer as. The send names its own idempotency key here
/// so that both doors are asked the same request (the door sets the send's
/// origin, and its kind where the call names none), and the timeline read
/// asks for fewer frames than an agent with a turn behind it has.
fn tools_and_their_requests(identity: &str) -> Vec<(&'static str, Value, &'static str, Value)> {
    let trigger = hourly();
    vec![
        ("meta_whoami", json!({}), "meta/console/whoami", json!({})),
        (
            "meta_list_agents",
            json!({}),
            "meta/console/list_identities",
            json!({}),
        ),
        (
            "meta_agent_status",
            json!({ "identity": identity }),
            "meta/console/inspect_identity",
            json!({ "identity": identity }),
        ),
        (
            "meta_read_timeline",
            json!({ "identity": identity, "limit": 1 }),
            "meta/console/query_timeline",
            json!({ "identity": identity, "limit": 1 }),
        ),
        (
            "meta_list_schedules",
            json!({ "identity": identity }),
            "meta/schedule/list",
            json!({ "identity": identity }),
        ),
        (
            "meta_list_pending_approvals",
            json!({}),
            "meta/gating/pending",
            json!({}),
        ),
        (
            "meta_send_message",
            json!({ "identity": identity, "content": "hello", "idempotency_key": "rows-1" }),
            "meta/console/send",
            json!({
                "identity": identity,
                "content": "hello",
                "origin": "mcp",
                "origin_kind": "operator",
                "idempotency_key": "rows-1",
            }),
        ),
        (
            "meta_create_schedule",
            json!({ "identity": identity, "content": "report", "trigger": trigger, "name": "daily" }),
            "meta/schedule/create",
            json!({ "identity": identity, "content": "report", "trigger": trigger, "name": "daily" }),
        ),
        (
            "meta_pause_schedule",
            json!({ "identity": identity, "schedule_id": "sched-1" }),
            "meta/schedule/pause",
            json!({ "identity": identity, "schedule_id": "sched-1" }),
        ),
        (
            "meta_resume_schedule",
            json!({ "identity": identity, "schedule_id": "sched-1" }),
            "meta/schedule/resume",
            json!({ "identity": identity, "schedule_id": "sched-1" }),
        ),
        (
            "meta_delete_schedule",
            json!({ "identity": identity, "schedule_id": "sched-1" }),
            "meta/schedule/delete",
            json!({ "identity": identity, "schedule_id": "sched-1" }),
        ),
    ]
}

/// The door is not there unless the host switched it on: a Console built as
/// before answers its path as it answers any path it has no route for.
#[tokio::test]
async fn the_door_is_not_there_unless_the_host_switched_it_on() {
    let first = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": initialize(REVISION),
    });
    let token = person_token();
    for app in [
        console_json_router_with_state(state()),
        console_json_router_with_state(ConsoleJsonState {
            mcp_door: ConsoleMcpDoor::Off,
            ..state()
        }),
    ] {
        let (status, _, _) = door_request(&app, Some(&token), DOOR, None, &first).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

/// Switched on, the door answers an MCP client's first request with the
/// revision the client asked for and says it serves tools. A client that
/// names a revision the door does not know is answered one the door does.
#[tokio::test]
async fn the_door_answers_an_initialize() {
    let app = with_the_door(state());
    let token = person_token();
    let answer = door_answer(&app, Some(&token), "initialize", initialize(REVISION)).await;
    assert!(answer["error"].is_null(), "{answer}");
    assert_eq!(answer["result"]["protocolVersion"], REVISION, "{answer}");
    assert!(
        answer["result"]["capabilities"]["tools"].is_object(),
        "{answer}"
    );
    assert_eq!(
        answer["result"]["serverInfo"]["name"], "meerkat-meta-console",
        "{answer}"
    );
    // A notification is taken with no answer.
    let (status, _, body) = door_request(
        &app,
        Some(&token),
        DOOR,
        None,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");

    let unknown = "1999-01-01";
    let answer = door_answer(&app, Some(&token), "initialize", initialize(unknown)).await;
    let answered = answer["result"]["protocolVersion"]
        .as_str()
        .unwrap_or_else(|| panic!("a revision: {answer}"));
    assert_ne!(answered, unknown, "{answer}");
    assert!(answered > REVISION, "the door's newest revision: {answer}");
}

/// The door lists the six reads and the five writes, each with what a
/// client shows a person before a call, and nothing that decides an
/// approval. A tool's schema names the arguments a client must give, the
/// mob where the Console serves the tool's method for the mob a request
/// names, and the selector of every mob where the Console's method reads
/// over the host's values; the list of agents names neither and says that
/// it lists the launch mob's. A read says that it changes nothing; no
/// change says that it destroys nothing, so the protocol's default stands
/// for each; the send says that it reaches beyond the Console. A read-only
/// Console lists the reads alone.
#[tokio::test]
async fn the_door_lists_its_tools_and_none_that_decides_an_approval() {
    let token = person_token();
    let mut all: Vec<String> = READS
        .iter()
        .chain(WRITES.iter())
        .map(|name| (*name).to_string())
        .collect();
    all.sort();
    let tools = listed(&with_the_door(state()), Some(&token)).await;
    let names: Vec<String> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool's name").to_string())
        .collect();
    assert_eq!(names, all);
    for tool in &tools {
        let name = tool["name"].as_str().expect("a tool's name");
        for word in ["approv", "decide", "confirm", "quarantine"] {
            assert!(
                !name.contains(word) || name == "meta_list_pending_approvals",
                "{name} names an approval"
            );
        }
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "{tool}"
        );
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{tool}");
        if name == "meta_send_message" {
            assert_eq!(schema["properties"]["content"]["type"], "string");
        }
        assert_eq!(
            schema["required"],
            json!(required_arguments(name)),
            "{tool}"
        );
        for argument in required_arguments(name) {
            assert!(schema["properties"][*argument].is_object(), "{tool}");
        }
        assert_eq!(
            schema["properties"]["mob_id"].is_object(),
            SERVED_PER_MOB.contains(&name),
            "{tool}"
        );
        assert_eq!(
            schema["properties"]["mobs"].is_object(),
            READS_OVER_EVERY_MOB.contains(&name),
            "{tool}"
        );
        if name == "meta_list_agents" {
            // It names no mob, and says whose agents it lists.
            assert!(
                tool["description"]
                    .as_str()
                    .is_some_and(|text| text.contains("launch mob")),
                "{tool}"
            );
        }
        let hints = &tool["annotations"];
        if READS.contains(&name) {
            assert_eq!(hints["readOnlyHint"], json!(true), "{tool}");
        } else {
            assert_ne!(hints["readOnlyHint"], json!(true), "{tool}");
            assert_ne!(hints["destructiveHint"], json!(false), "{tool}");
        }
        if name == "meta_send_message" {
            assert_eq!(hints["openWorldHint"], json!(true), "{tool}");
        }
    }

    let mut read_only = state();
    read_only.decisions.console.read_only = true;
    let names = listed_names(&with_the_door(read_only), Some(&token)).await;
    let reads: Vec<String> = READS.iter().map(|name| (*name).to_string()).collect();
    assert_eq!(names, reads);
}

/// A name that is no tool of the door's is refused as a name, whatever it
/// is: an approval's method, a tool that would decide one, a Console
/// method. The refusal is the protocol's, not a tool's answer, and carries
/// no data of the Console's: the Console is never asked.
#[tokio::test]
async fn a_name_that_is_no_tool_of_the_door_is_refused() {
    let token = person_token();
    let app = with_the_door(state());
    for name in APPROVALS.iter().copied().chain([
        "meta_decide_approval",
        "meta_gating_decide",
        "meta/console/send",
    ]) {
        let answer = door_answer(
            &app,
            Some(&token),
            "tools/call",
            json!({ "name": name, "arguments": { "pending_id": "p-1", "decision": "approve" } }),
        )
        .await;
        assert!(answer["result"].is_null(), "{name}: {answer}");
        assert!(answer["error"]["code"].is_number(), "{name}: {answer}");
        assert!(answer["error"]["data"].is_null(), "{name}: {answer}");
    }
}

/// A change is the Console's to refuse, also where the door lists it no
/// more: on a read-only Console a call of each of the five writes is handed
/// to the Console, and the tool answers the Console's own refusal, as for
/// any other request the Console refuses. The list says what a client is
/// shown; it decides nothing.
#[tokio::test]
async fn a_change_the_door_lists_no_more_is_the_consoles_to_refuse() {
    let token = person_token();
    let mut read_only = state();
    read_only.decisions.console.read_only = true;
    let app = with_the_door(read_only);
    for (tool, arguments, method, params) in tools_and_their_requests(HELD) {
        if !WRITES.contains(&tool) {
            continue;
        }
        let console = console_door_answer(&app, Some(&token), method, params).await;
        let refused = console
            .as_ref()
            .expect_err("a read-only Console refuses a change");
        assert_eq!(refused["data"]["kind"], "read_only", "{method}: {refused}");
        let door = tool_answer(&app, Some(&token), tool, arguments).await;
        assert_eq!(door, console, "{tool}");
    }
}

/// `meta_whoami` answers each caller what the Console's own door answers
/// them: a signed-in person, a service token, and the callers of a Console
/// anyone may use. Such a Console tells people apart only where it has an
/// access controller: there a person who sends a valid token is that person
/// to it, and without one a token changes nothing and every caller is the
/// one anonymous caller.
#[tokio::test]
async fn whoami_through_the_door_is_the_callers_own() {
    let signed_in = with_the_door(state());
    let person = person_token();
    let robot = robot_token();
    let mut seen = Vec::new();
    for token in [&person, &robot] {
        let console =
            console_door_answer(&signed_in, Some(token), "meta/console/whoami", json!({})).await;
        let door = tool_answer(&signed_in, Some(token), "meta_whoami", json!({})).await;
        assert!(console.is_ok(), "{console:?}");
        assert_eq!(door, console);
        seen.push(door);
    }
    assert_ne!(seen[0], seen[1], "two callers, two answers");

    let mut telling_people_apart = open_console();
    telling_people_apart.access =
        Some(AccessController::new(AccessControlConfig::default()).expect("an access controller"));
    for (open, a_token_tells) in [
        (with_the_door(telling_people_apart), true),
        (with_the_door(open_console()), false),
    ] {
        let mut seen = Vec::new();
        for token in [None, Some(person.as_str())] {
            let console = console_door_answer(&open, token, "meta/console/whoami", json!({})).await;
            let door = tool_answer(&open, token, "meta_whoami", json!({})).await;
            assert!(console.is_ok(), "{console:?}");
            assert_eq!(door, console);
            seen.push(door);
        }
        assert_eq!(
            seen[0] != seen[1],
            a_token_tells,
            "a caller with no token, and one who sends a person's: {seen:?}"
        );
    }
}

/// Every tool answers what the Console's own door answers the same caller
/// for the method it stands for: a signed-in person and a service token, on
/// a Console without access rules and on one whose rules grant the caller
/// nothing, and the caller of a Console anyone may use.
///
/// These Consoles hold no runtime, so a request that passes the Console's
/// checks of its caller is answered that the part it asks is not there:
/// the rows on a running composition hold what a tool answers past those
/// checks.
#[tokio::test]
async fn each_tool_answers_what_the_consoles_own_door_answers_the_caller() {
    let person = person_token();
    let robot = robot_token();
    for (kind, app, token) in [
        (
            "a person, no access rules",
            with_the_door(state()),
            Some(&person),
        ),
        (
            "a service, no access rules",
            with_the_door(state()),
            Some(&robot),
        ),
        (
            "a person, rules that grant nothing",
            with_the_door(console_with_rules()),
            Some(&person),
        ),
        (
            "a service, rules that grant nothing",
            with_the_door(console_with_rules()),
            Some(&robot),
        ),
        (
            "a Console anyone may use",
            with_the_door(open_console()),
            None,
        ),
    ] {
        let token = token.map(String::as_str);
        for (tool, arguments, method, params) in tools_and_their_requests(HELD) {
            let console = console_door_answer(&app, token, method, params).await;
            let door = tool_answer(&app, token, tool, arguments).await;
            assert_eq!(door, console, "{kind}, {tool}");
        }
    }
}

/// A caller the Console's rules give no right is refused through the door
/// as the Console refuses them, and the refusal comes back as a tool's
/// error with the Console's own error object: the read of one agent, and
/// each of the five writes, which the Console judges by its rules on the
/// agent the call names before anything is changed.
#[tokio::test]
async fn a_refusal_of_the_console_comes_back_as_the_tools_error() {
    let token = person_token();
    let app = with_the_door(console_with_rules());
    let judged: Vec<_> = tools_and_their_requests(HELD)
        .into_iter()
        .filter(|(tool, ..)| *tool == "meta_agent_status" || WRITES.contains(tool))
        .collect();
    assert_eq!(judged.len(), 1 + WRITES.len());
    for (tool, arguments, method, params) in judged {
        let console = console_door_answer(&app, Some(&token), method, params).await;
        let door = tool_answer(&app, Some(&token), tool, arguments).await;
        assert_eq!(door, console, "{tool}");
        let refused = door.expect_err("a caller without the right is refused");
        assert_eq!(
            refused["data"]["kind"], "access_denied",
            "{tool}: {refused}"
        );
        assert_eq!(refused["data"]["resource"], HELD, "{tool}: {refused}");
    }
}

/// The door takes its caller as a Console write does: no token is 401 with
/// the challenge a bearer client reads and the body the Console's own door
/// answers, whatever the request asks, and a token only in the URL is
/// refused though it is valid.
#[tokio::test]
async fn the_door_takes_its_caller_as_a_console_write_does() {
    let app = with_the_door(state());
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
    let first = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": initialize(REVISION),
    });

    let (console_status, console_body) =
        console_answer(&app, None, "meta/console/whoami", json!({})).await;
    assert_eq!(console_status, StatusCode::UNAUTHORIZED);
    for message in [&list, &first] {
        let (status, headers, body) = door_request(&app, None, DOOR, None, message).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        let challenge = headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert!(challenge.starts_with("Bearer"), "{challenge:?}");
        assert_eq!(body["error"], console_body["error"], "{body}");
    }

    let token = person_token();
    let in_the_url = format!("{DOOR}?auth_token={token}");
    let (status, _, body) = door_request(&app, None, &in_the_url, None, &list).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    for query in [
        "auth_token=other",
        "access%5ftoken=other",
        "k=mcp_pat_example",
        "token=other",
    ] {
        let target = format!("{DOOR}?{query}");
        let (status, _, body) = door_request(&app, Some(&token), &target, None, &list).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!body.to_string().contains(query));
    }
    let (status, headers, _) = door_request(&app, Some(&token), DOOR, None, &list).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "no-store, no-transform");

    let (status, _, body) = door_request(&app, Some("not-a-token"), DOOR, None, &list).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

/// A login that signed out is refused at the door as the Console's own door
/// refuses it from then on, with the same challenge and the same body, and
/// another login of the same person still gets through.
#[tokio::test]
async fn a_login_that_signed_out_is_refused_at_the_door() {
    let (_dir, fences) = durable_fences();
    let mut console = state();
    console.session_fences = fences;
    let app = with_the_door(console);
    let issued = now_seconds() - 60;
    let first = login_token(Some("door-login-1"), issued);
    let second = login_token(Some("door-login-2"), issued);
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
    for token in [&first, &second] {
        let (status, _, body) = door_request(&app, Some(token), DOOR, None, &list).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let (status, signed_out) =
        console_answer(&app, Some(&first), "meta/console/sign_out", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{signed_out}");
    assert!(signed_out["error"].is_null(), "{signed_out}");

    let (console_status, console_body) =
        console_answer(&app, Some(&first), "meta/console/whoami", json!({})).await;
    assert_eq!(console_status, StatusCode::UNAUTHORIZED, "{console_body}");
    let (status, headers, body) = door_request(&app, Some(&first), DOOR, None, &list).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let challenge = headers
        .get(header::WWW_AUTHENTICATE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(challenge.starts_with("Bearer"), "{challenge:?}");
    assert_eq!(body["error"], console_body["error"], "{body}");

    let (status, _, body) = door_request(&app, Some(&second), DOOR, None, &list).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["result"]["tools"].is_array(), "{body}");
}

/// The door is the protocol's `POST` of JSON and nothing else. Another
/// method is no route of the Console's router, with a caller or without
/// one: the router answers that the method is not allowed, as it answers on
/// the Console's own request door. A `POST` is not looked at without a
/// caller, whatever its body, and with one a body of another type is
/// answered by the protocol that the type is not supported.
#[tokio::test]
async fn the_door_takes_a_post_of_json_and_nothing_else() {
    let app = with_the_door(state());
    let token = person_token();
    let list =
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }).to_string();
    for caller in [Some(token.as_str()), None] {
        let named = caller.is_some();
        let status = door_status(&app, caller, "GET", None, "").await;
        assert_eq!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "with a caller: {named}"
        );
        assert_eq!(
            status,
            status_at(&app, CONSOLE, caller, "GET", None, "").await,
            "the Console's own request door, with a caller: {named}"
        );
    }
    assert_eq!(
        door_status(&app, Some(&token), "POST", Some("text/plain"), &list).await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        door_status(&app, None, "POST", Some("text/plain"), &list).await,
        StatusCode::UNAUTHORIZED
    );
}

/// A request whose own method is no method of the protocol is refused by
/// the protocol as a method it does not know, a Console method included:
/// the door hands the Console nothing but the calls of its tools.
#[tokio::test]
async fn a_console_method_sent_as_the_requests_own_is_no_method_of_the_door() {
    let app = with_the_door(state());
    let token = person_token();
    for (method, params) in [
        (
            "meta/gating/decide",
            json!({ "pending_id": "p-1", "decision": "approve" }),
        ),
        (
            "meta/console/send",
            json!({ "identity": HELD, "content": "hello", "origin": "rows", "idempotency_key": "rows-2" }),
        ),
        ("meta/console/whoami", json!({})),
    ] {
        let answer = door_answer(&app, Some(&token), method, params).await;
        assert!(answer["result"].is_null(), "{method}: {answer}");
        assert_eq!(answer["error"]["code"], -32601, "{method}: {answer}");
    }
}

/// A change made for another caller is refused through the door as the
/// Console's own door refuses it: the caller scope a call names is handed
/// on with the tool's other arguments, and a call that names the caller's
/// own scope is taken.
#[tokio::test]
async fn a_change_made_for_another_caller_is_refused_through_the_door() {
    let app = with_the_door(state());
    let token = person_token();
    let whoami = console_door_answer(&app, Some(&token), "meta/console/whoami", json!({}))
        .await
        .expect("the Console says who the caller is");
    let own = whoami["caller_scope"]
        .as_str()
        .expect("the caller's scope")
        .to_string();
    let scoped = |mut request: Value, scope: &str| {
        request["expected_caller_scope"] = json!(scope);
        request
    };
    for (tool, arguments, method, params) in tools_and_their_requests(HELD) {
        if !WRITES.contains(&tool) {
            continue;
        }
        let console = console_door_answer(
            &app,
            Some(&token),
            method,
            scoped(params.clone(), "another-caller"),
        )
        .await;
        let door = tool_answer(
            &app,
            Some(&token),
            tool,
            scoped(arguments.clone(), "another-caller"),
        )
        .await;
        assert_eq!(door, console, "{tool}");
        let refused = door.expect_err("a change made for another caller is refused");
        assert_eq!(
            refused["data"]["kind"], "caller_changed",
            "{tool}: {refused}"
        );

        let console = console_door_answer(&app, Some(&token), method, scoped(params, &own)).await;
        let door = tool_answer(&app, Some(&token), tool, scoped(arguments, &own)).await;
        assert_eq!(door, console, "{tool}");
        if let Err(refused) = &door {
            assert_ne!(
                refused["data"]["kind"], "caller_changed",
                "{tool}: {refused}"
            );
        }
    }
}

/// The selector of every mob (`mobs`) is handed on with a tool's other
/// arguments and is the Console's to judge, by the request's shape alone:
/// the two reads over the host's values take its one value, and a request
/// that carries another value, carries it beside a mob or an agent, or
/// carries it on a read that does not take it is refused through the door
/// as the Console's own door refuses it.
#[tokio::test]
async fn the_selector_of_every_mob_is_the_consoles_to_judge() {
    let app = with_the_door(state());
    let token = person_token();
    for (tool, method) in [
        ("meta_list_pending_approvals", "meta/gating/pending"),
        ("meta_read_timeline", "meta/console/query_timeline"),
    ] {
        let console = console_door_answer(&app, Some(&token), method, json!({ "mobs": "*" })).await;
        let door = tool_answer(&app, Some(&token), tool, json!({ "mobs": "*" })).await;
        assert_eq!(door, console, "{tool}");
        if let Err(refused) = &door {
            assert!(
                refused["message"]
                    .as_str()
                    .is_none_or(|message| !message.contains("mobs")),
                "{tool}: {refused}"
            );
        }
    }
    for (tool, method, arguments) in [
        (
            "meta_list_pending_approvals",
            "meta/gating/pending",
            json!({ "mobs": "every" }),
        ),
        (
            "meta_list_pending_approvals",
            "meta/gating/pending",
            json!({ "mobs": "*", "mob_id": "a-mob" }),
        ),
        (
            "meta_read_timeline",
            "meta/console/query_timeline",
            json!({ "mobs": "*", "identity": HELD }),
        ),
        (
            "meta_agent_status",
            "meta/console/inspect_identity",
            json!({ "identity": HELD, "mobs": "*" }),
        ),
    ] {
        let console = console_door_answer(&app, Some(&token), method, arguments.clone()).await;
        let door = tool_answer(&app, Some(&token), tool, arguments.clone()).await;
        assert_eq!(door, console, "{tool} {arguments}");
        let refused = door.expect_err("the Console refuses the selector by its shape");
        assert_eq!(refused["code"], -32602, "{tool} {arguments}: {refused}");
        assert!(
            refused["message"]
                .as_str()
                .is_some_and(|message| message.contains("mobs")),
            "{tool} {arguments}: {refused}"
        );
    }
}

/// The door answers the hosts the Console answers. On a Console that
/// requires sign-in a request addressed to any name is served, as its own
/// door serves it. On a Console anyone may use, a request that names a host
/// its listener does not serve is refused as the Console's own door refuses
/// it: a page that rebinds its own name to the listener drives neither.
#[tokio::test]
async fn the_door_answers_the_hosts_the_console_answers() {
    let list = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
    let whoami = json!({
        "jsonrpc": "2.0", "id": 2, "method": "meta/console/whoami", "params": {},
    });

    let app = with_the_door(state());
    let token = person_token();
    let (status, _, body) = door_request(&app, Some(&token), DOOR, Some(FOREIGN_HOST), &list).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["result"]["tools"].is_array(), "{body}");

    let served = crate::gateway_composition::ServedHosts::new(
        "127.0.0.1:0".parse().expect("a listener's address"),
        None,
    );
    let app = with_the_door(open_console()).layer(axum::Extension(served));
    let (console_status, _, console_body) =
        door_request(&app, None, CONSOLE, Some(FOREIGN_HOST), &whoami).await;
    assert_eq!(console_status, StatusCode::FORBIDDEN, "{console_body}");
    let (status, _, body) = door_request(&app, None, DOOR, Some(FOREIGN_HOST), &list).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, console_body);
    let (status, _, body) = door_request(&app, None, DOOR, Some("localhost:8080"), &list).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["result"]["tools"].is_array(), "{body}");
}

/// The door takes no larger request than the Console's own door: a body
/// past the Console's two mebibytes is refused before anything is called.
#[tokio::test]
async fn the_door_takes_no_larger_request_than_the_consoles_own_door() {
    let app = with_the_door(state());
    let token = person_token();
    let padding = "x".repeat(2 * 1024 * 1024);
    let (console_status, _, _) = door_request(
        &app,
        Some(&token),
        CONSOLE,
        None,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "meta/console/whoami",
            "params": { "padding": padding },
        }),
    )
    .await;
    assert_eq!(console_status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _, body) = door_request(
        &app,
        Some(&token),
        DOOR,
        None,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "meta_whoami", "arguments": { "padding": padding } },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
}

const PROFILES: &str = r#"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.worker.tools]
comms = true
"#;

/// A composition as a gateway runs one over the mob `mob_id`, kept in
/// `state_dir`, with the agents `alpha` and `beta`, each with one turn
/// behind it. Its builder is asked for the door or not as `door` says
/// (`None`: the builder is not asked).
async fn composition(
    state_dir: &std::path::Path,
    mob_id: &str,
    door: Option<bool>,
) -> Result<UnifiedRuntime, BoxError> {
    let mut builder = UnifiedRuntimeBuilder::default()
        .definition(meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n{PROFILES}"
        ))?)
        .persistent_state(state_dir)
        .comms(true)
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));
    if let Some(door) = door {
        builder = builder.console_mcp(door);
    }
    let owner = Box::pin(builder.build())
        .await
        .map_err(|error| error.to_string())?;
    for agent in ["alpha", "beta"] {
        seeded_member(owner.mob_runtime(), "worker", agent, &[]).await?;
    }
    Ok(owner)
}

/// A composition ([`composition`]) with a schedule service, and the Console
/// router the composition itself builds: sign-in required, as [`state`]
/// decides it.
struct Running {
    _dir: tempfile::TempDir,
    owner: UnifiedRuntime,
    app: Router,
}

impl Running {
    /// The composition, its builder asked for the door or not as `door`
    /// says (`None`: the builder is not asked).
    async fn start(mob_id: &str, door: Option<bool>) -> Result<Self, BoxError> {
        Self::start_over(mob_id, door, state().decisions).await
    }

    /// [`Self::start`] with the Console's router built over `decisions`.
    async fn start_over(
        mob_id: &str,
        door: Option<bool>,
        decisions: crate::runtime::RuntimeDecisionState,
    ) -> Result<Self, BoxError> {
        let dir = tempfile::tempdir()?;
        let owner = composition(dir.path(), mob_id, door).await?;
        owner.mob_runtime().console_schedules().attach(
            ScheduleService::new(Arc::new(MemoryScheduleStore::default())),
            ScheduleFiringHostBinding::external_driver(),
        );
        let app = owner.build_console_json_router(decisions);
        Ok(Self {
            _dir: dir,
            owner,
            app,
        })
    }

    async fn stop(self) {
        let _ = self.owner.shutdown().await;
    }
}

/// What the read `tool` answers through the door, once the Console's own
/// answer for `method` stood still around it: both, to compare. The Console
/// is asked before the door and after it.
async fn settled_read(
    app: &Router,
    token: &str,
    tool: &str,
    arguments: Value,
    method: &str,
    params: Value,
) -> (Result<Value, Value>, Result<Value, Value>) {
    for _ in 0..100 {
        let before = console_door_answer(app, Some(token), method, params.clone()).await;
        let door = tool_answer(app, Some(token), tool, arguments.clone()).await;
        let after = console_door_answer(app, Some(token), method, params.clone()).await;
        if before == after {
            return (door, before);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{method} never answered the same twice in a row");
}

/// Whether a `meta/capabilities` result names the door among its feature
/// capabilities.
fn names_the_door(capabilities: &Value) -> bool {
    capabilities["feature_capabilities"]
        .as_array()
        .unwrap_or_else(|| panic!("feature capabilities: {capabilities}"))
        .iter()
        .any(|feature| feature.as_str() == Some("console_mcp"))
}

/// The `meta/capabilities` result of the composition's own RPC, as the
/// program that runs the gateway reads it.
async fn host_capabilities(owner: &UnifiedRuntime) -> Value {
    let answer = crate::rpc::handle_unified_rpc_json(
        owner,
        r#"{"jsonrpc":"2.0","id":1,"method":"meta/capabilities","params":{}}"#,
        Duration::from_secs(30),
        None,
        None,
    )
    .await;
    let answer: Value = serde_json::from_str(&answer).expect("the capabilities answer is JSON");
    assert!(answer["error"].is_null(), "{answer}");
    answer["result"].clone()
}

/// A composition serves the door only where its builder switched it on:
/// not when the builder was not asked, and not when it was told no. Where
/// it serves the door, and only there, its capabilities name it: the
/// Console's own answer and the answer of the composition's own RPC.
#[tokio::test]
async fn a_composition_serves_the_door_only_where_its_builder_switched_it_on() -> TestResult {
    let token = person_token();
    let first = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": initialize(REVISION),
    });
    for (mob_id, door, status) in [
        ("mcp-door-unasked", None, StatusCode::NOT_FOUND),
        ("mcp-door-off", Some(false), StatusCode::NOT_FOUND),
        ("mcp-door-on", Some(true), StatusCode::OK),
    ] {
        let running = Running::start(mob_id, door).await?;
        let (answered, _, body) =
            door_request(&running.app, Some(&token), DOOR, None, &first).await;
        assert_eq!(answered, status, "{mob_id}: {body}");
        let served = status == StatusCode::OK;
        let of_the_console =
            console_door_answer(&running.app, Some(&token), "meta/capabilities", json!({}))
                .await
                .map_err(|error| format!("the Console's capabilities: {error}"))?;
        assert_eq!(names_the_door(&of_the_console), served, "{mob_id}");
        assert_eq!(
            of_the_console["feature_capabilities"]
                .as_array()
                .expect("feature capabilities")
                .contains(&json!("console_mcp_personal")),
            served,
        );
        let of_the_host = host_capabilities(&running.owner).await;
        assert_eq!(names_the_door(&of_the_host), served, "{mob_id}");
        running.stop().await;
    }
    Ok(())
}

/// A side chat of `alpha` opened by the caller `token` through the
/// Console's own door: who the Console says opened it. A service opens a
/// shared one, which the Console lists to every caller, and it names who
/// opened it to the caller who did (and to those who administer access
/// rules it enforces, which these compositions have none of).
async fn side_chat_opened_by(app: &Router, token: &str) -> Result<String, BoxError> {
    let params = json!({ "source_member_id": "alpha", "agent_identity": SIDE_CHAT });
    for _ in 0..100 {
        let (status, answer) =
            console_answer(app, Some(token), "meta/fork_member", params.clone()).await;
        if status != StatusCode::OK {
            return Err(format!("the fork is answered {status}: {answer}").into());
        }
        // The runtime still settles the turn the agent was seeded with.
        if answer["error"]["data"]["kind"] == "fork_source_unavailable"
            && answer["error"]["data"]["cause"] == "running"
        {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        }
        if !answer["error"].is_null() {
            return Err(format!("the fork is refused: {answer}").into());
        }
        return answer["result"]["creator"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("the fork names who opened the side chat: {answer}").into());
    }
    Err("the agent the side chat is opened on never came to rest".into())
}

/// The labels of the agent `identity` as the Console's own door lists them
/// to `token`, once it lists the agent.
async fn listed_labels(app: &Router, token: &str, identity: &str) -> Value {
    for _ in 0..100 {
        let listed =
            console_door_answer(app, Some(token), "meta/console/list_identities", json!({}))
                .await
                .unwrap_or_else(|error| panic!("the agents are listed: {error}"));
        let labels = listed["identities"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|record| record["identity"] == identity)
            .map(|record| record["labels"].clone());
        if let Some(labels) = labels {
            return labels;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the Console never listed {identity}");
}

/// How many frames a timeline answer holds.
fn frame_count(timeline: &Result<Value, Value>) -> usize {
    timeline
        .as_ref()
        .ok()
        .and_then(|timeline| timeline["frames"].as_array())
        .map_or(0, Vec::len)
}

/// On a running composition every read answers each caller what the
/// Console's own door answers them: who they are, the agents, one agent's
/// status and timeline, its schedules and the approvals that wait, for a
/// signed-in person and for a service token.
///
/// The composition holds what tells an answer the door cut short from the
/// Console's: a second agent with frames of its own and more frames than a
/// read asks for (an argument the door did not hand on), and a side chat
/// whose creator the Console names to the caller who opened it and not to
/// the other (an answer taken before the Console's last step).
///
/// The two reads over the host's values are also asked with the selector
/// of every mob, which a running host answers: the same through both
/// doors.
#[tokio::test]
async fn on_a_running_composition_each_read_answers_what_the_console_answers() -> TestResult {
    let running = Running::start("mcp-door-reads", Some(true)).await?;
    let app = &running.app;
    let person = person_token();
    let robot = robot_token();

    let creator = side_chat_opened_by(app, &robot).await?;
    for (identity, content) in [("alpha", "One."), ("alpha", "Two."), ("beta", "Three.")] {
        let sent = console_door_answer(
            app,
            Some(&person),
            "meta/console/send",
            json!({
                "identity": identity,
                "content": content,
                "origin": "rows",
                "idempotency_key": format!("reads-{content}"),
            }),
        )
        .await;
        assert!(sent.is_ok(), "{sent:?}");
    }
    let created = console_door_answer(
        app,
        Some(&person),
        "meta/schedule/create",
        json!({ "identity": "alpha", "content": "report", "trigger": hourly() }),
    )
    .await;
    assert!(created.is_ok(), "{created:?}");

    // What the composition holds, as the Console's own door shows it.
    let to_its_creator = listed_labels(app, &robot, SIDE_CHAT).await;
    assert_eq!(
        to_its_creator[SIDE_CHAT_CREATOR_LABEL],
        json!(creator),
        "{to_its_creator}"
    );
    let to_another_caller = listed_labels(app, &person, SIDE_CHAT).await;
    assert!(
        to_another_caller[SIDE_CHAT_CREATOR_LABEL].is_null(),
        "{to_another_caller}"
    );
    let whole = console_door_answer(
        app,
        Some(&person),
        "meta/console/query_timeline",
        json!({ "identity": "alpha" }),
    )
    .await;
    assert!(frame_count(&whole) > 1, "{whole:?}");

    let mut reads: Vec<(&str, Value, &str, Value)> = tools_and_their_requests("alpha")
        .into_iter()
        .filter(|(tool, ..)| READS.contains(tool))
        .collect();
    reads.push((
        "meta_agent_status",
        json!({ "identity": SIDE_CHAT }),
        "meta/console/inspect_identity",
        json!({ "identity": SIDE_CHAT }),
    ));
    reads.push((
        "meta_read_timeline",
        json!({ "identity": "beta", "limit": 1 }),
        "meta/console/query_timeline",
        json!({ "identity": "beta", "limit": 1 }),
    ));
    for (caller, token) in [("a person", &person), ("a service", &robot)] {
        let mut answers = Vec::new();
        for (tool, arguments, method, params) in reads.clone() {
            let (door, console) = settled_read(app, token, tool, arguments, method, params).await;
            assert!(console.is_ok(), "{caller}, {method}: {console:?}");
            assert_eq!(door, console, "{caller}, {tool}");
            if tool == "meta_read_timeline" {
                assert_eq!(frame_count(&door), 1, "{caller}: {door:?}");
            }
            answers.push(door);
        }
        assert_eq!(answers.len(), READS.len() + 2);
        for (index, answer) in answers.iter().enumerate() {
            for other in &answers[index + 1..] {
                assert_ne!(answer, other, "{caller}: two reads, two answers");
            }
        }
    }
    // The selector of every mob on a host that runs: the two reads over
    // the host's values answer with it, the same through both doors.
    for (tool, method) in [
        ("meta_list_pending_approvals", "meta/gating/pending"),
        ("meta_read_timeline", "meta/console/query_timeline"),
    ] {
        let every_mob = json!({ "mobs": "*" });
        let (door, console) =
            settled_read(app, &person, tool, every_mob.clone(), method, every_mob).await;
        assert!(console.is_ok(), "{method}: {console:?}");
        assert_eq!(door, console, "{tool}");
    }
    running.stop().await;
    Ok(())
}

/// The audit rows of the Console's changes, oldest first, as `token` reads
/// them.
async fn audit_rows(app: &Router, token: &str) -> Vec<Value> {
    let read = console_door_answer(
        app,
        Some(token),
        "meta/console/audit",
        json!({ "limit": 500 }),
    )
    .await
    .unwrap_or_else(|error| panic!("the audit log answers: {error}"));
    read["records"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("the audit read lists rows: {read}"))
}

/// The phase of the one console schedule of `alpha`, as the Console's own
/// door lists it; none when it lists no schedule.
async fn listed_phase(app: &Router, token: &str) -> Option<Value> {
    let listed = console_door_answer(
        app,
        Some(token),
        "meta/schedule/list",
        json!({ "identity": "alpha" }),
    )
    .await
    .unwrap_or_else(|error| panic!("the schedules are listed: {error}"));
    let schedules = listed["schedules"]
        .as_array()
        .unwrap_or_else(|| panic!("a list of schedules: {listed}"));
    assert!(schedules.len() <= 1, "{listed}");
    schedules.first().map(|schedule| schedule["phase"].clone())
}

/// A schedule made through the door is the caller's own console schedule:
/// the Console lists it, and a pause, a resume and a delete through the
/// door are the Console's. Each change is in the Console's audit log under
/// the Console's method and the caller, as a change through the Console's
/// own door is.
#[tokio::test]
async fn a_schedule_made_through_the_door_is_paused_resumed_and_deleted_through_it() -> TestResult {
    let running = Running::start("mcp-door-schedules", Some(true)).await?;
    let app = &running.app;
    let token = person_token();
    assert_eq!(listed_phase(app, &token).await, None);

    let created = tool_answer(
        app,
        Some(&token),
        "meta_create_schedule",
        json!({
            "identity": "alpha",
            "content": "Post the morning summary.",
            "trigger": hourly(),
            "name": "Morning summary",
        }),
    )
    .await
    .map_err(|error| format!("the schedule is made: {error}"))?;
    let schedule_id = created["schedule_id"]
        .as_str()
        .ok_or("the schedule has an id")?
        .to_string();
    assert_eq!(created["identity"], "alpha", "{created}");
    assert_eq!(created["content"], "Post the morning summary.", "{created}");
    assert_eq!(created["phase"], "active", "{created}");
    assert_eq!(created["sender"], BOB, "{created}");
    assert_eq!(listed_phase(app, &token).await, Some(json!("active")));

    let named = json!({ "identity": "alpha", "schedule_id": schedule_id });
    let paused = tool_answer(app, Some(&token), "meta_pause_schedule", named.clone())
        .await
        .map_err(|error| format!("the schedule is paused: {error}"))?;
    assert_eq!(paused["phase"], "paused", "{paused}");
    assert_eq!(listed_phase(app, &token).await, Some(json!("paused")));

    let resumed = tool_answer(app, Some(&token), "meta_resume_schedule", named.clone())
        .await
        .map_err(|error| format!("the schedule is resumed: {error}"))?;
    assert_eq!(resumed["phase"], "active", "{resumed}");
    assert_eq!(listed_phase(app, &token).await, Some(json!("active")));

    let deleted = tool_answer(app, Some(&token), "meta_delete_schedule", named)
        .await
        .map_err(|error| format!("the schedule is deleted: {error}"))?;
    assert_eq!(deleted["deleted"], true, "{deleted}");
    assert_eq!(deleted["schedule_id"], json!(schedule_id), "{deleted}");
    assert_eq!(listed_phase(app, &token).await, None);

    let rows = audit_rows(app, &token).await;
    let methods: Vec<&str> = rows
        .iter()
        .map(|row| row["method"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        methods,
        [
            "meta/schedule/create",
            "meta/schedule/pause",
            "meta/schedule/resume",
            "meta/schedule/delete",
        ],
        "{rows:#?}"
    );
    for row in &rows {
        assert_eq!(row["actor"]["kind"], "person", "{row}");
        assert_eq!(row["actor"]["principal"], BOB, "{row}");
        assert_eq!(row["outcome"], "committed", "{row}");
    }
    running.stop().await;
    Ok(())
}

/// What an audit row says of its change: the row without its number and
/// its time.
fn audit_entry(row: &Value) -> Value {
    let mut entry = row.clone();
    if let Some(members) = entry.as_object_mut() {
        members.remove("seq");
        members.remove("at_ms");
    }
    entry
}

/// The audit rows once the log holds `count` of them: a row lands with its
/// change's answer, or shortly after it.
async fn audit_rows_once_there_are(app: &Router, token: &str, count: usize) -> Vec<Value> {
    for _ in 0..100 {
        let rows = audit_rows(app, token).await;
        if rows.len() >= count {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the audit log never held {count} rows");
}

/// On a read-only Console a change through the door is the Console's to
/// refuse and to record, as a change through its own door is. Each of the
/// four schedule changes is refused with the Console's own refusal and
/// leaves one row in the Console's audit log, the same row whichever door
/// the change came through. A send is no row of that log (its record is the
/// transcript): it is refused the same through both doors, and no frame is
/// kept. A name that is no tool of the door's never reaches the Console and
/// leaves the log as it was.
#[tokio::test]
async fn a_change_on_a_read_only_console_is_refused_and_recorded_by_the_console() -> TestResult {
    let mut decisions = state().decisions;
    decisions.console.read_only = true;
    let running = Running::start_over("mcp-door-read-only", Some(true), decisions).await?;
    let app = &running.app;
    let token = person_token();
    let mut recorded = audit_rows(app, &token).await.len();
    assert_eq!(recorded, 0, "nothing was changed yet");

    for (tool, arguments, method, params) in tools_and_their_requests("alpha") {
        if !WRITES.contains(&tool) {
            continue;
        }
        let console = console_door_answer(app, Some(&token), method, params).await;
        let refused = console
            .as_ref()
            .expect_err("a read-only Console refuses a change");
        assert_eq!(refused["data"]["kind"], "read_only", "{method}: {refused}");
        let door = tool_answer(app, Some(&token), tool, arguments).await;
        assert_eq!(door, console, "{tool}");
        if method == "meta/console/send" {
            continue;
        }
        let rows = audit_rows_once_there_are(app, &token, recorded + 2).await;
        assert_eq!(
            rows.len(),
            recorded + 2,
            "{tool}: one row for each door: {rows:#?}"
        );
        let (of_the_console, of_the_door) = (&rows[recorded], &rows[recorded + 1]);
        assert_eq!(of_the_console["method"], method, "{of_the_console}");
        assert_eq!(of_the_console["outcome"], "refused", "{of_the_console}");
        assert_eq!(of_the_console["kind"], "read_only", "{of_the_console}");
        assert_eq!(
            of_the_console["actor"]["principal"], BOB,
            "{of_the_console}"
        );
        assert_eq!(
            audit_entry(of_the_door),
            audit_entry(of_the_console),
            "{tool}"
        );
        recorded += 2;
    }
    assert_eq!(
        recorded, 8,
        "four schedule changes, each through both doors"
    );
    assert!(
        inputs(app, &token)
            .await
            .iter()
            .all(|frame| frame["payload"]["idempotency_key"] != "rows-1"),
        "the refused send left no frame"
    );

    for name in APPROVALS
        .iter()
        .copied()
        .chain(["meta_decide_approval", "meta/schedule/create"])
    {
        let answer = door_answer(
            app,
            Some(&token),
            "tools/call",
            json!({ "name": name, "arguments": { "identity": "alpha", "schedule_id": "sched-1" } }),
        )
        .await;
        assert!(answer["result"].is_null(), "{name}: {answer}");
        assert!(answer["error"]["code"].is_number(), "{name}: {answer}");
    }
    assert_eq!(
        audit_rows(app, &token).await.len(),
        recorded,
        "a name that is no tool leaves no row"
    );
    running.stop().await;
    Ok(())
}

/// The `user_input` frames of `alpha` that sends left (not the copies a
/// read of the session's history adds), oldest first, as the Console's own
/// door shows them to `token`.
async fn inputs(app: &Router, token: &str) -> Vec<Value> {
    let timeline = console_door_answer(
        app,
        Some(token),
        "meta/console/query_timeline",
        json!({ "identity": "alpha", "limit": 500 }),
    )
    .await
    .unwrap_or_else(|error| panic!("the timeline is read: {error}"));
    timeline["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|frame| {
            frame["kind"] == "user_input" && frame["source"]["kind"] != "session_history"
        })
        .cloned()
        .collect()
}

/// Serve the runtime's own Console on loopback. The standard client handles
/// initialization, discovery and tool calls, including their HTTP transport.
async fn standard_client(
    servers: &mut tokio::task::JoinSet<std::io::Result<()>>,
    owner: &UnifiedRuntime,
    token: &str,
) -> Result<meerkat_mcp::McpConnection, BoxError> {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let url = format!("http://{}{DOOR}", listener.local_addr()?);
    let app = owner.build_console_json_router(state().decisions);
    let (_, who) = console_answer(&app, Some(token), "meta/console/whoami", json!({})).await;
    let scope = who["result"]["caller_scope"]
        .as_str()
        .ok_or("operator not signed in")?;
    let issue_url = format!("http://{}/console/mcp/token", listener.local_addr()?);
    servers.spawn(async move { axum::serve(listener, app).await });
    let issued = reqwest::Client::new()
        .post(issue_url)
        .bearer_auth(token)
        .header("x-meerkat-console", "personal-mcp")
        .json(&json!({"action":"issue","expected_caller_scope":scope}))
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(issued.headers()[header::CACHE_CONTROL], "no-store");
    let response: Value = issued.json().await?;
    let token = response["token"].as_str().ok_or("no personal token")?;
    let config = meerkat_core::McpServerConfig::streamable_http(
        "console",
        url,
        [("Authorization".to_owned(), format!("Bearer {token}"))].into(),
    );
    let (client, tools) = meerkat_mcp::McpConnection::connect_and_enumerate(&config).await?;
    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "meta_list_agents",
            "meta_read_timeline",
            "meta_send_message",
            "meta_whoami"
        ]
    );
    Ok(client)
}

/// Decode the structured MCP answer, not a rendering of its text blocks.
async fn standard_call<T: serde::de::DeserializeOwned>(
    client: &meerkat_mcp::McpConnection,
    name: &str,
    args: Value,
) -> Result<T, BoxError> {
    #[derive(serde::Deserialize)]
    struct Answer<T> {
        result: T,
    }
    let blocks = client.call_tool(name, &args).await?;
    let [block] = blocks.as_slice() else {
        return Err(format!("{name}: expected one structured answer").into());
    };
    let data = block.structured_data().ok_or("missing structured answer")?;
    Ok(serde_json::from_str::<Answer<T>>(data.get())?.result)
}

/// The isolated host supplies its usual signed-in test person and local
/// member. This exercises the Console's projected frames, not browser pixels
/// or a deployment's sign-in flow.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standard_client_follows_an_operators_send_to_its_reply() -> TestResult {
    use crate::console_aggregator::{
        ConsoleActorKind, ConsoleFrameStatus, ConsoleIdentityRecord, ConsoleInteractionAccepted,
        ConsoleSender, ConsoleTimelinePage, ConsoleTurnOrigin,
    };

    #[derive(serde::Deserialize)]
    struct Roster {
        identities: Vec<ConsoleIdentityRecord>,
    }
    #[derive(serde::Deserialize)]
    struct OperatorInput {
        sender: ConsoleSender,
        origin: String,
        origin_kind: ConsoleTurnOrigin,
        content: String,
    }

    let mut running = Running::start("mcp-standard-client", None).await?;
    let person = person_token();
    assert_eq!(
        door_status(
            &running.app,
            Some(&person),
            "POST",
            Some("application/json"),
            "{}"
        )
        .await,
        StatusCode::NOT_FOUND
    );
    running.owner.serve_console_mcp(true);
    let mut servers = tokio::task::JoinSet::new();
    let client = standard_client(&mut servers, &running.owner, &person).await?;
    let who: Value = standard_call(&client, "meta_whoami", json!({})).await?;
    assert_eq!(who["actor"]["principal"], BOB);
    let scope = who["caller_scope"]
        .as_str()
        .ok_or("missing operator scope")?;
    assert!(!scope.is_empty());
    let roster: Roster = standard_call(&client, "meta_list_agents", json!({})).await?;
    let agent = roster
        .identities
        .iter()
        .find(|record| record.identity == "alpha" && record.addressable)
        .ok_or("the local member is not addressable")?;
    let send = |key: &str| {
        json!({
            "identity": agent.identity, "content": "Status, please.",
            "expected_caller_scope": scope, "idempotency_key": key,
        })
    };
    let accepted: ConsoleInteractionAccepted =
        standard_call(&client, "meta_send_message", send("operator-send")).await?;
    assert_eq!(accepted.identity, agent.identity);
    assert!(!accepted.interaction_id.is_empty());
    let query = json!({ "identity": agent.identity, "limit": 500 });
    // The member already has a seeded turn with the same deterministic
    // reply. Only this admission's completed answer can satisfy the wait.
    let page = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let page: ConsoleTimelinePage =
                standard_call(&client, "meta_read_timeline", query.clone()).await?;
            if page.frames.iter().any(|frame| {
                frame.identity == accepted.identity
                    && frame.interaction_id.as_deref() == Some(accepted.interaction_id.as_str())
                    && frame.status == ConsoleFrameStatus::Completed
                    && matches!(
                        frame.kind.as_str(),
                        "text_complete" | "run_completed" | "interaction_complete"
                    )
                    && (frame.payload["text"] == "ok" || frame.payload["result"] == "ok")
            }) {
                break Ok::<_, BoxError>(page);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "no completed reply for the admitted interaction")??;
    let input = page
        .frames
        .into_iter()
        .find(|frame| frame.id == accepted.input_frame_id)
        .ok_or("the admission's input is missing from the Console view")?;
    assert_eq!(input.kind, "user_input");
    assert_eq!(input.identity, accepted.identity);
    assert_eq!(
        input.interaction_id.as_deref(),
        Some(accepted.interaction_id.as_str())
    );
    let projected: OperatorInput = serde_json::from_value(input.payload)?;
    assert_eq!(projected.content, "Status, please.");
    assert_eq!(projected.origin, "mcp");
    assert_eq!(projected.origin_kind, ConsoleTurnOrigin::Operator);
    assert_eq!(projected.sender.kind, ConsoleActorKind::Person);
    assert_eq!(projected.sender.display_name.as_deref(), Some(BOB));
    assert_eq!(projected.sender.caller_scope, scope);
    client.close().await?;
    servers.shutdown().await;

    // Same runtime and signed-in caller, now on the Console built with the
    // existing deny-by-default rules. A transport error is not a refusal.
    running
        .owner
        .set_access_controller(console_with_rules().access.ok_or("missing rules")?);
    let denied = standard_client(&mut servers, &running.owner, &person).await?;
    let error = denied
        .call_tool("meta_send_message", &send("operator-denied"))
        .await
        .expect_err("the operator has no send permission");
    let meerkat_mcp::McpError::ToolCallFailed { reason, .. } = error else {
        return Err("expected a tool refusal, not a transport failure".into());
    };
    let refusal: Value = serde_json::from_str(&reason)?;
    assert_eq!(refusal["error"]["data"]["kind"], "access_denied");
    assert_eq!(refusal["error"]["data"]["resource"], agent.identity);
    denied.close().await?;
    servers.shutdown().await;
    let visible = inputs(&running.app, &person).await;
    assert!(
        visible
            .iter()
            .any(|frame| frame["id"] == accepted.input_frame_id)
    );
    assert!(
        visible
            .iter()
            .all(|frame| frame["payload"]["idempotency_key"] != "operator-denied")
    );
    running.stop().await;
    Ok(())
}

/// A message sent through the door is the caller's own Console send: its
/// frame names the caller as its sender and says it came by MCP, and its
/// kind is an operator's, which the door fills in where the call names
/// none, so that the Console page shows who sent it. The caller's
/// idempotency key is the send's: the same key again is the same send.
/// Without a key each call is a send of its own, under a key the door makes
/// for it.
#[tokio::test]
async fn a_message_sent_through_the_door_is_the_callers_and_says_it_came_by_mcp() -> TestResult {
    let running = Running::start("mcp-door-sends", Some(true)).await?;
    let app = &running.app;
    let token = person_token();

    let keyed = json!({
        "identity": "alpha",
        "content": "Status, please.",
        "idempotency_key": "door-send-1",
    });
    let sent = tool_answer(app, Some(&token), "meta_send_message", keyed.clone())
        .await
        .map_err(|error| format!("the message is sent: {error}"))?;
    let interaction = sent["interaction_id"]
        .as_str()
        .ok_or("the send names its interaction")?
        .to_string();
    assert_eq!(sent["identity"], "alpha", "{sent}");
    let again = tool_answer(app, Some(&token), "meta_send_message", keyed)
        .await
        .map_err(|error| format!("the same message is sent again: {error}"))?;
    assert_eq!(again["interaction_id"], json!(interaction), "{again}");

    let frames = inputs(app, &token).await;
    let of_the_key: Vec<&Value> = frames
        .iter()
        .filter(|frame| frame["payload"]["idempotency_key"] == "door-send-1")
        .collect();
    assert_eq!(of_the_key.len(), 1, "one send: {frames:#?}");
    let frame = of_the_key[0];
    assert_eq!(frame["interaction_id"], json!(interaction), "{frame}");
    assert_eq!(frame["payload"]["content"], "Status, please.", "{frame}");
    assert_eq!(frame["payload"]["origin"], "mcp", "{frame}");
    assert_eq!(frame["payload"]["origin_kind"], "operator", "{frame}");
    assert_eq!(frame["payload"]["sender"]["kind"], "person", "{frame}");
    assert_eq!(frame["payload"]["sender"]["display_name"], BOB, "{frame}");

    let unkeyed = json!({ "identity": "alpha", "content": "And again." });
    let mut interactions = Vec::new();
    for _ in 0..2 {
        let sent = tool_answer(app, Some(&token), "meta_send_message", unkeyed.clone())
            .await
            .map_err(|error| format!("a message with no key is sent: {error}"))?;
        interactions.push(sent["interaction_id"].clone());
    }
    assert_ne!(interactions[0], interactions[1], "two sends");
    let frames = inputs(app, &token).await;
    let keys: Vec<&str> = frames
        .iter()
        .filter(|frame| frame["payload"]["content"] == "And again.")
        .map(|frame| {
            assert_eq!(frame["payload"]["origin"], "mcp", "{frame}");
            frame["payload"]["idempotency_key"]
                .as_str()
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(keys.len(), 2, "two sends: {frames:#?}");
    assert!(keys.iter().all(|key| !key.is_empty()), "{keys:?}");
    assert_ne!(keys[0], keys[1], "each send under a key of its own");
    running.stop().await;
    Ok(())
}

/// A send through the door is recorded as come by MCP whatever origin the
/// call names. A kind the call names stays the call's, and the Console's to
/// judge: the door fills in an operator's only where the call names none.
/// The kind of an operator's probe is carried, and a kind kept for
/// Meerkat's own emitters is refused as the Console's own door refuses it,
/// and nothing is sent.
#[tokio::test]
async fn a_send_through_the_door_says_mcp_whatever_origin_the_call_names() -> TestResult {
    let running = Running::start("mcp-door-origins", Some(true)).await?;
    let app = &running.app;
    let token = person_token();

    let sent = tool_answer(
        app,
        Some(&token),
        "meta_send_message",
        json!({
            "identity": "alpha",
            "content": "Still there?",
            "origin": "console",
            "origin_kind": "operator_probe",
            "idempotency_key": "door-origin-1",
        }),
    )
    .await
    .map_err(|error| format!("the message is sent: {error}"))?;
    let frames = inputs(app, &token).await;
    let frame = frames
        .iter()
        .find(|frame| frame["payload"]["idempotency_key"] == "door-origin-1")
        .ok_or("the send left its frame")?;
    assert_eq!(frame["interaction_id"], sent["interaction_id"], "{frame}");
    assert_eq!(frame["payload"]["origin"], "mcp", "{frame}");
    assert_eq!(frame["payload"]["origin_kind"], "operator_probe", "{frame}");

    let reserved = json!({
        "identity": "alpha",
        "content": "As a schedule.",
        "origin_kind": "scheduler",
        "idempotency_key": "door-origin-2",
    });
    let mut as_the_door_sends_it = reserved.clone();
    as_the_door_sends_it["origin"] = json!("mcp");
    let console =
        console_door_answer(app, Some(&token), "meta/console/send", as_the_door_sends_it).await;
    let door = tool_answer(app, Some(&token), "meta_send_message", reserved).await;
    assert!(console.is_err(), "{console:?}");
    assert_eq!(door, console);
    let frames = inputs(app, &token).await;
    assert!(
        frames
            .iter()
            .all(|frame| frame["payload"]["idempotency_key"] != "door-origin-2"),
        "{frames:#?}"
    );
    running.stop().await;
    Ok(())
}

/// On a host that serves two mobs the door hands each call to the host's
/// mob resolver as the Console's own door does: a call that names the
/// second mob is resolved for it, a call that names none never is, and a
/// mob the host does not have is refused as the Console refuses it. The
/// mob a call names is handed on for a tool whose schema does not name it
/// too: the list of agents, which the Console serves for the launch mob
/// alone, is refused the second mob, and who the caller is, the host's own
/// answer, is the same with it.
#[tokio::test]
async fn a_call_is_served_for_the_mob_it_names() -> TestResult {
    let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
    let launch = composition(dirs[0].path(), "mcp-door-launch", None).await?;
    let second = composition(dirs[1].path(), "mcp-door-second", None).await?;
    let second_mob = second.mob_runtime().mob_id().as_str().to_string();
    let resolver = launch
        .mob_resolver()
        .serving_a_second_mob_in_tests(&second.mob_resolver());
    let app = with_the_door(ConsoleJsonState {
        runtime: Some(launch.mob_runtime().clone()),
        module_runtime: Some(launch.module_runtime_handle()),
        ..state()
    })
    .layer(axum::Extension(resolver.clone()));
    let token = person_token();
    // How many mobs the resolver has resolved, and the mobs it resolved
    // since it had resolved `seen` of them (none for a request that names
    // no mob).
    let resolved = || resolver.resolved_for_in_tests().len();
    let resolved_since = |seen: usize| -> Vec<Option<String>> {
        resolver
            .resolved_for_in_tests()
            .into_iter()
            .skip(seen)
            .map(|mob| mob.map(|mob| mob.as_str().to_string()))
            .collect()
    };

    let mut answers = Vec::new();
    for mob in [None, Some(second_mob.as_str()), Some("mcp-door-nowhere")] {
        let mut named = json!({ "identity": "alpha" });
        if let Some(mob) = mob {
            named["mob_id"] = json!(mob);
        }
        let seen = resolved();
        let console = console_door_answer(
            &app,
            Some(&token),
            "meta/console/inspect_identity",
            named.clone(),
        )
        .await;
        let for_the_console = resolved_since(seen);
        let seen = resolved();
        let door = tool_answer(&app, Some(&token), "meta_agent_status", named).await;
        let for_the_door = resolved_since(seen);
        assert_eq!(door, console, "{mob:?}");
        assert_eq!(for_the_door, for_the_console, "{mob:?}");
        assert_eq!(
            for_the_door
                .iter()
                .any(|resolved| resolved.as_deref() == Some(second_mob.as_str())),
            mob == Some(second_mob.as_str()),
            "{mob:?}: {for_the_door:?}"
        );
        answers.push(door);
    }
    assert!(answers[2].is_err(), "{:?}", answers[2]);
    assert_ne!(
        answers[1], answers[2],
        "the second mob is no mob the host does not have"
    );

    let of_the_second = json!({ "mob_id": second_mob });
    let launch_list = console_door_answer(
        &app,
        Some(&token),
        "meta/console/list_identities",
        json!({}),
    )
    .await;
    let console = console_door_answer(
        &app,
        Some(&token),
        "meta/console/list_identities",
        of_the_second.clone(),
    )
    .await;
    let door = tool_answer(
        &app,
        Some(&token),
        "meta_list_agents",
        of_the_second.clone(),
    )
    .await;
    assert!(console.is_err(), "{console:?}");
    assert_ne!(console, launch_list, "the list is the launch mob's alone");
    assert_eq!(door, console);

    let unnamed = console_door_answer(&app, Some(&token), "meta/console/whoami", json!({})).await;
    let console = console_door_answer(
        &app,
        Some(&token),
        "meta/console/whoami",
        of_the_second.clone(),
    )
    .await;
    let door = tool_answer(&app, Some(&token), "meta_whoami", of_the_second).await;
    assert!(console.is_ok(), "{console:?}");
    assert_eq!(
        console, unnamed,
        "a mob selects nothing of who the caller is"
    );
    assert_eq!(door, console);

    let _ = launch.shutdown().await;
    let _ = second.shutdown().await;
    Ok(())
}

/// A runtime told after its build, as the bundled gateways tell it at
/// launch, serves the door on the routers it builds from then on, and says
/// so. Told no again, the routers it builds after that have no door.
#[tokio::test]
async fn a_runtime_told_after_its_build_serves_the_door_from_then_on() -> TestResult {
    let mut running = Running::start("mcp-door-told", None).await?;
    let token = person_token();
    let first = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": initialize(REVISION),
    });
    assert!(!running.owner.serves_console_mcp());

    running.owner.serve_console_mcp(true);
    assert!(running.owner.serves_console_mcp());
    let told = running.owner.build_console_json_router(state().decisions);
    let (status, _, body) = door_request(&told, Some(&token), DOOR, None, &first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(names_the_door(&host_capabilities(&running.owner).await));

    running.owner.serve_console_mcp(false);
    assert!(!running.owner.serves_console_mcp());
    let untold = running.owner.build_console_json_router(state().decisions);
    let (status, _, body) = door_request(&untold, Some(&token), DOOR, None, &first).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!names_the_door(&host_capabilities(&running.owner).await));
    running.stop().await;
    Ok(())
}

async fn manage_personal(
    app: &Router,
    login: &str,
    scope: &str,
    action: &str,
    site: &str,
) -> (StatusCode, Value) {
    manage_request(app, login, scope, json!({"action":action}), site).await
}

#[tokio::test]
async fn personal_mcp_is_local_rotatable_revocable_and_bound_to_login() {
    let (_dir, fences) = durable_fences();
    let mut console = state();
    console.session_fences = fences;
    let app = with_the_door(console);
    let login = person_token();
    let (_, who) = console_answer(&app, Some(&login), "meta/console/whoami", json!({})).await;
    let scope = who["result"]["caller_scope"]
        .as_str()
        .expect("signed-in person");
    let issue = || manage_personal(&app, &login, scope, "issue", "same-origin");
    let list = json!({"jsonrpc":"2.0", "id":2, "method":"tools/list", "params":{}});
    for (other, expected, site, status) in [
        (robot_token(), scope, "same-origin", StatusCode::FORBIDDEN),
        (
            login.clone(),
            "different",
            "same-origin",
            StatusCode::CONFLICT,
        ),
        (login.clone(), scope, "cross-site", StatusCode::FORBIDDEN),
        (
            token(super::console_token_lapse_tests::human_claims(), None),
            scope,
            "same-origin",
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            manage_personal(&app, &other, expected, "issue", site)
                .await
                .0,
            status
        );
    }
    let (status, first) = issue().await;
    assert_eq!(status, StatusCode::OK);
    let pat = first["token"].as_str().expect("issued");
    assert!(pat.starts_with("mcp_pat_") && pat != login);
    let expiry = first["expires_at"].as_u64().expect("bounded lifetime");
    assert!(expiry > now_seconds() && expiry <= now_seconds() + 3600);
    let (_, view) = manage_personal(&app, &login, scope, "status", "same-origin").await;
    assert_eq!(view, json!({"expires_at": expiry}));
    assert_eq!(
        manage_personal(&app, pat, scope, "issue", "same-origin")
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        console_answer(&app, Some(pat), "meta/console/whoami", json!({}))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        door_request(&with_the_door(state()), Some(pat), DOOR, None, &list)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        door_request(&app, Some(pat), DOOR, None, &list).await.0,
        StatusCode::OK
    );
    for tool in [
        "meta_create_schedule",
        "meta_list_pending_approvals",
        "meta/gating/decide",
    ] {
        let answer = door_answer(
            &app,
            Some(pat),
            "tools/call",
            json!({"name":tool, "arguments":{}}),
        )
        .await;
        assert!(answer["error"].is_object());
    }
    // Distinct verified subjects can share a principal. A different subject
    // cannot view or revoke this person's grant even using the same email.
    let mut claims = super::console_token_lapse_tests::human_claims();
    claims["sub"] = json!("another-subject");
    let other = token(claims, Some(now_seconds() + 600));
    let (_, other_who) = console_answer(&app, Some(&other), "meta/console/whoami", json!({})).await;
    let other_scope = other_who["result"]["caller_scope"]
        .as_str()
        .expect("other person");
    assert_ne!(other_scope, scope);
    assert_eq!(
        manage_personal(&app, &other, scope, "revoke", "same-origin")
            .await
            .0,
        StatusCode::CONFLICT,
    );
    for action in ["status", "revoke"] {
        assert_eq!(
            manage_personal(&app, &other, other_scope, action, "same-origin").await,
            (StatusCode::OK, json!({"expires_at":null})),
        );
    }
    assert_eq!(
        door_request(&app, Some(pat), DOOR, None, &list).await.0,
        StatusCode::OK,
    );
    let (_, second) = issue().await;
    let next = second["token"].as_str().expect("rotated");
    // Check rotation without including either token in a failure message.
    let rotated = pat != next;
    assert!(rotated, "expected a new token after rotation");
    assert_eq!(
        door_request(&app, Some(pat), DOOR, None, &list).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        door_request(&app, Some(next), DOOR, None, &list).await.0,
        StatusCode::OK
    );
    let (_, revoked) = manage_personal(&app, &login, scope, "revoke", "same-origin").await;
    assert_eq!(revoked, json!({"expires_at":null}));
    assert_eq!(
        door_request(&app, Some(next), DOOR, None, &list).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, last) = issue().await;
    let last = last["token"].as_str().expect("reissued");
    let (status, signed_out) =
        console_answer(&app, Some(&login), "meta/console/sign_out", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(signed_out["error"].is_null());
    assert_eq!(
        door_request(&app, Some(last), DOOR, None, &list).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn personal_mcp_denies_open_read_only_shared_and_unmounted_consoles() {
    let login = person_token();
    let mut open = state();
    open.decisions.console.require_app_auth = false;
    let mut read_only = state();
    read_only.decisions.console.read_only = true;
    let mut shared = state();
    shared.decisions.trusted_oidc.shared_account_tokens = true;
    for app in [
        console_json_router_with_state(state()),
        with_the_door(open),
        with_the_door(read_only),
        with_the_door(shared),
    ] {
        let (status, body) = manage_personal(&app, &login, "scope", "issue", "same-origin").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.get("token").is_none());
    }
}

#[test]
fn delegated_verification_expires_and_is_invalidated_by_lease_drop() {
    let console = state();
    let now = std::time::SystemTime::now();
    let issued = now
        .duration_since(std::time::UNIX_EPOCH)
        .expect("epoch")
        .as_secs();
    let expiry = issued + 120;
    let signed = token(
        super::console_token_lapse_tests::human_claims(),
        Some(expiry),
    );
    let resolved = crate::runtime::resolve_authorized_console_caller_from_token(
        &console.decisions,
        &console.session_fences,
        &signed,
    )
    .expect("signed in");
    let grant = std::sync::Arc::new(());
    let (caller, valid_until) = resolved
        .personal_mcp(std::sync::Arc::downgrade(&grant), [0; 32], now)
        .expect("grant");
    assert_eq!(valid_until, expiry);
    assert!(caller.verification.current_at(now).is_some());
    assert!(
        caller
            .verification
            .current_at(std::time::UNIX_EPOCH + Duration::from_secs(expiry))
            .is_none()
    );
    assert!(
        console
            .session_fences
            .observe_current_human(caller.human.as_ref().expect("person"))
            .is_err()
    );
    drop(grant);
    assert!(caller.verification.current_at(now).is_none());

    let longer_login = token(
        super::console_token_lapse_tests::human_claims(),
        Some(issued + 7200),
    );
    let longer = crate::runtime::resolve_authorized_console_caller_from_token(
        &console.decisions,
        &console.session_fences,
        &longer_login,
    )
    .expect("signed in");
    let grant = std::sync::Arc::new(());
    let (_, capped) = longer
        .personal_mcp(std::sync::Arc::downgrade(&grant), [1; 32], now)
        .expect("grant");
    assert_eq!(capped, issued + 3600);
}

async fn pat_status(app: &Router, pat: &str) -> StatusCode {
    door_request(
        app,
        Some(pat),
        DOOR,
        None,
        &json!({
            "jsonrpc":"2.0", "id":1, "method":"tools/list", "params":{},
        }),
    )
    .await
    .0
}

#[tokio::test]
async fn named_tokens_are_independent_durable_and_fenced() -> TestResult {
    use crate::auth::session_fence::ConsoleSessionFences;
    let (dir, fences) = durable_fences();
    let mut console = state();
    console.session_fences = fences.clone();
    let app = with_the_door(console);
    let revision = fences.revision();
    let login = person_token();
    let first = create_personal(&app, &login, &["agents_read"], json!({"kind":"never"})).await;
    let second = create_personal(
        &app,
        &login,
        &["messages_send"],
        json!({"kind":"duration","seconds":86400}),
    )
    .await;
    assert_eq!(
        fences.revision(),
        revision,
        "issuance must not invalidate unrelated logins"
    );
    let pat = first["token"].as_str().expect("first credential");
    let other = second["token"].as_str().expect("second credential");
    assert!(first["expires_at"].is_null());
    assert_eq!(
        second["expires_at"].as_u64(),
        second["created_at"].as_u64().map(|n| n + 86400)
    );
    let record = std::fs::read_to_string(fences.path().expect("durable"))?;
    for (token, created, permission) in [
        (pat, &first, "agents_read"),
        (other, &second, "messages_send"),
    ] {
        let me = tool_answer(&app, Some(token), "meta_whoami", json!({}))
            .await
            .unwrap();
        assert_eq!(me["token_id"], created["id"]);
        assert_eq!(me.get("token_expires_at"), created.get("expires_at"));
        assert_eq!(me["token_permissions"], json!([permission]));
        assert!(!me.to_string().contains(token));
    }
    for secret in [pat, other, &login, "mcp-rows"] {
        assert!(!record.contains(secret));
    }
    assert!(
        listed_names(&app, Some(pat))
            .await
            .iter()
            .any(|name| name == "meta_list_agents")
    );
    assert!(
        !listed_names(&app, Some(pat))
            .await
            .iter()
            .any(|name| name == "meta_send_message")
    );
    assert!(
        !listed_names(&app, Some(other))
            .await
            .iter()
            .any(|name| name == "meta_list_agents")
    );
    let denied = door_answer(
        &app,
        Some(pat),
        "tools/call",
        json!({"name":"meta_send_message","arguments":{"identity":"alpha","content":"denied"}}),
    )
    .await;
    assert_eq!(denied["error"]["data"]["kind"], "token_scope");
    let (status, list) = management(&app, &login, json!({"action":"list"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["durable"], true);
    let tokens = list["tokens"].as_array().expect("inventory");
    assert_eq!(tokens.len(), 2);
    assert!(
        tokens
            .iter()
            .all(|row| row["last_used_at"].is_number() && row["status"] == "active")
    );
    assert!(!list.to_string().contains("mcp_pat_"));
    assert!(!super::console_sign_out_tests::accepted(&app, pat).await);
    assert_eq!(
        manage_request(&app, pat, "test", json!({"action":"list"}), "same-origin")
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );

    let mut claims = super::console_token_lapse_tests::human_claims();
    claims["sub"] = json!("different-person");
    let stranger = token(claims, Some(now_seconds() + 120));
    assert_eq!(
        management(&app, &stranger, json!({"action":"list"}))
            .await
            .1["tokens"],
        json!([])
    );
    let revoke = json!({"action":"revoke_named","id":first["id"]});
    assert_eq!(
        management(&app, &stranger, revoke.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, out) = console_answer(&app, Some(&login), "meta/console/sign_out", json!({})).await;
    assert!(out["error"].is_null());
    drop(app);
    let reopen = || -> Result<ConsoleJsonState, BoxError> {
        let mut console = state();
        console.session_fences = ConsoleSessionFences::open_in_state_dir(dir.path())?;
        Ok(console)
    };
    let mut untrusted = reopen()?;
    untrusted.decisions.trusted_oidc.audience = "different".to_string();
    assert_eq!(
        pat_status(&with_the_door(untrusted), pat).await,
        StatusCode::UNAUTHORIZED
    );
    let mut removed = reopen()?;
    removed.decisions.auth.email_allowlist = vec!["another@example.com".into()];
    assert_eq!(
        pat_status(&with_the_door(removed), pat).await,
        StatusCode::UNAUTHORIZED
    );
    let app = with_the_door(reopen()?);
    assert_eq!(pat_status(&app, pat).await, StatusCode::OK);
    let fresh = login_token(Some("new-login"), now_seconds());
    assert_eq!(management(&app, &fresh, revoke).await.0, StatusCode::OK);
    let console = reopen()?;
    let fences = console.session_fences.clone();
    let app = with_the_door(console);
    assert_eq!(pat_status(&app, pat).await, StatusCode::UNAUTHORIZED);
    assert_eq!(pat_status(&app, other).await, StatusCode::OK);
    fences.revoke_sessions(BOB, std::time::SystemTime::now())?;
    assert_eq!(pat_status(&app, other).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        pat_status(&with_the_door(reopen()?), other).await,
        StatusCode::UNAUTHORIZED
    );
    Ok(())
}

#[tokio::test]
async fn expiry_is_explicit_and_never_is_not_a_sentinel() {
    let console = state();
    let grants = super::mcp_tokens::Grants::default();
    let app = with_the_door(console.clone());
    let login = person_token();
    for invalid in [
        Value::Null,
        json!({}),
        json!({"kind":"never","seconds":1}),
        json!({"kind":"duration","seconds":0}),
        json!({"kind":"duration","seconds":u64::MAX}),
        json!({"kind":"at","epoch_seconds":now_seconds()-1}),
    ] {
        let response = management(&app,&login,json!({"action":"create","name":"bad","permissions":["agents_read"],"expiration":invalid})).await;
        assert!(response.0.is_client_error() && response.1.get("token").is_none());
    }
    for permissions in [
        json!([]),
        json!(["admin"]),
        json!(["agents_read", "not_a_scope"]),
    ] {
        assert!(management(&app,&login,json!({"action":"create","name":"invalid","permissions":permissions,"expiration":{"kind":"never"}})).await.0.is_client_error());
    }
    let at = now_seconds() + 600;
    let custom = create_personal(
        &app,
        &login,
        &["agents_read"],
        json!({"kind":"at","epoch_seconds":at}),
    )
    .await;
    let never = create_personal(&app, &login, &["agents_read"], json!({"kind":"never"})).await;
    assert_eq!(custom["expires_at"], at);
    let check = |value: &Value| {
        console
            .resolve_mcp_caller(&grants, value["token"].as_str().expect("issued"))
            .expect("valid")
            .0
            .verification
            .expect("verification")
    };
    let finite = check(&custom);
    let indefinite = check(&never);
    let time = |seconds| std::time::UNIX_EPOCH + Duration::from_secs(seconds);
    assert!(finite.current_at(time(at - 1)).is_some());
    assert!(finite.current_at(time(at)).is_none());
    assert!(
        indefinite
            .current_at(time(at + 86400 * 365 * 100))
            .is_some()
    );
    assert!(indefinite.refused_from().is_none());
    let _ = management(
        &app,
        &login,
        json!({"action":"revoke_named","id":never["id"]}),
    )
    .await;
    assert!(indefinite.current_at(time(at)).is_none());
}

#[tokio::test]
async fn scoped_mcp_rechecks_a_bearer_after_reading_the_body() {
    use tower::ServiceExt as _;

    let app = with_the_door(state());
    let login = person_token();
    let grant = create_personal(&app, &login, &["agents_read"], json!({"kind":"never"})).await;
    let token = grant["token"].as_str().expect("token").to_owned();
    assert_eq!(pat_status(&app, &token).await, StatusCode::OK);

    // Polling the body happens after initial admission. Revoke at that
    // precise point, with no delay or scheduling race.
    let manager = app.clone();
    let body = axum::body::Body::from_stream(futures::stream::once(async move {
        let (status, _) = management(
            &manager,
            &login,
            json!({"action":"revoke_named","id":grant["id"]}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        Ok::<_, std::convert::Infallible>(
            json!({
                "jsonrpc":"2.0","id":7,"method":"tools/call",
                "params":{"name":"meta_list_agents","arguments":{}}
            })
            .to_string(),
        )
    }));
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(DOOR)
        .header(header::HOST, "localhost")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("MCP-Protocol-Version", REVISION)
        .body(body)
        .expect("delayed request");
    let response = app.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
    assert_eq!(pat_status(&app, &token).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn streamable_http_rejects_foreign_origins_and_can_answer_with_sse() {
    use tower::ServiceExt as _;
    let app = with_the_door(state());
    for origin in [
        "https://other.invalid",
        "null",
        "https://localhost/path",
        "http://localhost",
    ] {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(DOOR)
            .header(header::HOST, "localhost")
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "text/event-stream, application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", person_token()))
            .body(axum::body::Body::from(
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":initialize(REVISION)})
                    .to_string(),
            ))
            .expect("request");
        let answer = app.clone().oneshot(request).await.expect("response");
        if origin == "http://localhost" {
            assert_eq!(answer.status(), StatusCode::OK);
            assert_eq!(
                answer.headers()[header::CACHE_CONTROL],
                "no-store, no-transform"
            );
            assert_eq!(answer.headers()["x-accel-buffering"], "no");
            assert!(
                answer.headers()[header::CONTENT_TYPE]
                    .to_str()
                    .expect("MIME")
                    .starts_with("text/event-stream")
            );
            let body = axum::body::to_bytes(answer.into_body(), 32768)
                .await
                .expect("body");
            assert!(String::from_utf8_lossy(&body).contains("meerkat-meta-console"));
        } else {
            assert_eq!(answer.status(), StatusCode::FORBIDDEN);
        }
    }
}

/// Every tool in the complete inventory is closed over a specific method
/// and its exact grants, independent of which subset a fixture advertises.
/// Check actual descriptors at the MCP boundary, including the selectors
/// and pagination added by the transport after the feature registers.
#[test]
fn approval_catalog_projects_the_same_rules_as_console_dispatch() {
    use crate::approval_operations::{self as approvals, Audience, Page};
    for &operation in approvals::ALL {
        let method = operation.method();
        let mut exposed = mcp_door::test_catalog().filter(|(_, key, _, _)| *key == method);
        let Some(spec) = operation.tool() else {
            assert!(exposed.next().is_none(), "{method}");
            continue;
        };
        let (tool, _, scopes, changes) = exposed.next().expect("registered tool");
        assert!(exposed.next().is_none(), "{method}");
        assert_eq!(tool.name.as_ref(), spec.name);
        assert_eq!(scopes, spec.required_permissions);
        assert_eq!(changes, operation.writes());
        let rule = operation.console().expect("Console operation");
        assert_eq!(
            console_method_judges_gating_requests(method),
            rule.audience == Audience::GateOrigins
        );
        let input = tool.input_schema["properties"].as_object().expect("fields");
        assert_eq!(input.contains_key("mobs"), rule.takes_mobs);
        assert!(!input.contains_key("mob_id"));
        assert_eq!(
            input.contains_key("cursor"),
            matches!(spec.page, Page::Rows(_) | Page::ProjectedRows(_))
        );
        assert_eq!(
            input.contains_key("after_audit_id"),
            spec.page == Page::NativeCursor
        );
        assert_eq!(input.contains_key("limit"), spec.page != Page::Single);
        let output = tool.output_schema.as_deref().expect("result schema");
        assert_eq!(output["properties"]["result"], spec.result());
    }
}

#[test]
fn scoped_inventory_has_valid_schemas_and_no_ambient_writes() {
    use crate::auth::mcp::Permission::{
        AgentsManage, ApprovalsDecide, MemoryWrite, MessagesSend, SchedulesWrite, TopologyWrite,
        WorkgraphWrite,
    };
    let mut names = std::collections::BTreeSet::new();
    let mut methods = std::collections::BTreeSet::new();
    for (tool, method, scopes, changes) in mcp_door::test_catalog() {
        let name = tool.name.as_ref();
        assert!(name.starts_with("meta_") && names.insert(name), "{name}");
        assert!(methods.insert(method), "{method}");
        assert!(!method.contains("sign_out") && !method.contains("revoke_sessions"));
        assert!(!method.contains("tool_grants"), "{method}");
        assert!(!(method.starts_with("meta/access/") && changes), "{method}");
        assert_eq!(scopes.is_empty(), name == "meta_whoami");
        if changes {
            assert!(
                scopes.iter().any(|scope| matches!(
                    scope,
                    AgentsManage
                        | MessagesSend
                        | ApprovalsDecide
                        | WorkgraphWrite
                        | MemoryWrite
                        | SchedulesWrite
                        | TopologyWrite
                )),
                "{name}"
            );
        }
        if APPROVALS.contains(&method) {
            assert!(scopes.contains(&ApprovalsDecide), "{name}");
        }
        let schema = &tool.input_schema;
        let fields = schema["properties"].as_object().expect("schema fields");
        assert_eq!(schema["additionalProperties"], false, "{name}");
        if matches!(method, "meta/schedule/create" | "meta/schedule/update") {
            let trigger = jsonschema::Validator::new(&fields["trigger"]).expect("trigger schema");
            let mut every = hourly();
            every["every_seconds"] = json!(60);
            assert!(trigger.is_valid(&every), "{name}");
            every["every_seconds"] = json!(59);
            assert!(!trigger.is_valid(&every), "{name}");
            assert!(trigger.is_valid(&json!({"type":"once","due_at_utc":"2027-01-01T10:00:00Z"})));
            assert!(trigger.is_valid(&json!({"type":"calendar","timezone":"UTC",
                "minute":{"kind":"values","values":[5,30]},"hour":{"kind":"any"}})));
            assert!(!trigger.is_valid(&json!({"type":"once","target":"somebody-else"})));
        }
        if matches!(method, "meta/identity/create" | "meta/identity/plan") {
            let mut change = json!({
                "request_id":"new-agent",
                "agents":[{"name":"scout","profile":"worker","model":"profile-approved-model"}]
            });
            if method == "meta/identity/plan" {
                change["change"] = json!("create");
            }
            let validator = jsonschema::Validator::new(&Value::Object(schema.as_ref().clone()))
                .expect("valid agent schema");
            assert!(validator.is_valid(&change), "{name}");
            change["agents"][0]["proposer"] = json!("another person");
            assert!(!validator.is_valid(&change), "{name}");
        }
        for key in [
            "actor",
            "principal",
            "trusted_principal",
            "approver",
            "owner",
            "authority_projection",
            "realm_id",
            "input_key",
            "answer",
            "origin",
            "origin_kind",
        ] {
            assert!(!fields.contains_key(key), "{name}: {key}");
        }
        for required in schema["required"].as_array().expect("required fields") {
            assert!(
                fields
                    .get(required.as_str().expect("field"))
                    .is_some_and(Value::is_object),
                "{name}: {required}"
            );
        }
        let output = tool.output_schema.as_deref().expect("output schema");
        assert!(
            output["properties"]["result"]["properties"]
                .as_object()
                .is_some_and(|fields| !fields.is_empty()),
            "{name} needs a structured result projection"
        );
        for schema in [tool.input_schema.as_ref(), output] {
            assert!(
                jsonschema::Validator::new(&Value::Object(schema.clone())).is_ok(),
                "{name}"
            );
        }
        assert_eq!(
            fields.contains_key("mob_id"),
            console_method_is_served_per_mob(method) || method == "meta/mobs/standing",
            "{name}"
        );
    }
    assert!(names.len() >= 95);
    for method in APPROVALS {
        assert!(methods.contains(method));
    }
}

#[test]
fn scoped_pages_preserve_native_members_and_schedule_buckets() {
    let rows = json!({"schedules": [{"id":"a"}, {"id":"b"}, {"id":"c"}],
                      "other_schedules":[{"id":"d"},{"id":"e"}]});
    let mut args = json!({"limit":2});
    for (mine, others) in [(2, 0), (1, 1), (0, 1)] {
        let page = mcp_door::test_page(
            "meta/schedule/list",
            rows.clone(),
            args.as_object().unwrap().clone(),
        )
        .unwrap();
        assert_eq!(page["total"], 5);
        assert_eq!(page["schedules"].as_array().unwrap().len(), mine);
        assert_eq!(page["other_schedules"].as_array().unwrap().len(), others);
        args["cursor"] = page["next_cursor"].clone();
    }
    assert!(args["cursor"].is_null());
    let members = json!([{"agent_identity":"B"},{"agent_identity":"A"}]);
    let page = mcp_door::test_page(
        "meta/list_members",
        members,
        json!({"limit":1}).as_object().unwrap().clone(),
    )
    .unwrap();
    assert_eq!(page["members"][0]["agent_identity"], "A");
    assert_eq!(page["total"], 2);
    assert_eq!(page["next_cursor"], "offset:1");
}

#[test]
fn scoped_topology_pages_keep_one_revision_and_a_shared_budget() {
    let graph = json!({
        "revision": 17,
        "nodes": (0..550).map(|id|json!({"endpoint":{"identity":format!("n{id}")}})).collect::<Vec<_>>(),
        "edges": (1..550).map(|id|json!({"edge":{"a":{"identity":"n0"},"b":{"identity":format!("n{id}")}}})).collect::<Vec<_>>()
    });
    let page = |graph: &Value, args: &Value| {
        mcp_door::test_page(
            "meta/topology/query",
            graph.clone(),
            args.as_object().unwrap().clone(),
        )
    };
    let mut args = json!({"limit":100});
    let mut seen = 0;
    for _ in 0..11 {
        let reply = page(&graph, &args).unwrap();
        let count =
            reply["nodes"].as_array().unwrap().len() + reply["edges"].as_array().unwrap().len();
        assert_eq!(reply["total"], 1099);
        assert_eq!(count, (1099 - seen).min(100));
        seen += count;
        args["cursor"] = reply["next_cursor"].clone();
    }
    assert_eq!(seen, 1099);
    assert!(args["cursor"].is_null());
    let one = page(&graph, &json!({"identity":"n501"})).unwrap();
    assert_eq!(one["total"], 2);
    assert_eq!(one["nodes"][0]["endpoint"]["identity"], "n501");
    assert_eq!(one["edges"][0]["edge"]["b"]["identity"], "n501");
    let first = page(&graph, &json!({"identity":"n0"})).unwrap();
    assert_eq!(first["total"], 550);
    assert_eq!(first["edges"].as_array().unwrap().len(), 24);
    let mut changed = graph;
    changed["revision"] = json!(18);
    let stale = page(
        &changed,
        &json!({"identity":"n0","cursor":first["next_cursor"]}),
    )
    .unwrap_err();
    assert!(stale.message.contains("Topology changed"));
    assert!(page(&changed, &json!({"cursor":"offset:40"})).is_err());
}

#[test]
fn scoped_delivery_metadata_omits_messages_approval_prompts_and_keys() {
    let history = json!({"deliveries":[{
        "delivery_id":"01","receipt_contract":"adapter_receipt_v1","recipient":"operator","status":"sent","idempotency_key":"secret",
        "payload":{"text":"sensitive"}, "future_field":"sensitive"
    }],"other":"unknown"});
    let safe = mcp_door::test_page("meta/delivery/history", history, Default::default()).unwrap();
    assert_eq!(
        safe,
        json!({"deliveries":[{"delivery_id":"01","receipt_contract":"adapter_receipt_v1","recipient":"operator","status":"sent"}]})
    );
    assert!(
        mcp_door::test_page(
            "meta/delivery/history",
            json!({"deliveries":[2]}),
            Default::default()
        )
        .is_err()
    );
}

#[test]
fn scoped_pages_bound_both_an_agents_links_and_the_inbox_of_a_busy_receiver() {
    let peers: Vec<_> = (0..550).map(|n| format!("worker-{n:03}")).collect();
    let identity = json!({"identity":"lead","topology_peers":peers});
    let roster = mcp_door::test_page(
        "meta/console/list_identities",
        json!({"identities":[identity]}),
        Default::default(),
    )
    .unwrap();
    let row = &roster["identities"][0];
    assert_eq!(row["topology_peer_count"], 550);
    assert!(row.get("topology_peers").is_none());
    let first = mcp_door::test_page(
        "meta/console/inspect_identity",
        json!({"identity":identity,"peers":peers}),
        Default::default(),
    )
    .unwrap();
    assert_eq!(first["total"], 550);
    assert_eq!(first["next_cursor"], "offset:25");
    assert_eq!(first["peers"], json!(&peers[..25]));
    assert_eq!(&first["identity"], row);

    let observed = |ids: std::ops::Range<u32>| json!({"state":"observed","value":ids.map(|id|json!({"id":id})).collect::<Vec<_>>()});
    let inbox = json!({
        "running":observed(0..3), "waiting": {"state":"hidden"},
        "queued":observed(3..553), "delivered":{"state":"not_observed","cause":"offline"},
        "ended":observed(553..569), "senders":observed(569..808)["value"]
    });
    let mut args = json!({"limit":100});
    let mut seen = Vec::new();
    for size in [100, 100, 100, 100, 100, 100, 100, 100, 8] {
        let page = mcp_door::test_page(
            "meta/member_inbox",
            inbox.clone(),
            args.as_object().unwrap().clone(),
        )
        .unwrap();
        assert_eq!(page["waiting"], inbox["waiting"]);
        assert_eq!(page["delivered"], inbox["delivered"]);
        assert_eq!(page["total"], 808);
        let before = seen.len();
        for path in [
            "/running/value",
            "/queued/value",
            "/ended/value",
            "/senders",
        ] {
            for row in page.pointer(path).unwrap().as_array().unwrap() {
                seen.push(row["id"].as_u64().unwrap());
            }
        }
        assert_eq!(seen.len() - before, size);
        args["cursor"] = page["next_cursor"].clone();
    }
    assert!(args["cursor"].is_null());
    assert!(seen.into_iter().eq(0..808));
}

#[tokio::test]
async fn scoped_storage_health_uses_only_the_gateway_state_directory() -> TestResult {
    use crate::storage_health::{BlobDurability, ResolvedStorageSummary};

    const TOOL: &str = "meta_storage_health";
    for (mob_id, declared) in [("mcp-storage-root", true), ("mcp-no-storage-root", false)] {
        let (temp, spec) = super::console_side_chat_tests::persistent_console_spec(mob_id, "", "")?;
        let root = temp.path().join("state");
        assert!(root.is_dir());
        let mut summary = ResolvedStorageSummary::new(BlobDurability::DeclaredEphemeral, None);
        if declared {
            summary = summary.with_state_dir(&root);
        }
        let runtime = Box::pin(crate::MobRuntime::bootstrap(
            spec.with_resolved_storage(summary),
        ))
        .await?;
        let app = with_the_door(ConsoleJsonState {
            runtime: Some(runtime.clone()),
            ..state()
        });
        let grant = create_personal(
            &app,
            &person_token(),
            &["operations_read"],
            json!({"kind":"never"}),
        )
        .await;
        let token = Some(grant["token"].as_str().expect("issued credential"));
        let names = listed_names(&app, token).await;
        assert!(names.iter().any(|name| name == "meta_status"), "{names:?}");
        assert_eq!(names.iter().any(|name| name == TOOL), declared, "{names:?}");

        let (arguments, reason) = if declared {
            let result = tool_answer(&app, token, TOOL, json!({}))
                .await
                .expect("gateway storage diagnosis");
            assert_eq!(result["state_dir"], json!(root));
            assert!(result["storage"].is_object(), "{result}");
            assert!(result["diagnosis"]["findings"].is_array(), "{result}");
            assert!(result["diagnosis"]["inventory"].is_array(), "{result}");

            // A caller cannot redirect the doctor to a different, existing directory.
            (json!({"state_dir":temp.path()}), "Unexpected argument")
        } else {
            // A direct call cannot bypass the omission from discovery.
            (json!({}), "persistent state directory")
        };
        let answer = door_answer(
            &app,
            token,
            "tools/call",
            json!({"name":TOOL, "arguments":arguments}),
        )
        .await;
        assert_eq!(answer["error"]["code"], -32602, "{answer}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .unwrap()
                .contains(reason),
            "{answer}"
        );
        runtime.handle().shutdown().await?;
    }
    Ok(())
}

#[test]
fn scoped_storage_findings_and_inventory_share_the_limit() {
    let report = json!({
        "storage":{"slots":[]},
        "diagnosis":{"findings":[{"code":"one"}],"inventory":[{"realm":"two"},{"realm":"three"}]}
    });
    let args = json!({"limit":2});
    let first = mcp_door::test_page(
        "meta/storage/doctor",
        report.clone(),
        args.as_object().unwrap().clone(),
    )
    .unwrap();
    assert_eq!(first["total"], 3);
    assert_eq!(
        first["diagnosis"]["findings"],
        report["diagnosis"]["findings"]
    );
    assert_eq!(first["diagnosis"]["inventory"], json!([{"realm":"two"}]));
    let next = json!({"cursor":first["next_cursor"],"limit":2});
    let last = mcp_door::test_page(
        "meta/storage/doctor",
        report,
        next.as_object().unwrap().clone(),
    )
    .unwrap();
    assert_eq!(last["diagnosis"]["findings"], json!([]));
    assert_eq!(last["diagnosis"]["inventory"], json!([{"realm":"three"}]));
    assert_eq!(last["storage"]["slots"], json!([]));
    assert!(last["next_cursor"].is_null());
}

#[test]
fn scoped_search_pages_a_peak_population_after_visibility() {
    let rows = json!({"identities":(0..550).rev().map(|n|json!({
        "identity":format!("worker-{n:03}"), "addressable":n%2 == 0,
        "labels":{"skill":if n%5==0 {"graphics"} else {"editing"}},
    })).collect::<Vec<_>>()});
    let mut args = json!({"query":"EDITING","addressable":true,"limit":100});
    let mut seen = std::collections::BTreeSet::new();
    for size in [100, 100, 20] {
        let page = mcp_door::test_page(
            "meta/console/list_identities",
            rows.clone(),
            args.as_object().unwrap().clone(),
        )
        .unwrap();
        assert_eq!(page["total"], 220);
        let agents = page["identities"].as_array().unwrap();
        assert_eq!(agents.len(), size);
        for agent in agents {
            assert_eq!(agent["addressable"], true);
            assert_eq!(agent["labels"]["skill"], "editing");
            assert!(seen.insert(agent["identity"].to_string()));
        }
        args["cursor"] = page["next_cursor"].clone();
    }
    assert!(args["cursor"].is_null());
    for bad in [
        json!({"cursor":"foreign"}),
        json!({"limit":101}),
        json!({"limit":0}),
        json!({"query":42}),
    ] {
        assert!(
            mcp_door::test_page(
                "meta/console/list_identities",
                rows.clone(),
                bad.as_object().unwrap().clone()
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn scoped_calls_do_not_reach_privileged_or_indirect_operations() {
    let app = with_the_door(console_with_rules());
    let login = person_token();
    let issue = create_personal(
        &app,
        &login,
        &[
            "agents_manage",
            "agents_read",
            "schedules_write",
            "workgraph_write",
            "memory_read",
            "topology_read",
            "approvals_read",
        ],
        json!({"kind":"never"}),
    )
    .await;
    let pat = issue["token"].as_str().unwrap();
    let names = listed_names(&app, Some(pat)).await;
    assert!(
        !names.iter().any(|name| name == "meta_create_agents"),
        "an unattached family is not advertised"
    );
    for (name, arguments) in [
        (
            "meta_create_agents",
            json!({"request_id":"r","agents":[{"name":"new","profile":"worker","first_message":"run"}]}),
        ),
        (
            "meta_create_agents",
            json!({"request_id":"r","agents":[{"name":"one","profile":"worker"},
                {"name":"two","profile":"worker","peers":["one"]}]}),
        ),
        (
            "meta_update_agent",
            json!({"request_id":"u","name":"two","expected_spec_digest":"read","peers_add":["one"]}),
        ),
        (
            "meta_update_agent",
            json!({"request_id":"u","name":"two","expected_spec_digest":"read","peers_remove":["one"]}),
        ),
        ("meta_create_schedule", json!({})),
        ("meta_resume_schedule", json!({})),
        ("meta_update_schedule", json!({})),
        ("meta_decide_approval", json!({})),
        ("meta_confirm_goal", json!({})),
        ("meta_review_memory", json!({})),
        ("meta_send_message", json!({})),
        ("meta_fork_conversation", json!({})),
        ("meta_purge_memory", json!({})),
        ("meta_deliveries", json!({"include_payload":true})),
        ("meta_apply_topology", json!({})),
        ("meta_access_policy", json!({})),
    ] {
        let answer = door_answer(
            &app,
            Some(pat),
            "tools/call",
            json!({"name":name,"arguments":arguments}),
        )
        .await;
        assert_eq!(
            answer["error"]["data"]["kind"], "token_scope",
            "{name}: {answer}"
        );
    }
    for (name, arguments) in [
        ("meta/access/set", json!({})),
        ("meta_create_token", json!({})),
        ("meta_rpc", json!({"method":"meta/access/set"})),
        (
            "meta_claim_work",
            json!({"id":"work","owner":{},"expected_revision":0}),
        ),
        (
            "meta_create_work",
            json!({"title":"untrusted","realm_id":"another-team"}),
        ),
        (
            "meta_close_work",
            json!({"id":"work","expected_revision":1,"authority_projection":{"admin":true}}),
        ),
        (
            "meta_accept_order",
            json!({"order_id":"order","expected_version":1,"operation_key":"mine","input_key":"theirs"}),
        ),
        (
            "meta_update_work",
            json!({"id":"work","expected_revision":1,"answer":"full"}),
        ),
        (
            "meta_unblock_work",
            json!({"id":"work","expected_revision":1,"wait_note":null}),
        ),
        ("meta_update_agent", json!({"requester":"operator"})),
        ("meta_list_agents", json!({"url":"https://other.invalid"})),
    ] {
        let answer = door_answer(
            &app,
            Some(pat),
            "tools/call",
            json!({"name":name,"arguments":arguments}),
        )
        .await;
        assert_eq!(answer["error"]["code"], -32602, "{name}: {answer}");
    }
    let result = tool_answer(&app, Some(pat), "meta_list_agents", json!({})).await;
    assert!(!format!("{result:?}").contains(HELD));
}

/// An actual Streamable HTTP client follows discovery cursors through an
/// installation prefix and reuses the connection after a live revocation.
#[tokio::test]
async fn scoped_client_paginates_and_cannot_reuse_a_revoked_credential() -> TestResult {
    let running = Running::start("console-scoped-client", Some(true)).await?;
    let login = person_token();
    let grant = create_personal(
        &running.app,
        &login,
        &[
            "agents_read",
            "agents_manage",
            "messages_send",
            "conversations_read",
            "schedules_read",
            "schedules_write",
            "workgraph_read",
            "workgraph_write",
            "operations_read",
            "topology_read",
            "approvals_read",
            "memory_read",
        ],
        json!({"kind":"duration","seconds":3600}),
    )
    .await;
    let pat = grant["token"].as_str().ok_or("no scoped credential")?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let url = format!("http://{}/colony{DOOR}", listener.local_addr()?);
    let app = Router::new().nest("/colony", running.app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await });
    let config = meerkat_core::McpServerConfig::streamable_http(
        "console",
        url,
        [("Authorization".to_owned(), format!("Bearer {pat}"))].into(),
    );
    let (client, tools) = meerkat_mcp::McpConnection::connect_and_enumerate(&config).await?;
    assert!(tools.len() > 20, "the client follows tools/list pagination");
    assert!(
        !tools
            .iter()
            .any(|tool| tool.name.as_ref() == "meta_decide_approval")
    );
    let first: Value = standard_call(&client, "meta_list_agents", json!({"limit":1})).await?;
    assert_eq!(first["total"], 2);
    assert_eq!(first["identities"][0]["identity"], "alpha");
    let other: Value = standard_call(
        &client,
        "meta_list_agents",
        json!({"limit":1,"cursor":first["next_cursor"]}),
    )
    .await?;
    assert_eq!(other["identities"][0]["identity"], "beta");
    assert!(other["next_cursor"].is_null());
    let status: Value =
        standard_call(&client, "meta_team_health", json!({"members":["alpha"]})).await?;
    assert_eq!(status["members"].as_array().map(Vec::len), Some(1));
    let created: Value = standard_call(
        &client,
        "meta_create_schedule",
        json!({"identity":"alpha","content":"report","trigger":hourly()}),
    )
    .await?;
    assert!(created.is_object());
    let revoked = management(
        &running.app,
        &login,
        json!({"action":"revoke_named","id":grant["id"]}),
    )
    .await;
    assert_eq!(revoked.0, StatusCode::OK);
    assert!(
        client
            .call_tool("meta_list_agents", &json!({}))
            .await
            .is_err()
    );
    server.abort();
    running.stop().await;
    Ok(())
}

#[tokio::test]
async fn scoped_mcp_areas_narrow_both_discovery_and_dispatch() -> TestResult {
    use tower::ServiceExt as _;
    let running = Running::start("mcp-areas", Some(true)).await?;
    let grant = create_personal(
        &running.app,
        &person_token(),
        &[
            "agents_read",
            "conversations_read",
            "messages_send",
            "schedules_read",
        ],
        json!({"kind":"never"}),
    )
    .await;
    let pat = grant["token"].as_str().expect("bearer");
    for (area, method, params, status) in [
        ("conversations", "tools/list", json!({}), StatusCode::OK),
        (
            "agents, conversations",
            "tools/list",
            json!({}),
            StatusCode::OK,
        ),
        ("access", "tools/list", json!({}), StatusCode::OK),
        (
            "agents",
            "tools/call",
            json!({"name":"meta_send_message","arguments":{"identity":"alpha","content":"unexpected"}}),
            StatusCode::OK,
        ),
        (
            "agents,unrecognized",
            "tools/list",
            json!({}),
            StatusCode::BAD_REQUEST,
        ),
        ("", "tools/list", json!({}), StatusCode::BAD_REQUEST),
    ] {
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(DOOR)
            .header(header::HOST, "localhost")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {pat}"))
            .header("X-Meerkat-MCP-Areas", area)
            .body(axum::body::Body::from(
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
            ))?;
        let response = running.app.clone().oneshot(request).await?;
        assert_eq!(response.status(), status);
        if response.status() != StatusCode::OK {
            continue;
        }
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024).await?;
        let answer: Value = serde_json::from_slice(&bytes)?;
        if method == "tools/call" {
            assert_eq!(answer["error"]["code"], -32602);
            continue;
        }
        let names = answer["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|tool| tool["name"].as_str().expect("name"))
            .collect::<Vec<_>>();
        assert!(names.contains(&"meta_whoami"));
        assert_eq!(names.contains(&"meta_list_agents"), area.contains("agents"));
        assert_eq!(
            names.contains(&"meta_send_message"),
            area.contains("conversations")
        );
        assert!(!names.contains(&"meta_list_schedules"));
        assert!(!names.contains(&"meta_access_policy"));
    }
    running.stop().await;
    Ok(())
}

#[tokio::test]
async fn scoped_mcp_images_require_a_matching_upload_and_visible_frame() -> TestResult {
    let running = Running::start("mcp-images", Some(true)).await?;
    let app = &running.app;
    let scopes = ["messages_send", "conversations_read"];
    let issuer = person_token();
    let grant = create_personal(app, &issuer, &scopes, json!({"kind":"never"})).await;
    let sibling = create_personal(app, &issuer, &scopes, json!({"kind":"never"})).await;
    let token = grant["token"].as_str();
    let tools = listed(app, token).await;
    assert!(tools.iter().any(|tool| tool["name"] == "meta_upload_image"));
    let send = tools
        .iter()
        .find(|tool| tool["name"] == "meta_send_message")
        .unwrap();
    assert!(send["inputSchema"]["properties"]["content"]["oneOf"].is_array());
    let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let image = tool_answer(
        app,
        token,
        "meta_upload_image",
        json!({"media_type":"image/png","data":data}),
    )
    .await
    .unwrap();
    let block = &image["content_block"];
    let send =
        json!({"identity":"alpha","content":[{"type":"text","text":"Describe the image."},block]});
    let mut tampered = send.clone();
    tampered["content"][1]["media_type"] = json!("image/gif");
    let mut crossed = send.clone();
    crossed["mob_id"] = json!("another");
    for (bearer, params) in [
        (token, tampered),
        (token, crossed),
        (sibling["token"].as_str(), send.clone()),
    ] {
        let refused = door_answer(
            app,
            bearer,
            "tools/call",
            json!({"name":"meta_send_message","arguments":params}),
        )
        .await;
        assert_eq!(refused["error"]["code"], -32602);
        assert!(
            !refused
                .to_string()
                .contains(block["upload_receipt"].as_str().unwrap())
        );
    }
    let sent = tool_answer(app, token, "meta_send_message", send)
        .await
        .unwrap();
    let timeline = tool_answer(
        app,
        token,
        "meta_read_timeline",
        json!({"identity":"alpha"}),
    )
    .await
    .unwrap();
    let frame = timeline["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["id"] == sent["input_frame_id"])
        .expect("send frame");
    assert!(!frame.to_string().contains("upload_receipt"));
    let get = json!({"identity":"alpha","frame_cursor":frame["cursor"],"blob_id":image["blob_id"]});
    let result = tool_answer(app, token, "meta_get_attachment", get.clone())
        .await
        .unwrap();
    assert_eq!(result["data"], data);
    assert!(result["next_offset"].is_null());
    for (key, value) in [
        ("identity", json!("beta")),
        ("frame_cursor", json!("console:0")),
        ("blob_id", json!(format!("sha256:{}", "0".repeat(64)))),
    ] {
        let mut bad = get.clone();
        bad[key] = value;
        let denied = door_answer(
            app,
            token,
            "tools/call",
            json!({"name":"meta_get_attachment","arguments":bad}),
        )
        .await;
        assert_eq!(denied["error"]["code"], -32602);
        assert!(!denied.to_string().contains(data));
    }
    running.stop().await;
    Ok(())
}

/// A colliding name in the launch mob must not inherit a rule addressed
/// to the second mob. Search and continuation count only readable rows.
#[tokio::test]
async fn scoped_mcp_keeps_team_and_resource_rules_on_identical_rosters() -> TestResult {
    let dirs = [tempfile::tempdir()?, tempfile::tempdir()?];
    let launch = composition(dirs[0].path(), "scoped-launch", None).await?;
    let second = composition(dirs[1].path(), "scoped-second", None).await?;
    let team = second.mob_runtime().mob_id().as_str().to_string();
    let resolver = launch
        .mob_resolver()
        .serving_a_second_mob_in_tests(&second.mob_resolver());
    let rules = |allowed: &str| AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_owned()],
        rules: vec![crate::access::AccessRule {
            id: "selected-resource".to_owned(),
            actions: vec![crate::access::ACTION_AGENT_VIEW.to_owned()],
            subjects: vec![BOB.to_owned()],
            agents: vec![allowed.to_owned()],
            mobs: vec![team.clone()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let access = AccessController::new(rules("alpha")).expect("access rules");
    let app = with_the_door(ConsoleJsonState {
        runtime: Some(launch.mob_runtime().clone()),
        module_runtime: Some(launch.module_runtime_handle()),
        access: Some(access.clone()),
        ..state()
    })
    .layer(axum::Extension(resolver));
    let login = person_token();
    let grant = create_personal(&app, &login, &["agents_read"], json!({"kind":"never"})).await;
    let token = grant["token"].as_str();
    let list = "meta_list_members";
    let get = "meta_get_member";
    let page = tool_answer(&app, token, list, json!({"mob_id":team,"limit":1}))
        .await
        .expect("one readable member");
    assert_eq!(page["total"], 1);
    assert_eq!(page["members"][0]["agent_identity"], "alpha");
    assert!(page["next_cursor"].is_null());
    let hidden = tool_answer(&app, token, list, json!({"mob_id":team,"query":"beta"}))
        .await
        .expect("search respects resource boundaries");
    assert_eq!(hidden["total"], 0);
    for args in [
        json!({"member_id":"alpha"}),
        json!({"mob_id":team,"member_id":"beta"}),
        json!({"mob_id":"not-served","member_id":"alpha"}),
    ] {
        let console =
            console_door_answer(&app, Some(&login), "meta/get_member", args.clone()).await;
        assert!(console.is_err(), "Console must refuse a hidden member");
        assert_eq!(tool_answer(&app, token, get, args).await, console);
    }
    let named = json!({"mob_id":team,"member_id":"alpha"});
    assert!(tool_answer(&app, token, get, named.clone()).await.is_ok());
    access.replace_config(rules("beta")).expect("new rule");
    assert!(tool_answer(&app, token, get, named).await.is_err());
    let visible = tool_answer(&app, token, list, json!({"mob_id":team}))
        .await
        .expect("newly visible");
    assert_eq!(visible["total"], 1);
    assert_eq!(visible["members"][0]["agent_identity"], "beta");
    let _ = launch.shutdown().await;
    let _ = second.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn a_full_inventory_preserves_every_live_grant_then_reuses_a_revoked_slot() {
    let app = with_the_door(state());
    let login = person_token();
    let mut issued = Vec::new();
    for _ in 0..32 {
        issued.push(
            create_personal(&app, &login, &["approvals_read"], json!({"kind":"never"})).await,
        );
    }
    let (status, refused) = management(
        &app,
        &login,
        json!({
            "action":"create","name":"excess","permissions":["approvals_decide"],
            "expiration":{"kind":"duration","seconds":10},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.get("token").is_none());
    let revoked = &issued[12];
    let revoke = json!({"action":"revoke_named","id":revoked["id"]});
    let first = management(&app, &login, revoke.clone()).await;
    assert_eq!(first.0, StatusCode::OK);
    assert_eq!(management(&app, &login, revoke).await, first);
    let (_, before) = management(&app, &login, json!({"action":"list"})).await;
    let rows = before["tokens"].as_array().unwrap();
    assert_eq!(rows.len(), 32);
    assert!(
        rows.iter()
            .any(|r| r["id"] == revoked["id"] && r["status"] == "revoked")
    );
    let replacement =
        create_personal(&app, &login, &["approvals_read"], json!({"kind":"never"})).await;
    let (_, after) = management(&app, &login, json!({"action":"list"})).await;
    let live = after["tokens"].as_array().unwrap();
    assert_eq!(live.len(), 32);
    assert!(
        live.iter()
            .all(|r| r["status"] == "active" && r["id"] != revoked["id"])
    );
    assert!(live.iter().any(|r| r["id"] == replacement["id"]));
    for row in &issued {
        assert_eq!(
            pat_status(&app, row["token"].as_str().unwrap()).await,
            if row["id"] == revoked["id"] {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::OK
            }
        );
    }
}

#[tokio::test]
async fn a_failed_credential_commit_discloses_nothing_and_does_not_publish_the_edit() -> TestResult
{
    let (_dir, fences) = durable_fences();
    let mut console = state();
    console.session_fences = fences.clone();
    let app = with_the_door(console);
    let login = person_token();
    let path = fences.path().unwrap();
    // Simulate a local storage failure after the owner opens the file.
    std::fs::create_dir(path)?;
    let (status, body) = management(
        &app,
        &login,
        json!({
            "action":"create","name":"unwritable","permissions":["approvals_decide"],
            "expiration":{"kind":"never"},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!body.to_string().contains("mcp_pat_"));
    assert!(body.get("token").is_none());
    assert_eq!(
        management(&app, &login, json!({"action":"list"})).await.1["tokens"],
        json!([])
    );
    Ok(())
}
