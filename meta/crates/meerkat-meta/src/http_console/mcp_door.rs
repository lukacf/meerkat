//! The Console's MCP door, `POST /console/mcp`: the Console's own
//! operations as MCP tools, served by the Console's router to the caller
//! its own routes would take the request for.
//!
//! The door holds no authority of its own. Its route resolves the caller as
//! every Console write does ([`super::console_write_auth_context`]), and
//! each tool is one Console method answered by the tail of the Console's
//! own request door ([`super::console_rpc_for_caller`]): the audit row, the
//! read-only gate, the access rules and the caller's audience are that
//! door's, not copies of them. A tool's arguments are the method's params
//! unchanged, so what the door answers a caller is what `POST /console/rpc`
//! answers them. A change the Console refuses (on a read-only Console, by an
//! access rule) is refused and recorded by the Console, as a change through
//! its own door is. A call that names no tool of the door's is refused by
//! the protocol here and never reaches the Console: it leaves no row in the
//! Console's audit log.
//!
//! No tool decides an approval: a signed-in person's token is a verified,
//! current person, so a tool for `meta/gating/decide`,
//! `meta/memory/quarantine/decide` or `meta/workgraph/goal/confirm` would
//! let whatever client holds that token decide in the person's name.
//!
//! The protocol is rmcp's streamable HTTP transport without sessions: each
//! request is answered on its own, as JSON.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, Implementation, InitializeRequestParams,
    InitializeResult, JsonObject, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
    ServerCapabilities, ServerInfo, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};

use super::mcp_tokens::Access;
use super::{ConsoleHttpAuthContext, ConsoleJsonState, ConsoleMcpDoor};
use crate::auth::mcp::Permission;
use crate::rpc::{JSONRPC_VERSION, JsonRpcRequest};

/// The feature capability a `meta/capabilities` answer names where the
/// Console serves the door.
pub(crate) const CONSOLE_MCP_FEATURE: &str = "console_mcp";

/// The name the door gives itself in its `initialize` answer.
const SERVER_NAME: &str = "meerkat-meta-console";

/// The origin a send through the door is recorded with.
const SEND_ORIGIN: &str = "mcp";

/// The largest request body the door reads: what the JSON extractor of the
/// Console's own request door takes.
const BODY_LIMIT: usize = 2 * 1024 * 1024;

/// Whether a tool reads or changes something.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    Reads,
    Changes,
}

/// One tool: the Console method it stands for and what a client is told
/// about it.
struct DoorTool {
    name: &'static str,
    /// The Console method (`POST /console/rpc`) that answers the tool.
    method: &'static str,
    description: &'static str,
    reach: Reach,
    /// The tool's arguments: the method's params a client is told about, as
    /// the `properties` of a JSON schema, and the ones it must give.
    arguments: fn() -> (Value, &'static [&'static str]),
}

/// The Console method of a send.
const SEND_METHOD: &str = "meta/console/send";

/// The agent a tool names.
fn identity_argument() -> Value {
    json!({
        "type": "string",
        "description": "The agent's identity, as meta_list_agents names it.",
    })
}

/// The mob a tool's request is for: a member of every request the Console
/// serves for the mob it names.
fn mob_argument() -> Value {
    json!({
        "type": "string",
        "description": "On a gateway that hosts more than one mob: the id of the mob the agent \
                        is in. Without it, the gateway's launch mob.",
    })
}

/// The selector of every mob: a member of the Console's reads over the
/// host's values.
fn every_mob_argument() -> Value {
    json!({
        "type": "string",
        "enum": ["*"],
        "description": "On a gateway that hosts more than one mob: `*` answers for every mob \
                        the caller may address; without it, the launch mob alone. It never \
                        stands beside `mob_id` or `identity`.",
    })
}

/// The schedule a tool names.
fn schedule_argument() -> Value {
    json!({
        "type": "string",
        "description": "The schedule's id, as meta_list_schedules names it.",
    })
}

fn no_arguments() -> (Value, &'static [&'static str]) {
    (json!({}), &[])
}

fn pending_arguments() -> (Value, &'static [&'static str]) {
    (json!({ "mobs": every_mob_argument() }), &[])
}

fn agent_arguments() -> (Value, &'static [&'static str]) {
    (json!({ "identity": identity_argument() }), &["identity"])
}

fn timeline_arguments() -> (Value, &'static [&'static str]) {
    (
        json!({
            "identity": {
                "type": "string",
                "description": "Only this agent's frames.",
            },
            "mobs": every_mob_argument(),
            "conversation_id": {
                "type": "string",
                "description": "Only this conversation's frames.",
            },
            "mode": {
                "type": "string",
                "enum": ["recent", "since"],
                "description": "recent: the latest frames, in display order. since: the frames \
                                after `after`.",
            },
            "after": {
                "type": "string",
                "description": "A cursor (`console:<seq>`): only frames after it.",
            },
            "before": {
                "type": "string",
                "description": "A cursor (`console:<seq>`): only frames before it.",
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "description": "The most frames to answer; the Console bounds it.",
            },
        }),
        &[],
    )
}

fn send_arguments() -> (Value, &'static [&'static str]) {
    (
        json!({
            "identity": identity_argument(),
            "content": {
                "type": "string",
                "description": "The message.",
            },
            "idempotency_key": {
                "type": "string",
                "description": "Names this send: a call with the same key is the same send and \
                                answers the same interaction. Without one each call is a send of \
                                its own.",
            },
        }),
        &["identity", "content"],
    )
}

fn create_schedule_arguments() -> (Value, &'static [&'static str]) {
    (
        json!({
            "identity": identity_argument(),
            "content": {
                "type": "string",
                "description": "The message the schedule sends.",
            },
            "trigger": {
                "type": "object",
                "description": "When it sends, tagged by `type`: `once` with `due_at_utc`; \
                                `interval` with `start_at_utc`, `every_seconds` (60 or more) and \
                                an optional `end_at_utc`; or `calendar` with `timezone` and the \
                                fields `minute`, `hour`, `day_of_month`, `month` and \
                                `day_of_week`, each `{\"kind\": \"any\"}` or `{\"kind\": \
                                \"values\", \"values\": [...]}`. Times are RFC 3339.",
                "properties": {
                    "type": { "type": "string", "enum": ["once", "interval", "calendar"] },
                },
                "required": ["type"],
            },
            "name": {
                "type": "string",
                "description": "A name for the schedule.",
            },
        }),
        &["identity", "content", "trigger"],
    )
}

fn schedule_arguments() -> (Value, &'static [&'static str]) {
    (
        json!({
            "identity": identity_argument(),
            "schedule_id": schedule_argument(),
        }),
        &["identity", "schedule_id"],
    )
}

fn resume_schedule_arguments() -> (Value, &'static [&'static str]) {
    (
        json!({
            "identity": identity_argument(),
            "schedule_id": schedule_argument(),
            "expected_revision": {
                "type": "integer",
                "description": "The schedule's revision as the caller last read it.",
            },
            "take_over_sender": {
                "type": "boolean",
                "description": "Confirms that the resume makes the caller the schedule's sender \
                                in someone else's place.",
            },
        }),
        &["identity", "schedule_id"],
    )
}

/// The door's tools: the Console's reads a client needs to find and follow
/// an agent, and the changes a person makes in a conversation (a send and
/// the schedule of one). No approval is among them (see the module's head).
const TOOLS: &[DoorTool] = &[
    DoorTool {
        name: "meta_whoami",
        method: "meta/console/whoami",
        description: "Who the caller is to this Console: its principal, how it was \
                      authenticated and what it may do.",
        reach: Reach::Reads,
        arguments: no_arguments,
    },
    DoorTool {
        name: "meta_list_agents",
        method: "meta/console/list_identities",
        description: "The agents of the gateway's launch mob that this Console shows the \
                      caller, each with its identity, role, labels and health. On a gateway \
                      that hosts more than one mob, the agents of the other mobs are not \
                      listed here.",
        reach: Reach::Reads,
        arguments: no_arguments,
    },
    DoorTool {
        name: "meta_agent_status",
        method: "meta/console/inspect_identity",
        description: "One agent's record (role, labels, health, whether it takes messages) and \
                      the agents it is wired to.",
        reach: Reach::Reads,
        arguments: agent_arguments,
    },
    DoorTool {
        name: "meta_read_timeline",
        method: "meta/console/query_timeline",
        description: "Frames of the Console's timeline: the messages sent to agents, their \
                      answers and their activity. Each frame names its interaction: the reply \
                      to a meta_send_message is the frames that carry the interaction id the \
                      send answered.",
        reach: Reach::Reads,
        arguments: timeline_arguments,
    },
    DoorTool {
        name: "meta_list_schedules",
        method: "meta/schedule/list",
        description: "One agent's console schedules (messages the Console sends it later) and \
                      the other schedules that target it.",
        reach: Reach::Reads,
        arguments: agent_arguments,
    },
    DoorTool {
        name: "meta_list_pending_approvals",
        method: "meta/gating/pending",
        description: "The actions that wait for a person's approval. This tool lists them; no \
                      tool of this server approves or rejects one.",
        reach: Reach::Reads,
        arguments: pending_arguments,
    },
    DoorTool {
        name: "meta_send_message",
        method: SEND_METHOD,
        description: "Send one agent a message as the caller, as the Console's own send does. \
                      Answers the interaction's id; the agent's reply arrives on the timeline.",
        reach: Reach::Changes,
        arguments: send_arguments,
    },
    DoorTool {
        name: "meta_create_schedule",
        method: "meta/schedule/create",
        description: "Define a console schedule: a message the Console sends one agent later \
                      as the caller, once, at an interval or by a calendar.",
        reach: Reach::Changes,
        arguments: create_schedule_arguments,
    },
    DoorTool {
        name: "meta_pause_schedule",
        method: "meta/schedule/pause",
        description: "Pause a console schedule: it sends nothing until it is resumed.",
        reach: Reach::Changes,
        arguments: schedule_arguments,
    },
    DoorTool {
        name: "meta_resume_schedule",
        method: "meta/schedule/resume",
        description: "Resume a paused console schedule, as the caller.",
        reach: Reach::Changes,
        arguments: resume_schedule_arguments,
    },
    DoorTool {
        name: "meta_delete_schedule",
        method: "meta/schedule/delete",
        description: "Delete a console schedule.",
        reach: Reach::Changes,
        arguments: schedule_arguments,
    },
];

impl DoorTool {
    /// The tool as `tools/list` describes it. Its schema names the mob
    /// where the Console serves the tool's method for the mob a request
    /// names: the Console's own list of those methods decides it.
    fn described(&self) -> Tool {
        let (mut properties, required) = (self.arguments)();
        if super::console_method_is_served_per_mob(self.method)
            && let Some(properties) = properties.as_object_mut()
        {
            properties.insert("mob_id".to_string(), mob_argument());
        }
        let mut schema = JsonObject::new();
        schema.insert("type".to_string(), json!("object"));
        schema.insert("properties".to_string(), properties);
        schema.insert("required".to_string(), json!(required));
        let tool = Tool::new(self.name, self.description, schema);
        match self.hints() {
            Some(hints) => tool.with_annotations(hints),
            None => tool,
        }
    }

    /// What a client is told of the tool beyond its schema. A read says
    /// that it changes nothing. A change says nothing of how much it
    /// changes, so the protocol's default stands for it: a tool that is not
    /// read-only may destroy. The send also says that it reaches beyond the
    /// Console: an agent acts on what it is sent.
    fn hints(&self) -> Option<ToolAnnotations> {
        match self.reach {
            Reach::Reads => Some(ToolAnnotations::new().read_only(true)),
            Reach::Changes if self.method == SEND_METHOD => {
                Some(ToolAnnotations::new().open_world(true))
            }
            Reach::Changes => None,
        }
    }

    /// The Console method's params for a call with `arguments`: the
    /// arguments unchanged. A send alone is completed. It is recorded as
    /// come by MCP whatever origin the call names. Where the call names no
    /// kind it is an operator's, the kind the Console page's own sends
    /// name, so that the page shows who sent it; a kind the call names is
    /// the Console's to judge. And a call that names no idempotency key
    /// gets one of its own, so that a second call is a second send and
    /// never the replay of another client's.
    fn params(&self, mut arguments: JsonObject) -> Value {
        if self.method == SEND_METHOD {
            let unnamed = |arguments: &JsonObject, member: &str| {
                arguments.get(member).is_none_or(Value::is_null)
            };
            arguments.insert("origin".to_string(), json!(SEND_ORIGIN));
            if unnamed(&arguments, "origin_kind") {
                arguments.insert(
                    "origin_kind".to_string(),
                    json!(crate::console_aggregator::ConsoleTurnOrigin::Operator.as_str()),
                );
            }
            if unnamed(&arguments, "idempotency_key") {
                arguments.insert(
                    "idempotency_key".to_string(),
                    json!(format!("mcp:{}", uuid::Uuid::new_v4())),
                );
            }
        }
        Value::Object(arguments)
    }
}

/// Whether the Console's router mounts the door. The one place that decides
/// which Consoles may have it: every Console whose host switched it on, one
/// anyone may use without signing in too.
pub(super) fn mounted(state: &ConsoleJsonState) -> bool {
    state.mcp_door == ConsoleMcpDoor::On
}

impl Access {
    fn allows(&self, tool: &DoorTool) -> bool {
        match self {
            Self::Console => true,
            Self::Legacy => personal_tool(tool.name),
            Self::Scoped(permissions) => match tool.method {
                "meta/console/whoami" => true,
                "meta/console/list_identities" | "meta/console/inspect_identity" => {
                    permissions.contains(&Permission::AgentsRead)
                }
                "meta/console/query_timeline" => {
                    permissions.contains(&Permission::ConversationsRead)
                }
                SEND_METHOD => permissions.contains(&Permission::MessagesSend),
                "meta/gating/pending" => permissions.contains(&Permission::ApprovalsRead),
                "meta/schedule/list" => permissions.contains(&Permission::SchedulesRead),
                "meta/schedule/create" | "meta/schedule/resume" => {
                    permissions.contains(&Permission::SchedulesWrite)
                        && permissions.contains(&Permission::MessagesSend)
                }
                "meta/schedule/pause" | "meta/schedule/delete" => {
                    permissions.contains(&Permission::SchedulesWrite)
                }
                _ => false,
            },
        }
    }
}

/// A personal token is recognized only at this route. Never fall back
/// to anonymous access for a missing, expired or revoked personal token.
fn caller_of(
    state: &ConsoleJsonState,
    grants: &super::mcp_tokens::Grants,
    headers: &axum::http::HeaderMap,
    uri: &axum::http::Uri,
) -> Option<(ConsoleHttpAuthContext, Access)> {
    if headers.get_all(header::AUTHORIZATION).iter().count() > 1 {
        return None;
    }
    if let Some(token) = super::header_bearer_token(headers)
        && token.starts_with(super::mcp_tokens::PREFIX)
    {
        return grants.resolve(state, &token);
    }
    Some((
        super::console_write_auth_context(state, headers, uri)?,
        Access::Console,
    ))
}

/// A personal token can discover agents, send and follow the reply. The
/// Console decides what this caller may see and whether it may send.
fn personal_tool(name: &str) -> bool {
    matches!(
        name,
        "meta_whoami" | "meta_list_agents" | "meta_send_message" | "meta_read_timeline"
    )
}

/// What the door's route resolved for one request, read by the tools: the
/// caller, and the host's mob resolver and voice controller as the
/// Console's own request door is handed them.
#[derive(Clone)]
struct DoorCaller {
    auth_context: ConsoleHttpAuthContext,
    resolver: Option<crate::unified_runtime::MobResolver>,
    voice: Option<crate::console_voice::ConsoleVoiceController>,
}

/// The door's route, one route of the Console's router: it resolves the
/// caller before the protocol reads anything and hands it to the tools on
/// the request. A request with no caller is answered 401 with a bearer
/// challenge and the body the Console's own request door answers; nothing
/// of it is read. The body of an admitted request is read here, under the
/// bound of the Console's own door, and the request is then the protocol's.
///
/// The Console's check of the host a request names covers this route as it
/// covers the Console's other routes, so the protocol's own list of hosts
/// (loopback names alone) is switched off. The protocol refuses a request
/// that names no host at all, which the Console's own door takes: every
/// HTTP/1.1 and HTTP/2 client names one.
///
/// The route is mounted before the layer that answers the origins a launch
/// lists. A listed origin is refused while access control is off before
/// this function runs. Personal token management is separately mounted
/// outside that layer.
pub(super) async fn route(
    State(state): State<ConsoleJsonState>,
    resolver: Option<axum::Extension<crate::unified_runtime::MobResolver>>,
    voice: Option<axum::Extension<crate::console_voice::ConsoleVoiceController>>,
    axum::Extension(grants): axum::Extension<super::mcp_tokens::Grants>,
    request: Request,
) -> Response {
    if !crate::console_listed_gateways::mcp_origin_allowed(
        request.headers(),
        request
            .extensions()
            .get::<crate::gateway_composition::ServedHosts>(),
        Some(&state.allowed_origins),
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((_, _)) = caller_of(&state, &grants, request.headers(), request.uri()) else {
        let (status, body) = super::console_rpc_unauthenticated_response(Value::Null);
        return (status, [(header::WWW_AUTHENTICATE, "Bearer")], body).into_response();
    };
    let (mut parts, body) = request.into_parts();
    let Ok(body) = axum::body::to_bytes(body, BODY_LIMIT).await else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            "the request body is larger than this door reads",
        )
            .into_response();
    };
    // A slow body may outlive either a token or an access-policy
    // revision. Rebuild the caller before dispatch, then remove the bearer
    // before rmcp can trace request parts.
    let Some((auth_context, access)) = caller_of(&state, &grants, &parts.headers, &parts.uri)
    else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
        )
            .into_response();
    };
    parts.headers.remove(header::AUTHORIZATION);
    parts.headers.remove(header::COOKIE);
    let stream = parts
        .headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .and_then(|accept| accept.split([',', ';']).next())
        .is_some_and(|first| first.trim().eq_ignore_ascii_case("text/event-stream"));
    parts.extensions.insert(DoorCaller {
        auth_context,
        resolver: resolver.map(|axum::Extension(resolver)| resolver),
        voice: voice.map(|axum::Extension(voice)| voice),
    });
    let tools = ConsoleTools { state, access };
    let protocol = StreamableHttpService::new(
        move || Ok(tools.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_stateful_mode(false)
            .with_json_response(!stream)
            .disable_allowed_hosts(),
    );
    protocol
        .handle(Request::from_parts(parts, axum::body::Body::from(body)))
        .await
        .map(axum::body::Body::new)
}

/// Name the door in a `meta/capabilities` answer's feature capabilities.
pub(super) fn advertise(response: &mut Value, personal: bool) {
    if let Some(features) = response
        .pointer_mut("/result/feature_capabilities")
        .and_then(Value::as_array_mut)
    {
        for capability in [
            Some(CONSOLE_MCP_FEATURE),
            personal.then_some("console_mcp_personal"),
            personal.then_some("console_mcp_scoped"),
        ]
        .into_iter()
        .flatten()
        {
            if !features
                .iter()
                .any(|feature| feature.as_str() == Some(capability))
            {
                features.push(json!(capability));
            }
        }
    }
}

/// The door's tools over one Console.
#[derive(Clone)]
struct ConsoleTools {
    state: ConsoleJsonState,
    access: Access,
}

impl ConsoleTools {
    /// The tools this Console lists: on a Console that takes no changes,
    /// the reads alone. The list says what a client is shown and decides
    /// nothing: a call of a change that is not listed is still handed to
    /// the Console, whose own gate refuses it and records the refusal.
    fn listed(&self) -> impl Iterator<Item = &'static DoorTool> {
        let read_only = self.state.decisions.console.read_only;
        let access = &self.access;
        TOOLS
            .iter()
            .filter(move |tool| access.allows(tool))
            .filter(move |tool| tool.reach == Reach::Reads || !read_only)
    }
}

/// A Console answer as a tool's answer: the Console's result, or the
/// Console's own error object as the tool's error. Either is carried as
/// structured content and as one block of text holding the same JSON.
fn tool_answer(mut answer: Value) -> CallToolResult {
    let error = answer
        .get_mut("error")
        .map(Value::take)
        .unwrap_or(Value::Null);
    if error.is_null() {
        let result = answer
            .get_mut("result")
            .map(Value::take)
            .unwrap_or(Value::Null);
        CallToolResult::structured(json!({ "result": result }))
    } else {
        CallToolResult::structured_error(json!({ "error": error }))
    }
}

impl ServerHandler for ConsoleTools {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(SERVER_NAME, env!("CARGO_PKG_VERSION")))
            .with_instructions(if matches!(self.access, Access::Legacy) {
                "Use this personal Console token to identify yourself, list agents, read timelines and send messages with your current permissions."
            } else {
                "Find agents, read their activity, send and schedule messages with the caller's current Console permissions. You can list pending approvals here. Decide them in the Console."
            })
    }

    /// Answers the revision the client asked for where the protocol knows
    /// it, and the newest revision otherwise: no session keeps the choice,
    /// so it is made here.
    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        let asked = request.protocol_version.clone();
        context.peer.set_peer_info(request);
        let info = self.get_info();
        Ok(if ProtocolVersion::KNOWN_VERSIONS.contains(&asked) {
            info.with_protocol_version(asked)
        } else {
            info
        })
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            self.listed().map(DoorTool::described).collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        // Every tool of the door's is handed to the Console, listed or not:
        // whether a change is allowed on this Console is the Console's one
        // decision, and its refusal is recorded as on its own door. A name
        // that is no tool is refused here and never reaches the Console.
        let Some(tool) = TOOLS.iter().find(|tool| tool.name == request.name) else {
            return Err(ErrorData::invalid_params("unknown tool", None));
        };
        if !self.access.allows(tool) {
            return Err(ErrorData::invalid_params(
                "Outside token permissions. List tools or create a token with the required permissions in Console.",
                Some(json!({"kind":"token_scope"})),
            ));
        }
        let Some(caller) = context
            .extensions
            .get::<Parts>()
            .and_then(|parts| parts.extensions.get::<DoorCaller>())
            .cloned()
        else {
            return Err(ErrorData::internal_error(
                "the request reached the Console's tools without its caller",
                None,
            ));
        };
        let console_request = JsonRpcRequest {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: Some(serde_json::to_value(&context.id).unwrap_or(Value::Null)),
            method: tool.method.to_string(),
            params: tool.params(request.arguments.unwrap_or_default()),
        };
        let (_, answer) = Box::pin(super::console_rpc_for_caller(
            self.state.clone(),
            caller.voice.map(axum::Extension),
            caller.resolver,
            caller.auth_context,
            console_request,
        ))
        .await;
        Ok(tool_answer(answer))
    }
}
