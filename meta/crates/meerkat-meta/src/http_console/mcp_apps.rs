//! Authenticated MCP Apps operations for the exact originating member/session.
//! UI bodies come from native live observations or retained canonical history.
//! The console frame log contains invocation locators only.

use super::*;
use meerkat_core::{
    ToolApplicationControlRequest, ToolApplicationIngress, ToolApplicationOperation,
    ToolApplicationRequest,
};
use meerkat_mcp::apps::{MCP_APPS_EXTENSION, McpAppInvocation, tool_ui_resource_uri};

#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    identity: String,
    session_id: String,
    tool_call_id: String,
    #[serde(default)]
    uri: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<Value>,
    /// The caller a tool call was made for (`expectedCallerScope`).
    #[serde(default)]
    expected_caller_scope: Option<String>,
    /// The mob the request is for: `mob_id`, the addressing id of a console
    /// request, under that one name on every route. Absent or `null` for
    /// the default mob. It is read once the caller is known, so a body
    /// that carries it parses as it did without it.
    #[serde(default, rename = "mob_id")]
    mob_id: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Resolve,
    ReadResource,
    CallTool,
}

#[derive(Clone)]
pub struct ConsoleToolApplicationIngress {
    state: ConsoleJsonState,
    headers: HeaderMap,
    uri: Uri,
    request: Request,
    public_identity: String,
    registration: Option<crate::console_aggregator::ConsoleApplicationRuntime>,
    operation: Operation,
    principal: Option<String>,
    /// The requester the caller's app actions run for, by the console send
    /// rule; `None` when the caller names none.
    requester: Option<meerkat_core::PrincipalRef>,
}

type Ingress = ConsoleToolApplicationIngress;

/// A request [`route`] admitted: the state of the runtime that owns its
/// session, the request naming that runtime's identity, and the aggregate
/// registration it was routed through.
type Routed = (
    ConsoleJsonState,
    Request,
    Option<crate::console_aggregator::ConsoleApplicationRuntime>,
);

fn apps_enabled(state: &ConsoleJsonState) -> bool {
    state
        .decisions
        .console
        .ui
        .mcp_apps_sandbox_url
        .as_ref()
        .is_some_and(|url| !url.trim().is_empty())
}

impl ConsoleToolApplicationIngress {
    /// The ingress of a request [`route`] admitted, bound to the caller the
    /// Console authenticated for it: its principal, and the requester its app
    /// actions run for ([`ToolApplicationIngress::requester`]), which is the
    /// requester the caller's console sends carry (its sender's).
    fn for_caller(
        (state, request, registration): Routed,
        headers: HeaderMap,
        uri: Uri,
        public_identity: String,
        operation: Operation,
        auth: ConsoleHttpAuthContext,
    ) -> Self {
        let requester = auth.sender(&state.decisions).requester;
        Self {
            state,
            headers,
            uri,
            request,
            public_identity,
            registration,
            operation,
            principal: auth.principal,
            requester,
        }
    }

    /// Actual authenticated Console principal. `None` denotes a host-protected
    /// open Console; it is never an inferred user or member identity.
    pub fn principal(&self) -> Option<&str> {
        self.principal.as_deref()
    }
    /// Public Console identity independently checked against native ownership.
    pub fn identity(&self) -> &str {
        &self.public_identity
    }
}

impl ToolApplicationIngress for Ingress {
    fn revalidate(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
        // This is the gateway's effective, realm-resolved Console config.
        // An HTTP caller cannot enable Apps by bypassing the absent UI.
        if !apps_enabled(&self.state) {
            return Err(meerkat_core::OperationAuthorizationError::Unavailable);
        }
        let auth = console_request_auth_context(&self.state, &self.headers, &self.uri)
            .ok_or(meerkat_core::OperationAuthorizationError::Unavailable)?;
        let fresh_io = self.operation != Operation::Resolve;
        if self.registration.as_ref().is_some_and(|registration| {
            self.state
                .console_aggregator
                .as_ref()
                .is_none_or(|aggregator| !aggregator.application_runtime_is_current(registration))
        }) || auth.principal != self.principal
            || (fresh_io && self.state.decisions.console.read_only)
            // An agent private to another person is unavailable to the
            // caller, enforced access or not.
            || auth.audience.hides_agent(&self.public_identity)
            || auth.access_view.as_ref().is_some_and(|view| {
                view.enforced()
                    && (!view.allows_agent(ACTION_AGENT_VIEW, &self.public_identity)
                        || (fresh_io
                            && !view.allows_agent(ACTION_AGENT_SEND, &self.public_identity)))
            })
        {
            return Err(meerkat_core::OperationAuthorizationError::Unavailable);
        }
        Ok(())
    }

    fn revalidate_async(
        &self,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<(), meerkat_core::OperationAuthorizationError>>
                + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            self.revalidate()?;
            self.refuse_private_target().await?;
            authorize_session_in_namespace(
                &self.state,
                &self.request,
                self.operation,
                self.registration
                    .as_ref()
                    .map_or("", |registration| registration.namespace()),
                first_read_reader(&self.state, self.registration.as_ref()),
            )
            .await
            .map_err(|()| meerkat_core::OperationAuthorizationError::Unavailable)?;
            self.revalidate()
        })
    }

    fn requester(&self) -> Option<meerkat_core::PrincipalRef> {
        self.requester.clone()
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

impl Ingress {
    /// Refuse a target the caller may not know of
    /// ([`AccessView::hides_agent`]: an agent private to another person),
    /// with the caller's audience primed from the live roster first, so the
    /// refusal holds on a console without access control too, whose
    /// audience is the request's own.
    async fn refuse_private_target(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
        let auth = console_request_auth_context(&self.state, &self.headers, &self.uri)
            .ok_or(meerkat_core::OperationAuthorizationError::Unavailable)?;
        if let Some(runtime) = self.state.runtime.as_ref() {
            prime_access_cache_from_runtime_in_namespace(
                runtime,
                &auth.audience.controller(),
                self.registration
                    .as_ref()
                    .map_or("", |registration| registration.namespace()),
                first_read_reader(&self.state, self.registration.as_ref()),
                None,
            )
            .await;
        }
        if auth.audience.hides_agent(&self.public_identity) {
            return Err(meerkat_core::OperationAuthorizationError::Unavailable);
        }
        Ok(())
    }
}

/// Which reading of a runtime the app route makes, for the first read of
/// who the runtime's members are private to
/// ([`AccessController::record_private_owner_record`]): of a runtime the
/// console's aggregator serves, where the route took the runtime from that
/// aggregator (`registration`), and of the console's own runtime otherwise.
fn first_read_reader(
    state: &ConsoleJsonState,
    registration: Option<&crate::console_aggregator::ConsoleApplicationRuntime>,
) -> PrivateOwnerRecordReader {
    match (registration, state.console_aggregator.as_ref()) {
        (Some(_), Some(aggregator)) => PrivateOwnerRecordReader::ServedRuntime(aggregator.id()),
        _ => PrivateOwnerRecordReader::OwnRuntime,
    }
}

/// Identity/session association is read from native current member/continuity
/// ownership. A frame or client-supplied locator cannot manufacture it.
async fn authorize_session(
    state: &ConsoleJsonState,
    request: &Request,
    operation: Operation,
) -> Result<MobRuntime, ()> {
    authorize_session_in_namespace(
        state,
        request,
        operation,
        "",
        first_read_reader(state, None),
    )
    .await
}

async fn authorize_session_in_namespace(
    state: &ConsoleJsonState,
    request: &Request,
    operation: Operation,
    namespace: &str,
    reader: PrivateOwnerRecordReader,
) -> Result<MobRuntime, ()> {
    let runtime = state.runtime.as_ref().ok_or(())?;
    let live_members = match state
        .access
        .as_ref()
        .filter(|controller| controller.enabled())
    {
        Some(controller) => {
            prime_access_cache_from_runtime_in_namespace(
                runtime, controller, namespace, reader, None,
            )
            .await
        }
        None => BTreeSet::new(),
    };
    let handle = runtime.handle();
    // Every resolver refusal denies the session, so a stale runtime id (a
    // typed refusal) is denied exactly as when it resolved to nothing.
    let resolved = resolve_console_identity_control_target(
        "mcp_app_session",
        &handle,
        state
            .identity_runtime
            .as_ref()
            .map(crate::identity_first::PublicIdentityRuntime::runtime),
        state.visibility_policy.as_ref(),
        &request.identity,
    )
    .await
    .map_err(|_| ())?;
    if let Some((identity, registered, alias)) = resolved {
        if registered {
            let owner = state.identity_runtime.as_ref().ok_or(())?;
            let status = owner.status(&identity).await.map_err(|_| ())?;
            if let Some(access) = state.access.as_ref().filter(|access| access.enabled()) {
                // A live member's value was recorded above, as every route
                // records it; recording the identity again from its status
                // would give it a second value. An agent with no live
                // member is recorded from its own record alone, as the
                // priming above records it: what the spawn registry holds
                // under its name is of a spawn a tool made, which need not
                // be this agent, and decides nothing of it.
                if !live_members.contains(&namespace_console_identity(&request.identity, namespace))
                {
                    let mut labels = status.labels.clone();
                    crate::console_spawn::sanitize_unverified_lineage_labels(&mut labels);
                    access.record_agent_attributes(namespace_console_attributes(
                        AgentResourceAttributes {
                            identity: request.identity.clone(),
                            agent_id: status.agent_runtime_id.as_ref().map(ToString::to_string),
                            role: status.profile.as_ref().map(ToString::to_string),
                            labels,
                        },
                        namespace,
                    ));
                }
                access.record_current_runtime_aliases([(
                    namespace_console_identity(identity.as_str(), namespace),
                    status
                        .agent_runtime_id
                        .as_ref()
                        .map(|alias| namespace_console_identity(alias.as_str(), namespace)),
                )]);
            }
            if status
                .session_id
                .as_ref()
                .map(ToString::to_string)
                .as_deref()
                != Some(request.session_id.as_str())
            {
                if operation != Operation::Resolve {
                    return Err(());
                }
                let session_id =
                    meerkat_core::SessionId::parse(&request.session_id).map_err(|_| ())?;
                let owner = owner
                    .core_session_owner(&session_id)
                    .await
                    .map_err(|_| ())?;
                if owner.as_ref() != Some(&identity) {
                    return Err(());
                }
            }
            if operation == Operation::Resolve {
                return Ok(runtime.clone());
            }
        }
        if let Some(alias) = alias
            && alias.session_id.as_deref() == Some(request.session_id.as_str())
            && runtime_alias_visible_to_console(&handle, state.visibility_policy.as_ref(), &alias)
            && (operation == Operation::Resolve
                || alias.member.status != meerkat_mob::MobMemberStatus::Retiring)
        {
            return Ok(runtime.clone());
        }
    }
    let aliases = lookup_visible_member_alias_candidates_with_session(
        &handle,
        state.visibility_policy.as_ref(),
        &request.identity,
    )
    .await;
    if aliases.len() == 1
        && aliases[0].session_id.as_deref() == Some(request.session_id.as_str())
        && (operation == Operation::Resolve
            || aliases[0].member.status != meerkat_mob::MobMemberStatus::Retiring)
    {
        Ok(runtime.clone())
    } else {
        Err(())
    }
}

async fn route(
    state: ConsoleJsonState,
    request: Request,
    operation: Operation,
) -> Result<Routed, ()> {
    if state.runtime.is_some() {
        authorize_session(&state, &request, operation).await?;
        return Ok((state, request, None));
    }
    let aggregator = state.console_aggregator.as_ref().ok_or(())?;
    let mut selected = None;
    for candidate in aggregator.application_runtime_candidates(&request.identity) {
        if !aggregator.application_runtime_is_current(&candidate) {
            continue;
        }
        let mut local_state = state.clone();
        local_state.runtime = Some(candidate.runtime().clone());
        local_state.identity_runtime = candidate.identity_runtime();
        local_state.visibility_policy = candidate.visibility_policy();
        let mut local_request = request.clone();
        local_request.identity = candidate.identity.clone();
        if authorize_session_in_namespace(
            &local_state,
            &local_request,
            operation,
            candidate.namespace(),
            first_read_reader(&local_state, Some(&candidate)),
        )
        .await
        .is_ok()
            && aggregator.application_runtime_is_current(&candidate)
        {
            if selected.is_some() {
                return Err(());
            }
            selected = Some((local_state, local_request, Some(candidate)));
        }
    }
    selected.ok_or(())
}

async fn original_invocation(
    runtime: &MobRuntime,
    request: &Request,
) -> Result<McpAppInvocation, ()> {
    // The native owner projects accepted live results without blocking behind
    // the next model request and uses committed history for retained replay.
    // A browser frame never supplies the original result or its host carrier.
    let observations = runtime
        .read_tool_application_observations(&request.session_id)
        .await
        .map_err(|_| ())?;
    let mut found = None;
    for observation in observations {
        if observation.tool_call_id == request.tool_call_id {
            let invocation = observation
                .host_metadata
                .get(MCP_APPS_EXTENSION)
                .ok_or(())?;
            let invocation: McpAppInvocation =
                serde_json::from_value(invocation.clone()).map_err(|_| ())?;
            if tool_ui_resource_uri(&invocation.tool).is_none()
                || found.replace(invocation).is_some()
            {
                return Err(());
            }
        }
    }
    found.ok_or(())
}

fn cached_renderer_resource(
    original: &McpAppInvocation,
    uri: Option<&str>,
) -> Result<Option<Value>, ()> {
    if uri.is_none() || uri != tool_ui_resource_uri(&original.tool) {
        return Ok(None);
    }
    original
        .resource
        .as_ref()
        .map(serde_json::to_value)
        .transpose()
        .map_err(|_| ())
}

fn unavailable() -> axum::response::Response {
    let mut response = console_json_error(
        StatusCode::FORBIDDEN,
        "mcp_app_unavailable",
        "This tool app is unavailable for the current viewer or member",
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn execute(
    runtime: &MobRuntime,
    request: &Request,
    operation: ToolApplicationOperation,
    ingress: Arc<Ingress>,
) -> Result<Value, ()> {
    let session_id = meerkat_core::SessionId::parse(&request.session_id).map_err(|_| ())?;
    let control = ToolApplicationControlRequest::from_trusted_ingress(
        session_id,
        ToolApplicationRequest {
            tool_call_id: request.tool_call_id.clone(),
            extension: MCP_APPS_EXTENSION.into(),
            operation,
        },
        ingress,
    )
    .map_err(|_| ())?;
    let service = runtime.session_service().ok_or(())?;
    Arc::clone(service)
        .tool_application(control)
        .await
        .map_err(|error| {
            tracing::debug!(error = %error, "MCP app operation refused");
        })
}

async fn handle(
    state: ConsoleJsonState,
    resolver: Option<crate::unified_runtime::MobResolver>,
    headers: HeaderMap,
    uri: Uri,
    request: Request,
    operation: Operation,
) -> axum::response::Response {
    handle_noting_dispatch(state, resolver, headers, uri, request, operation, None).await
}

/// [`handle`], noting in `dispatched` the moment the operation enters the
/// member's tool application ([`execute`]): from then on its tool may have
/// run, whatever the route answers.
///
/// `resolver` is the host's mob resolver, absent on a router that carries
/// none. The request names its mob in its body (`mob_id`); the mob is
/// judged with the caller once the caller is known and before the route's
/// own rules, and what the route reads of a mob from there on is that
/// mob's ([`console_route_state`]).
async fn handle_noting_dispatch(
    state: ConsoleJsonState,
    resolver: Option<crate::unified_runtime::MobResolver>,
    headers: HeaderMap,
    uri: Uri,
    mut request: Request,
    operation: Operation,
    dispatched: Option<&std::sync::atomic::AtomicBool>,
) -> axum::response::Response {
    let Some(auth) = console_write_auth_context(&state, &headers, &uri) else {
        return console_json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Console app access requires authorization",
        );
    };
    // The app routes take no selector of mobs: a request that carries one
    // is one the route cannot read.
    if let Err(refusal) = super::route_mobs(&uri, super::MobsParameter::NotTaken) {
        return refusal.into_response();
    }
    // The route's reads are not all per mob yet (the session routing and
    // the caller it validates again are the launch mob's): it serves the
    // launch mob only.
    let (state, LaunchMobOnly(auth)) = match console_route_state_for_member(
        state,
        resolver.as_ref(),
        request.mob_id.take(),
        LaunchMobOnly(auth),
    )
    .await
    {
        Ok(served) => served,
        Err(refusal) => return refusal.into_response(),
    };
    if operation == Operation::CallTool
        && let Err(refusal) = auth.refuse_other_caller(request.expected_caller_scope.as_deref())
    {
        return refusal.into_response();
    }
    // A candidate launch calls no member's tool: 409 `candidate_launch`, the
    // REST form of the RPC surfaces' `-32047` refusal. Resolving and reading
    // an app's resource stay open.
    if operation == Operation::CallTool
        && state
            .runtime
            .as_ref()
            .is_some_and(|runtime| !runtime.speaks_for_composition())
    {
        return console_json_error(
            StatusCode::CONFLICT,
            "candidate_launch",
            "this gateway is a candidate launch and calls no member's tool; its members' work \
             belongs to the authoritative launch",
        );
    }
    if !apps_enabled(&state)
        || request.identity.trim().is_empty()
        || request.identity.len() > 1024
        || request.tool_call_id.trim().is_empty()
        || request.tool_call_id.len() > 1024
        || meerkat_core::SessionId::parse(&request.session_id).is_err()
        || crate::member_comms_id::validate_public_member_alias("identity", &request.identity)
            .is_err()
    {
        return unavailable();
    }
    let public_identity = request.identity.clone();
    // A retained renderer is history, including after session rotation. A
    // cache miss is upgraded to fresh resource admission before any native IO.
    let lookup_operation = if operation == Operation::ReadResource {
        Operation::Resolve
    } else {
        operation
    };
    let Ok((state, request, registration)) = route(state, request, lookup_operation).await else {
        return unavailable();
    };
    let mut ingress = Arc::new(Ingress::for_caller(
        (state.clone(), request.clone(), registration),
        headers,
        uri,
        public_identity,
        lookup_operation,
        auth,
    ));
    let Some(runtime) = state.runtime.as_ref() else {
        return unavailable();
    };
    if ingress.revalidate().is_err() {
        return unavailable();
    }
    let Ok(original) = original_invocation(runtime, &request).await else {
        return unavailable();
    };
    if ingress.revalidate_async().await.is_err() {
        return unavailable();
    }
    let cached_resource = if operation == Operation::ReadResource {
        match cached_renderer_resource(&original, request.uri.as_deref()) {
            Ok(resource) => resource,
            Err(()) => return unavailable(),
        }
    } else {
        None
    };
    if operation == Operation::ReadResource && cached_resource.is_none() {
        let mut fresh_ingress = (*ingress).clone();
        fresh_ingress.operation = Operation::ReadResource;
        ingress = Arc::new(fresh_ingress);
        if ingress.revalidate_async().await.is_err() {
            return unavailable();
        }
    }
    let mut response = if let Some(resource) = cached_resource {
        resource
    } else if operation == Operation::Resolve {
        // This advertises the host's action surface for the current member.
        // Exact tool permission and physical connection custody are checked
        // when an action enters native dispatch. A native capability probe here
        // would wait behind the running model turn and delay cached rendering.
        let can_call = !state.decisions.console.read_only
            && authorize_session_in_namespace(
                &state,
                &request,
                Operation::CallTool,
                ingress
                    .registration
                    .as_ref()
                    .map_or("", |registration| registration.namespace()),
                first_read_reader(&state, ingress.registration.as_ref()),
            )
            .await
            .is_ok()
            && console_request_auth_context(&state, &ingress.headers, &ingress.uri).is_some_and(
                |auth| {
                    auth.access_view.as_ref().is_none_or(|view| {
                        !view.enforced()
                            || view.allows_agent(ACTION_AGENT_SEND, &ingress.public_identity)
                    })
                },
            );
        json!({ "tool": original.tool, "arguments": original.arguments, "result": original.result,
            "resource": original.resource, "canCallTools": can_call })
    } else {
        let operation = match operation {
            Operation::ReadResource => match request.uri.clone() {
                Some(uri) => ToolApplicationOperation::ReadResource { uri },
                None => return unavailable(),
            },
            Operation::CallTool => match (request.name.clone(), request.arguments.clone()) {
                (Some(name), Some(arguments)) => {
                    ToolApplicationOperation::CallTool { name, arguments }
                }
                _ => return unavailable(),
            },
            Operation::Resolve => unreachable!(),
        };
        if let Some(dispatched) = dispatched {
            dispatched.store(true, std::sync::atomic::Ordering::Release);
        }
        match execute(runtime, &request, operation, ingress.clone()).await {
            Ok(value) => value,
            Err(()) => return unavailable(),
        }
    };
    if ingress.revalidate_async().await.is_err() {
        return unavailable();
    }
    if operation == Operation::Resolve
        && response.get("canCallTools").and_then(Value::as_bool) == Some(true)
    {
        let mut action_ingress = (*ingress).clone();
        action_ingress.operation = Operation::CallTool;
        response["canCallTools"] = Value::Bool(action_ingress.revalidate_async().await.is_ok());
        if ingress.revalidate().is_err() {
            return unavailable();
        }
    }
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(response),
    )
        .into_response()
}

pub(super) async fn resolve(
    State(state): State<ConsoleJsonState>,
    resolver: Option<axum::Extension<crate::unified_runtime::MobResolver>>,
    headers: HeaderMap,
    uri: Uri,
    Json(request): Json<Request>,
) -> axum::response::Response {
    let resolver = resolver.map(|axum::Extension(resolver)| resolver);
    handle(state, resolver, headers, uri, request, Operation::Resolve).await
}
pub(super) async fn read_resource(
    State(state): State<ConsoleJsonState>,
    resolver: Option<axum::Extension<crate::unified_runtime::MobResolver>>,
    headers: HeaderMap,
    uri: Uri,
    Json(request): Json<Request>,
) -> axum::response::Response {
    let resolver = resolver.map(|axum::Extension(resolver)| resolver);
    handle(
        state,
        resolver,
        headers,
        uri,
        request,
        Operation::ReadResource,
    )
    .await
}
pub(super) async fn call_tool(
    State(state): State<ConsoleJsonState>,
    resolver: Option<axum::Extension<crate::unified_runtime::MobResolver>>,
    headers: HeaderMap,
    uri: Uri,
    Json(request): Json<Request>,
) -> axum::response::Response {
    let resolver = resolver.map(|axum::Extension(resolver)| resolver);
    // The mob of the call, as its row keeps it: the id the request names,
    // and none for a call of the launch mob (a request that names no mob,
    // or the launch mob's id as this door knows it). A blank id names no
    // mob and is not kept: a stored record never holds one.
    let launch_mob = console_launch_mob(&state, resolver.as_ref()).await;
    let mob_of_the_call = request
        .mob_id
        .as_ref()
        .and_then(Value::as_str)
        .filter(|named| launch_mob.as_ref().map(meerkat_mob::MobId::as_str) != Some(*named))
        .filter(|named| crate::member_key::names_a_mob(&meerkat_mob::MobId::from(*named)));
    // Every tool call writes a row in the console audit log, among its tool
    // calls, whatever its tool does: the console cannot tell whether a tool
    // changes anything. The call and its row run on the server, so a caller
    // that goes away cuts neither short. A caller the console cannot
    // authenticate is answered 401 and writes none.
    let intent = state.console_audit.as_ref().and_then(|log| {
        let auth = console_write_auth_context(&state, &headers, &uri)?;
        Some(audit::ConsoleAuditIntent::tool_call(
            Arc::clone(log),
            &auth,
            crate::console_audit::target_of(&[
                (crate::console_audit::TARGET_MOB_FIELD, mob_of_the_call),
                ("identity", Some(request.identity.as_str())),
                ("tool", request.name.as_deref()),
            ]),
        ))
    });
    let Some(intent) = intent else {
        return handle(state, resolver, headers, uri, request, Operation::CallTool).await;
    };
    let answered = intent
        .run(
            async move {
                let dispatched = std::sync::atomic::AtomicBool::new(false);
                let response = handle_noting_dispatch(
                    state,
                    resolver,
                    headers,
                    uri,
                    request,
                    Operation::CallTool,
                    Some(&dispatched),
                )
                .await;
                let (parts, body) = response.into_parts();
                let body = axum::body::to_bytes(body, usize::MAX)
                    .await
                    .unwrap_or_default();
                audit::ToolCallAnswer {
                    parts,
                    body,
                    dispatched: dispatched.load(std::sync::atomic::Ordering::Acquire),
                }
            },
            lost_tool_call(),
            audit::tool_call_row,
        )
        .await
        .unwrap_or_else(lost_tool_call);
    axum::response::Response::from_parts(answered.parts, axum::body::Body::from(answered.body))
}

/// The answer to a tool call whose task ended without one: a server error,
/// as `console_json_error` answers it.
fn lost_tool_call() -> audit::ToolCallAnswer {
    let (mut parts, ()) = axum::http::Response::new(()).into_parts();
    parts.status = StatusCode::INTERNAL_SERVER_ERROR;
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    audit::ToolCallAnswer {
        parts,
        body: axum::body::Bytes::from(
            json!({
                "error": "internal_error",
                "message": "the tool call ended without an answer",
            })
            .to_string(),
        ),
        dispatched: false,
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn state(runtime: Option<MobRuntime>) -> ConsoleJsonState {
        ConsoleJsonState {
            session_fences: crate::auth::session_fence::ConsoleSessionFences::detached(),
            decisions: RuntimeDecisionState::local_console(
                crate::ConsolePolicy {
                    require_app_auth: false,
                    ui: crate::ConsoleUiConfig {
                        mcp_apps_sandbox_url: Some("https://apps.example.test/sandbox.html".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                None,
            ),
            runtime,
            module_runtime: None,
            contact_directory: None,
            event_log: None,
            gateway_peer_keys: None,
            identity_runtime: None,
            console_events: None,
            console_aggregator: None,
            mob_events: None,
            metadata_table: None,
            visibility_policy: Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
            snapshot_read_model: Default::default(),
            access: None,
            memory_panel: None,
            identity_roster: None,
            workgraph: None,
            topology: None,
            job_health_projection: None,
            governed_ingress: Default::default(),
            mob_announcements: Default::default(),
            durable_decisions: Default::default(),
            console_audit: None,
            console_attention: None,
            allowed_origins: Default::default(),
            listed_gateways: Default::default(),
            mcp_door: crate::http_console::ConsoleMcpDoor::Off,
        }
    }

    fn request(session_id: &meerkat_core::SessionId) -> Request {
        Request {
            identity: "review:apps".into(),
            session_id: session_id.to_string(),
            tool_call_id: "call-1".into(),
            uri: None,
            name: None,
            arguments: None,
            expected_caller_scope: None,
            mob_id: None,
        }
    }

    fn ingress(state: ConsoleJsonState, request: Request, operation: Operation) -> Ingress {
        Ingress {
            state,
            public_identity: request.identity.clone(),
            registration: None,
            request,
            operation,
            headers: HeaderMap::new(),
            uri: Uri::from_static("/console/mcp-apps/call-tool"),
            principal: None,
            requester: None,
        }
    }

    #[test]
    fn request_cannot_supply_a_result_or_runtime_authority() {
        let value = json!({ "identity": "review:apps", "sessionId": meerkat_core::SessionId::new(),
            "toolCallId": "call-1", "result": { "_meta": { "ui": {} } } });
        assert!(serde_json::from_value::<Request>(value).is_err());
    }

    #[test]
    fn effective_realm_config_gates_every_app_operation() -> Result<(), Box<dyn std::error::Error>>
    {
        let config = r#"
mcp_apps_sandbox_url = "https://apps.example.test/sandbox.html"
[realms.disabled]
mcp_apps_sandbox_url = " "
"#;
        let request = request(&meerkat_core::SessionId::new());
        for (realm, enabled) in [(None, true), (Some("disabled"), false)] {
            let mut state = state(None);
            state.decisions.console.ui =
                crate::console_config::load_console_ui_config_from_toml_for_realm(config, realm)?;
            for operation in [
                Operation::Resolve,
                Operation::ReadResource,
                Operation::CallTool,
            ] {
                assert_eq!(
                    ingress(state.clone(), request.clone(), operation)
                        .revalidate()
                        .is_ok(),
                    enabled,
                    "effective realm config must gate every HTTP app operation"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn view_only_grants_do_not_authorize_fresh_member_resource_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        let request = request(&meerkat_core::SessionId::new());
        for allow_send in [false, true] {
            let mut state = state(None);
            let mut actions = vec![ACTION_AGENT_VIEW.to_string()];
            if allow_send {
                actions.push(ACTION_AGENT_SEND.to_string());
            }
            state.access = Some(AccessController::new(crate::access::AccessControlConfig {
                enabled: true,
                admins: vec!["admin@example.test".into()],
                // This explicitly grants an anonymous caller on an open Console.
                rules: vec![crate::access::AccessRule {
                    id: "open-console-viewer".into(),
                    actions,
                    ..Default::default()
                }],
                ..Default::default()
            })?);
            assert!(
                ingress(state.clone(), request.clone(), Operation::Resolve)
                    .revalidate()
                    .is_ok()
            );
            for operation in [Operation::ReadResource, Operation::CallTool] {
                assert_eq!(
                    ingress(state.clone(), request.clone(), operation)
                        .revalidate()
                        .is_ok(),
                    allow_send
                );
                let mut read_only = state.clone();
                read_only.decisions.console.read_only = true;
                assert!(
                    ingress(read_only, request.clone(), operation)
                        .revalidate()
                        .is_err()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn cached_reads_select_only_the_original_declared_renderer()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut invocation: McpAppInvocation = serde_json::from_value(json!({
            "registration": {"server": "fixture", "connection": "original"},
            "tool": {"name": "view", "inputSchema": {},
                "_meta": {"ui": {"resourceUri": "ui://fixture/view"}}},
            "arguments": {}, "result": {"content": []},
            "resource": {"contents": [{"uri": "ui://fixture/view",
                "mimeType": "text/html;profile=mcp-app", "text": "<p>Original view</p>"}]}
        }))?;
        let original = serde_json::to_value(invocation.resource.as_ref())?;
        assert_eq!(
            cached_renderer_resource(&invocation, Some("ui://fixture/view")),
            Ok(Some(original))
        );
        for uri in [
            None,
            Some("ui://fixture/other"),
            Some("private://member/secret"),
        ] {
            assert_eq!(cached_renderer_resource(&invocation, uri), Ok(None));
        }
        invocation.resource = None;
        assert_eq!(
            cached_renderer_resource(&invocation, Some("ui://fixture/view")),
            Ok(None),
            "a missing retained resource requires fresh IO admission"
        );
        Ok(())
    }

    #[test]
    fn read_only_and_current_access_policy_reject_actions() {
        let mut state = state(None);
        state.decisions.console.read_only = true;
        let request = request(&meerkat_core::SessionId::new());
        assert!(
            ingress(state.clone(), request.clone(), Operation::CallTool)
                .revalidate()
                .is_err()
        );
        assert!(
            ingress(state.clone(), request.clone(), Operation::Resolve)
                .revalidate()
                .is_ok()
        );
        state.access = Some(
            AccessController::new(crate::access::AccessControlConfig {
                enabled: true,
                admins: vec!["admin@example.test".to_string()],
                ..Default::default()
            })
            .expect("valid test access controller"),
        );
        assert!(
            ingress(state, request, Operation::Resolve)
                .revalidate()
                .is_err()
        );
    }

    /// An app call runs for its caller by the console send rule. On a console
    /// that requires sign-in a person's call names that person (the issuer's
    /// `sub`, qualified by the issuer), and Core's control request takes it;
    /// a service and a token principal name no one. On an open console no
    /// call names anyone, a person who volunteers a token included.
    #[test]
    fn mcp_app_call_bound_to_caller() -> Result<(), Box<dyn std::error::Error>> {
        use super::super::console_human_admission_tests::{BOB, state as signed_in};
        use super::super::console_token_lapse_tests::{human_claims, now_seconds, token};

        let bearer = |claims: Value| -> Result<HeaderMap, Box<dyn std::error::Error>> {
            let mut headers = HeaderMap::new();
            let token = token(claims, Some(now_seconds() + 300));
            headers.insert(header::AUTHORIZATION, format!("Bearer {token}").parse()?);
            Ok(headers)
        };
        let uri = Uri::from_static("/console/mcp-apps/call-tool");
        let session = meerkat_core::SessionId::new();
        let ingress_for = |state: &ConsoleJsonState,
                           headers: HeaderMap|
         -> Result<Ingress, Box<dyn std::error::Error>> {
            let auth = console_write_auth_context(state, &headers, &uri)
                .ok_or("the console admits the caller")?;
            let request = request(&session);
            let public_identity = request.identity.clone();
            Ok(Ingress::for_caller(
                (state.clone(), request, None),
                headers,
                uri.clone(),
                public_identity,
                Operation::CallTool,
                auth,
            ))
        };

        let mut enforced = signed_in();
        enforced.decisions.console.ui.mcp_apps_sandbox_url =
            Some("https://apps.example.test/sandbox.html".into());
        let mut open = enforced.clone();
        open.decisions.console.require_app_auth = false;
        // An open console identifies a volunteered token for its access
        // policy only.
        open.access = Some(AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec![BOB.into()],
            ..Default::default()
        })?);
        let person = meerkat_core::PrincipalRef::in_domain(
            meerkat_core::PrincipalKind::Human,
            "oidc-sub-7",
            meerkat_core::TrustDomainId::new("oidc-issuer:https://trusted.meta.localhost")?,
        )?;
        let service = json!({ "sub": "svc:robot", "email": "svc:robot", "actor_type": "service" });
        let token_principal = json!({ "email": BOB, "provider": "google_oauth" });
        for (caller, state, headers, expected) in [
            (
                "a person on a console that requires sign-in",
                &enforced,
                bearer(human_claims())?,
                Some(person.clone()),
            ),
            ("a service", &enforced, bearer(service)?, None),
            (
                "a token principal",
                &enforced,
                bearer(token_principal)?,
                None,
            ),
            (
                "a person who volunteers a token on an open console",
                &open,
                bearer(human_claims())?,
                None,
            ),
            (
                "an anonymous caller of an open console",
                &open,
                HeaderMap::new(),
                None,
            ),
        ] {
            let ingress = ingress_for(state, headers)?;
            assert_eq!(
                ToolApplicationIngress::requester(&ingress),
                expected,
                "{caller}"
            );
        }

        let ingress = ingress_for(&enforced, bearer(human_claims())?)?;
        assert_eq!(ingress.principal(), Some(BOB), "access keeps the email");
        let control = ToolApplicationControlRequest::from_trusted_ingress(
            session.clone(),
            ToolApplicationRequest {
                tool_call_id: "call-1".into(),
                extension: MCP_APPS_EXTENSION.into(),
                operation: ToolApplicationOperation::CallTool {
                    name: "action".into(),
                    arguments: json!({}),
                },
            },
            Arc::new(ingress),
        )
        .map_err(|_| "a current caller's call submits")?;
        assert_eq!(
            control.requester(),
            Some(&person),
            "Core runs the call for the person"
        );
        Ok(())
    }

    #[tokio::test]
    async fn native_session_association_is_rechecked_after_admission()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::{
            build_empty_console_test_runtime, empty_identity_control_test_runtime,
            register_identity_control_test_binding, spawn_identity_control_test_member,
        };
        let (_directory, runtime) = build_empty_console_test_runtime("mcp-app-custody").await?;
        let member = "rt:review:apps:0";
        spawn_identity_control_test_member(&runtime, member, "review:apps").await?;
        let session = runtime
            .handle()
            .resolve_bridge_session_id_observation(&crate::member_comms_id::mob_member_id(member))
            .await
            .expect("native member session");
        let owner = empty_identity_control_test_runtime("mcp-app-custody")?;
        register_identity_control_test_binding(&owner, "review:apps", member, session.clone())
            .await?;
        let mut state = state(Some(runtime.clone()));
        state.identity_runtime = Some(crate::identity_first::PublicIdentityRuntime::new(
            owner.clone(),
            runtime,
        ));
        let receipt = ingress(state.clone(), request(&session), Operation::CallTool);
        assert!(receipt.revalidate_async().await.is_ok());
        assert!(
            authorize_session(
                &state,
                &request(&meerkat_core::SessionId::new()),
                Operation::Resolve
            )
            .await
            .is_err()
        );
        // The actor must refuse a receipt whose identity has moved to another
        // session, even while its old runtime member remains observable.
        register_identity_control_test_binding(
            &owner,
            "review:apps",
            member,
            meerkat_core::SessionId::new(),
        )
        .await?;
        assert!(receipt.revalidate_async().await.is_err());
        // Retained canonical ownership (Core's history still binds the old
        // session to the identity) permits historical display after the
        // identity rotates, while the old actor cannot authorize new IO.
        assert!(
            authorize_session(&state, &request(&session), Operation::Resolve)
                .await
                .is_ok()
        );
        assert!(
            authorize_session(&state, &request(&session), Operation::ReadResource)
                .await
                .is_err()
        );
        Ok(())
    }

    /// An identity-first member's app reads authorize on the session Core
    /// binds it to, over the mob's own bridge rather than a scripted double:
    /// the live session reads and calls tools, a session Core never bound is
    /// refused, and after a reset the old session still resolves through
    /// Core's history while only the successor's session reads.
    #[tokio::test]
    async fn identity_first_app_reads_authorize_on_cores_session_over_the_mob_bridge()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::build_empty_console_test_runtime;
        let (_directory, runtime) = build_empty_console_test_runtime("mcp-app-core").await?;
        let owner = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()?
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: "mcp-app-core".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                    runtime.handle(),
                ))),
                default_timeout: None,
            },
        ));
        let identity = crate::identity_first::AgentIdentity::parse("review:apps")?;
        owner
            .register(crate::identity_first::DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: std::collections::BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");
        let scope = owner
            .materialize(&identity)
            .await?
            .ok_or("Core holds review:apps live after the wake")?;
        let live = scope.session_id().clone();
        let mut state = state(Some(runtime.clone()));
        state.identity_runtime = Some(crate::identity_first::PublicIdentityRuntime::new(
            owner.clone(),
            runtime.clone(),
        ));
        for (operation, name) in [
            (Operation::ReadResource, "read_resource"),
            (Operation::CallTool, "call_tool"),
        ] {
            assert!(
                authorize_session(&state, &request(&live), operation)
                    .await
                    .is_ok(),
                "Core's live session must authorize {name}"
            );
        }
        let unbound = meerkat_core::SessionId::new();
        for (operation, name) in [
            (Operation::Resolve, "resolve"),
            (Operation::ReadResource, "read_resource"),
        ] {
            assert!(
                authorize_session(&state, &request(&unbound), operation)
                    .await
                    .is_err(),
                "a session Core never bound must refuse {name}"
            );
        }

        let successor = owner.reset(&identity).await?;
        let successor = successor
            .session_id()
            .cloned()
            .ok_or("a reset binds the identity to a fresh session")?;
        assert_ne!(successor, live);
        assert!(
            authorize_session(&state, &request(&live), Operation::ReadResource)
                .await
                .is_err(),
            "the session the reset retired must not read"
        );
        assert!(
            authorize_session(&state, &request(&live), Operation::Resolve)
                .await
                .is_ok(),
            "Core's history still owns the retired session for display"
        );
        assert!(
            authorize_session(&state, &request(&successor), Operation::ReadResource)
                .await
                .is_ok(),
            "the successor's session must read"
        );
        Ok(())
    }

    /// Authorizing an app call for a live identity-first member records the
    /// member's access value once, as the roster priming records it, so a
    /// repeated authorization publishes no access change.
    #[tokio::test]
    async fn app_authorization_records_a_live_member_once()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::build_empty_console_test_runtime;
        let (_directory, runtime) = build_empty_console_test_runtime("mcp-app-priming").await?;
        let owner = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()?
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: "mcp-app-priming".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                    runtime.handle(),
                ))),
                default_timeout: None,
            },
        ));
        let identity = crate::identity_first::AgentIdentity::parse("review:apps")?;
        owner
            .register(crate::identity_first::DurableAgentSpec {
                identity: identity.clone(),
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: std::collections::BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");
        let scope = owner
            .materialize(&identity)
            .await?
            .ok_or("Core holds review:apps live after the wake")?;
        let live = scope.session_id().clone();
        let mut state = state(Some(runtime.clone()));
        state.identity_runtime = Some(crate::identity_first::PublicIdentityRuntime::new(
            owner.clone(),
            runtime.clone(),
        ));
        let controller = AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec!["admin@example.test".into()],
            ..Default::default()
        })?;
        let publication = meerkat_authorization::publication::LocalAuthorizationPublication::new();
        controller
            .join_authorization_publication(publication.clone())
            .map_err(|_| "a fresh controller joins its first publication")?;
        state.access = Some(controller);
        let _first = authorize_session(&state, &request(&live), Operation::ReadResource).await;
        let quiet = publication
            .observe(|| ())
            .map_err(|_| "a quiet publication")?
            .1;
        for _ in 0..2 {
            let _again = authorize_session(&state, &request(&live), Operation::ReadResource).await;
        }
        assert!(
            quiet.check_current().is_ok(),
            "repeated app authorizations of a live member publish no access change"
        );
        Ok(())
    }

    /// A runtime with agent mob tools, so with the console's spawn registry,
    /// that holds an earlier tool spawn under `name`: the label
    /// `tier = vault`, made by the agent `planner`. Its roster is empty.
    async fn runtime_with_an_earlier_spawn_of(
        name: &str,
    ) -> Result<(tempfile::TempDir, MobRuntime), Box<dyn std::error::Error + Send + Sync>> {
        let directory = tempfile::tempdir()?;
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(json!({
            "id": "mcp-app-registry",
            "profiles": {
                "worker": {
                    "model": "gpt-5.5",
                    "runtime_mode": "turn_driven",
                    "tools": { "comms": true }
                }
            }
        }))?;
        let runtime = MobRuntime::bootstrap(
            crate::MobBootstrapSpec::ephemeral(
                definition,
                meerkat_mob::MobStorage::in_memory(),
                directory.path().to_path_buf(),
                16,
                None,
            )
            .expect("the fixture spec builds")
            .with_options(crate::MobBootstrapOptions {
                allow_ephemeral_sessions: true,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
            }),
        )
        .await?;
        let sink = crate::console_spawn::ConsoleSpawnSink::new(ConsoleEventStore::new());
        runtime.install_console_spawn_sink(sink.clone());
        sink.project_spawned_member(&crate::console_spawn::ConsoleSpawnSeed {
            mob_id: Some(runtime.handle().mob_id().to_string()),
            member_id: name.to_string(),
            identity: name.to_string(),
            initial_message: None,
            labels: std::collections::BTreeMap::from([("tier".to_string(), "vault".to_string())]),
            spawned_by: Some("planner".to_string()),
            spawned_by_session: None,
            session_id: None,
            via_tool: "mob_spawn_member".to_string(),
        })
        .await;
        assert_eq!(
            runtime
                .console_identity_labels()
                .await
                .labels_of_row(runtime.handle().mob_id().as_str(), name)
                .and_then(|labels| labels.get("tier"))
                .map(String::as_str),
            Some("vault"),
            "the spawn registry holds the earlier spawn's label under the name"
        );
        Ok((directory, runtime))
    }

    /// Who may view `review:apps` once an app session of it was authorized
    /// on `session`: a person granted the label only the earlier spawn
    /// carried, a person granted the agent that made that spawn, and a
    /// person granted the agent's own profile.
    async fn views_after_an_app_authorization(
        owner: Arc<crate::identity_first::IdentityRuntime>,
        runtime: MobRuntime,
        session: &meerkat_core::SessionId,
    ) -> Result<[bool; 3], Box<dyn std::error::Error + Send + Sync>> {
        const GRACE: &str = "grace@example.test";
        const DAVE: &str = "dave@example.test";
        const HEIDI: &str = "heidi@example.test";
        let mut state = state(Some(runtime.clone()));
        state.identity_runtime = Some(crate::identity_first::PublicIdentityRuntime::new(
            owner, runtime,
        ));
        let rule = |id: &str, subject: &str| crate::access::AccessRule {
            id: id.to_string(),
            subjects: vec![subject.to_string()],
            actions: vec![ACTION_AGENT_VIEW.to_string()],
            ..Default::default()
        };
        let controller = AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec!["admin@example.test".into()],
            rules: vec![
                crate::access::AccessRule {
                    match_labels: std::collections::BTreeMap::from([(
                        "tier".to_string(),
                        "vault".to_string(),
                    )]),
                    ..rule("grace-is-granted-the-vault", GRACE)
                },
                crate::access::AccessRule {
                    agents: vec!["planner".to_string()],
                    ..rule("dave-is-granted-the-planners-members", DAVE)
                },
                crate::access::AccessRule {
                    roles: vec!["worker".to_string()],
                    ..rule("heidi-is-granted-the-workers", HEIDI)
                },
            ],
            ..Default::default()
        })?;
        state.access = Some(controller.clone());
        // Whatever the authorization answers for the session, it has
        // recorded the agent for the access rules by then.
        let _answer = authorize_session(&state, &request(session), Operation::Resolve).await;
        Ok([GRACE, DAVE, HEIDI].map(|subject| {
            controller
                .view_for_subject(Some(subject))
                .can_view_agent("review:apps")
        }))
    }

    /// A registered agent the console's roster holds no row of is recorded
    /// from its own record alone: its profile as its role and the record's
    /// labels. What the console's spawn registry holds under its name is of
    /// a spawn a tool once made under that name, which need not be this
    /// agent: an allow by a label only that spawn carried does not reach
    /// the agent, nor does an allow on the agent that made that spawn. An
    /// allow by the agent's own profile does. Here Core holds the agent's
    /// member, and the roster the console reads does not.
    #[tokio::test]
    async fn a_registered_agent_with_no_roster_row_is_not_decided_by_a_spawn_of_its_name()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::{
            empty_identity_control_test_runtime, register_identity_control_test_binding,
        };
        let (_directory, runtime) = runtime_with_an_earlier_spawn_of("review:apps").await?;
        let owner = empty_identity_control_test_runtime("mcp-app-registry")?;
        let session = meerkat_core::SessionId::new();
        register_identity_control_test_binding(
            &owner,
            "review:apps",
            "rt:review:apps:0",
            session.clone(),
        )
        .await?;
        assert_eq!(
            views_after_an_app_authorization(Arc::clone(&owner), runtime, &session).await?,
            [false, false, true],
            "granted by a label of the earlier spawn, on the agent that made it, by the \
             agent's own profile"
        );
        Ok(())
    }

    /// The same for a registered agent that has no member anywhere.
    #[tokio::test]
    async fn a_registered_agent_with_no_member_is_not_decided_by_a_spawn_of_its_name()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::empty_identity_control_test_runtime;
        let (_directory, runtime) = runtime_with_an_earlier_spawn_of("review:apps").await?;
        let owner = empty_identity_control_test_runtime("mcp-app-registry-dormant")?;
        owner
            .register(crate::identity_first::DurableAgentSpec {
                identity: crate::identity_first::AgentIdentity::parse("review:apps")?,
                profile: meerkat_mob::ProfileName::from("worker"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: std::collections::BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .map_err(|error| format!("the identity registers: {error}"))?;
        assert_eq!(
            views_after_an_app_authorization(
                Arc::clone(&owner),
                runtime,
                &meerkat_core::SessionId::new()
            )
            .await?,
            [false, false, true],
            "granted by a label of the earlier spawn, on the agent that made it, by the \
             agent's own profile"
        );
        Ok(())
    }

    #[tokio::test]
    async fn aggregate_route_uses_native_session_and_rejects_replaced_registration()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::{
            build_empty_console_test_runtime, spawn_identity_control_test_member,
        };
        let (_directory, runtime) = build_empty_console_test_runtime("mcp-app-aggregate").await?;
        let member = "rt:review:apps:0";
        spawn_identity_control_test_member(&runtime, member, "review:apps").await?;
        let session = runtime
            .handle()
            .resolve_bridge_session_id_observation(&crate::member_comms_id::mob_member_id(member))
            .await
            .expect("native member session");
        let aggregator = MetaConsoleAggregator::in_memory();
        let register = || {
            aggregator.register_runtime_handles_with_policy(
                "runtime",
                "project",
                runtime.clone(),
                None,
                ConsoleEventStore::new(),
                Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
            );
        };
        register();
        let mut state = state(None);
        state.console_aggregator = Some(aggregator);
        let mut request = request(&session);
        request.identity = "project/review:apps".into();
        let public_identity = request.identity.clone();
        let (state, request, registration) = route(state, request, Operation::CallTool)
            .await
            .map_err(|()| "route refused")?;
        assert_eq!(request.identity, "review:apps");
        let mut receipt = ingress(state, request, Operation::CallTool);
        receipt.public_identity = public_identity;
        receipt.registration = registration;
        assert!(receipt.revalidate_async().await.is_ok());
        receipt
            .state
            .console_aggregator
            .as_ref()
            .expect("registered console aggregator")
            .register_runtime_handles_with_policy(
                "runtime",
                "project",
                runtime,
                None,
                ConsoleEventStore::new(),
                Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
            );
        assert!(receipt.revalidate_async().await.is_err());
        Ok(())
    }

    /// The record of who a runtime's members are private to, unreadable:
    /// every read of it fails.
    struct UnreadableRecord;

    #[async_trait::async_trait]
    impl crate::private_owners::MemberSpawnLog for UnreadableRecord {
        async fn spawns_after(
            &self,
            _cursor: u64,
            _limit: usize,
        ) -> Result<Option<crate::private_owners::MemberSpawnPage>, String> {
            Err("the mob's event log cannot be read".to_string())
        }
    }

    /// The app route of a console with no runtime of its own reads a runtime
    /// that the console's aggregator serves. While that runtime has not read
    /// who its members are private to, the one operator of a console that
    /// identifies nobody is kept apart; once the console no longer serves
    /// the runtime, the operator is kept apart no longer.
    #[tokio::test]
    async fn the_app_route_counts_a_served_runtime_only_while_its_console_serves_it()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::{
            build_empty_console_test_runtime, spawn_identity_control_test_member,
        };
        let (_directory, built) =
            build_empty_console_test_runtime("mcp-app-served-runtime").await?;
        let member = "rt:review:apps:0";
        spawn_identity_control_test_member(&built, member, "review:apps").await?;
        let session = built
            .handle()
            .resolve_bridge_session_id_observation(&crate::member_comms_id::mob_member_id(member))
            .await
            .expect("native member session");
        // The same mob, read through a runtime whose first read has failed.
        let runtime = MobRuntime::from_handle(built.handle());
        assert!(
            !runtime
                .private_owners()
                .seeded(&UnreadableRecord)
                .await
                .landed()
        );
        let aggregator = MetaConsoleAggregator::in_memory();
        aggregator.register_runtime_handles_with_policy(
            "runtime",
            "project",
            runtime.clone(),
            None,
            ConsoleEventStore::new(),
            Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
        );
        let controller = AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec!["admin@example.test".into()],
            ..Default::default()
        })?;
        let operator = controller.view_for_subject(None).on_console(false);
        let before = operator.kept_apart_from_other_people();
        let mut state = state(None);
        state.console_aggregator = Some(aggregator.clone());
        state.access = Some(controller.clone());
        let mut request = request(&session);
        request.identity = "project/review:apps".into();
        // The app route reads the served runtime, whatever it then answers.
        let routed = route(state, request, Operation::CallTool).await.is_ok();
        let after_the_app_route = operator.kept_apart_from_other_people();
        aggregator.unregister_runtime("runtime");
        super::super::prime_access_cache_from_aggregator(&aggregator, &controller).await;
        let once_no_longer_served = operator.kept_apart_from_other_people();
        assert_eq!(
            (before, after_the_app_route, once_no_longer_served),
            (false, true, false),
            "kept apart while the console serves the runtime that owes its read, and no longer \
             after (the route answered: {routed})"
        );
        Ok(())
    }

    /// The app route of a console that holds a runtime of its own reads that
    /// runtime as its own: while the runtime has not read who its members
    /// are private to, the one operator of a console that identifies nobody
    /// stays kept apart, whatever the console's aggregator serves.
    #[tokio::test]
    async fn the_app_route_counts_a_consoles_own_runtime_whatever_its_aggregator_serves()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::{
            build_empty_console_test_runtime, spawn_identity_control_test_member,
        };
        let (_directory, built) = build_empty_console_test_runtime("mcp-app-own-runtime").await?;
        let member = "rt:review:apps:0";
        spawn_identity_control_test_member(&built, member, "review:apps").await?;
        let session = built
            .handle()
            .resolve_bridge_session_id_observation(&crate::member_comms_id::mob_member_id(member))
            .await
            .expect("native member session");
        // The same mob, read through a runtime whose first read has failed.
        let runtime = MobRuntime::from_handle(built.handle());
        assert!(
            !runtime
                .private_owners()
                .seeded(&UnreadableRecord)
                .await
                .landed()
        );
        // The console's aggregator serves no runtime.
        let aggregator = MetaConsoleAggregator::in_memory();
        let controller = AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec!["admin@example.test".into()],
            ..Default::default()
        })?;
        let operator = controller.view_for_subject(None).on_console(false);
        let before = operator.kept_apart_from_other_people();
        let mut state = state(Some(runtime));
        state.console_aggregator = Some(aggregator.clone());
        state.access = Some(controller.clone());
        // The app route reads the console's own runtime, whatever it then
        // answers.
        let routed = route(state, request(&session), Operation::CallTool)
            .await
            .is_ok();
        let after_the_app_route = operator.kept_apart_from_other_people();
        super::super::prime_access_cache_from_aggregator(&aggregator, &controller).await;
        let after_the_served_runtimes_are_read = operator.kept_apart_from_other_people();
        assert_eq!(
            (
                before,
                after_the_app_route,
                after_the_served_runtimes_are_read
            ),
            (false, true, true),
            "kept apart for as long as the console's own runtime owes its read (the route \
             answered: {routed})"
        );
        Ok(())
    }

    /// A candidate launch calls no member's tool: its call-tool answers 409
    /// `candidate_launch` before anything is resolved, while resolving an app
    /// stays open. An authoritative launch's call-tool is not refused so: it
    /// answers as its admission decides (here, unavailable).
    #[tokio::test]
    async fn a_candidate_launch_calls_no_app_tool()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::build_empty_console_test_runtime_as;
        use crate::mob_composition_manifest::CompositionAuthority;

        let mut answers = Vec::new();
        for (label, authority) in [
            ("candidate", CompositionAuthority::NonAuthoritative),
            ("authoritative", CompositionAuthority::Authoritative),
        ] {
            let (_directory, runtime) =
                build_empty_console_test_runtime_as(&format!("mcp-app-{label}"), authority).await?;
            let request = request(&meerkat_core::SessionId::new());
            let call = handle(
                state(Some(runtime.clone())),
                None,
                HeaderMap::new(),
                Uri::from_static("/console/mcp-apps/call-tool"),
                request.clone(),
                Operation::CallTool,
            )
            .await;
            let call_status = call.status();
            let call_body: Value =
                serde_json::from_slice(&axum::body::to_bytes(call.into_body(), usize::MAX).await?)?;
            let resolve = handle(
                state(Some(runtime)),
                None,
                HeaderMap::new(),
                Uri::from_static("/console/mcp-apps/resolve"),
                request,
                Operation::Resolve,
            )
            .await;
            answers.push((call_status, call_body["error"].clone(), resolve.status()));
        }
        assert_eq!(
            answers,
            vec![
                (
                    StatusCode::CONFLICT,
                    json!("candidate_launch"),
                    StatusCode::FORBIDDEN
                ),
                (
                    StatusCode::FORBIDDEN,
                    json!("mcp_app_unavailable"),
                    StatusCode::FORBIDDEN
                ),
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn unavailable_responses_are_not_cacheable() {
        let response = handle(
            state(None),
            None,
            HeaderMap::new(),
            Uri::from_static("/console/mcp-apps/resolve"),
            request(&meerkat_core::SessionId::new()),
            Operation::Resolve,
        )
        .await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .expect("cache-control header"),
            "no-store"
        );
    }

    /// An app of a member private to a person is unavailable to every other
    /// caller, on a console without access configuration too: the async
    /// admission primes the caller's audience from the live roster before it
    /// refuses, and the admission's own check refuses once that audience
    /// knows the member.
    #[tokio::test]
    async fn an_app_of_a_private_member_is_unavailable_to_another_caller()
    -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        use super::super::tests::build_empty_console_test_runtime;
        let (_directory, runtime) = build_empty_console_test_runtime("mcp-app-private").await?;
        let member = "rt:review:apps:0";
        runtime
            .handle()
            .spawn_spec(
                SpawnMemberSpec::from_wire(
                    "worker".to_string(),
                    crate::member_comms_id::mob_member_id_str(member).into_owned(),
                    Some("A private member's app.".into()),
                    None,
                    None,
                )
                .with_labels(std::collections::BTreeMap::from([
                    ("agent_identity".to_string(), "review:apps".to_string()),
                    (
                        crate::access::PRIVATE_TO_LABEL.to_string(),
                        "console-caller:v1:aa".to_string(),
                    ),
                ])),
            )
            .await?;
        let session = runtime
            .handle()
            .resolve_bridge_session_id_observation(&crate::member_comms_id::mob_member_id(member))
            .await
            .expect("native member session");

        let cold = ingress(
            state(Some(runtime.clone())),
            request(&session),
            Operation::CallTool,
        );
        assert!(
            cold.revalidate_async().await.is_err(),
            "the async admission primes the caller's audience and refuses"
        );
        let mut shared = state(Some(runtime.clone()));
        let access = AccessController::disabled();
        prime_access_cache_from_runtime(&runtime, &access).await;
        shared.access = Some(access);
        assert!(
            ingress(shared, request(&session), Operation::Resolve)
                .revalidate()
                .is_err(),
            "the admission's own check refuses a primed private target"
        );
        Ok(())
    }

    /// A runtime that keeps a console audit log (it has a state directory)
    /// over a mob whose id starts with `tag`, and its open console.
    async fn audited_console(
        tag: &str,
        state_dir: &std::path::Path,
    ) -> (crate::UnifiedRuntime, axum::Router) {
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"mcp-app-audit-{tag}-{}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
            uuid::Uuid::new_v4().simple()
        ))
        .expect("mob definition");
        let runtime = Box::pin(
            crate::UnifiedRuntime::builder()
                .definition(definition)
                .persistent_state(state_dir)
                .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
                .build(),
        )
        .await
        .expect("runtime builds");
        let router = runtime.build_console_json_router(RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        ));
        (runtime, router)
    }

    /// A tool call for a member the fixture does not have, which the
    /// console refuses before any tool runs.
    fn tool_call_of_no_member(tool_call_id: &str) -> serde_json::Value {
        serde_json::json!({
            "identity": "worker-1",
            "sessionId": meerkat_core::SessionId::new().to_string(),
            "toolCallId": tool_call_id,
            "name": "file_ticket",
            "arguments": {},
        })
    }

    /// One tool call on `router`: its status and its JSON body (`null` for
    /// a body that is no JSON).
    async fn post_call_tool(
        router: &axum::Router,
        body: &serde_json::Value,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        use tower::ServiceExt;
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/console/mcp-apps/call-tool")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .expect("request");
        let response = router.clone().oneshot(request).await.expect("the answer");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the answer's body");
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    /// The tool call rows `runtime`'s console audit log keeps, oldest
    /// first, each as the JSON it is stored as.
    async fn tool_call_rows(runtime: &crate::UnifiedRuntime) -> Vec<serde_json::Value> {
        let log = runtime
            .console_audit_log()
            .expect("the runtime keeps a console audit log");
        log.page_in(crate::console_audit::ConsoleAuditSet::ToolCalls, None, 500)
            .await
            .expect("the tool call rows read")
            .records
            .into_iter()
            .map(|row| serde_json::Value::Object(row.fields))
            .collect()
    }

    /// A tool call's audit row names the mob the call named: a call that
    /// names an id the host does not serve is refused for that id, and its
    /// row keeps the id beside the member and the tool.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tool_call_that_names_a_mob_the_host_does_not_serve_writes_its_row_with_that_id() {
        let state_dir = tempfile::tempdir().expect("tempdir");
        let (runtime, router) = audited_console("absent", state_dir.path()).await;
        let absent = "mcp-app-audit-rows-absent-mob";
        let mut call = tool_call_of_no_member("call-absent");
        call["mob_id"] = serde_json::json!(absent);
        let (status, answer) = post_call_tool(&router, &call).await;
        assert_eq!(
            (status, &answer["error"]),
            (
                axum::http::StatusCode::NOT_FOUND,
                &serde_json::json!("foreign_mob_target")
            ),
            "the call is refused for the mob it names: {answer}"
        );
        let rows = tool_call_rows(&runtime).await;
        assert_eq!(rows.len(), 1, "the call writes one row: {rows:?}");
        let target = &rows[0]["target"];
        assert_eq!(
            target["mob_id"],
            serde_json::json!(absent),
            "the row names the mob the call named: {target}"
        );
        assert_eq!(
            target["identity"],
            serde_json::json!("worker-1"),
            "{target}"
        );
        assert_eq!(target["tool"], serde_json::json!("file_ticket"), "{target}");
        runtime.shutdown().await;
    }

    /// A tool call that names no mob, a `null` mob or the host's own mob by
    /// its id is a call of the host's own mob: its row names the member and
    /// the tool and no mob, the row such a call always wrote.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tool_call_of_the_hosts_own_mob_writes_a_row_that_names_no_mob() {
        let state_dir = tempfile::tempdir().expect("tempdir");
        let (runtime, router) = audited_console("own", state_dir.path()).await;
        let own_mob = runtime.mob_id();
        for (tool_call_id, mob_id) in [
            ("call-no-mob", None),
            ("call-null-mob", Some(serde_json::Value::Null)),
            ("call-own-mob", Some(serde_json::json!(own_mob.as_str()))),
        ] {
            let mut call = tool_call_of_no_member(tool_call_id);
            if let Some(mob_id) = mob_id {
                call["mob_id"] = mob_id;
            }
            let (status, answer) = post_call_tool(&router, &call).await;
            assert_ne!(
                answer["error"],
                serde_json::json!("foreign_mob_target"),
                "{tool_call_id}: a call of the host's own mob is not refused for its mob: \
                 {status} {answer}"
            );
        }
        let rows = tool_call_rows(&runtime).await;
        assert_eq!(rows.len(), 3, "each call writes one row: {rows:?}");
        for row in &rows {
            assert_eq!(
                row["target"],
                serde_json::json!({"identity": "worker-1", "tool": "file_ticket"}),
                "the row names the member and the tool and no mob: {row}"
            );
        }
        runtime.shutdown().await;
    }

    /// A tool call the console refuses for the mob it names writes its
    /// audit row like every tool call whose caller the console knows: one
    /// row, recorded as refused, with the refusal's status and kind.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tool_call_refused_for_its_mob_writes_its_audit_row() {
        let state_dir = tempfile::tempdir().expect("tempdir");
        let (runtime, router) = audited_console("refused", state_dir.path()).await;
        let mut call = tool_call_of_no_member("call-refused");
        call["mob_id"] = serde_json::json!("mcp-app-audit-rows-absent-mob");
        let (status, _) = post_call_tool(&router, &call).await;
        assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
        let rows = tool_call_rows(&runtime).await;
        assert_eq!(rows.len(), 1, "the refused call writes one row: {rows:?}");
        let row = &rows[0];
        assert_eq!(
            row["method"],
            serde_json::json!("/console/mcp-apps/call-tool"),
            "{row}"
        );
        assert_eq!(row["outcome"], serde_json::json!("refused"), "{row}");
        assert_eq!(row["code"], serde_json::json!(404), "{row}");
        assert_eq!(
            row["kind"],
            serde_json::json!("foreign_mob_target"),
            "{row}"
        );
        runtime.shutdown().await;
    }

    /// A tool call that names a blank mob (an empty id, or white space
    /// alone) names no mob. It is refused for the id it names, and its row
    /// names the member and the tool and no mob: no row holds a blank mob,
    /// which a reading of a stored record would take for no mob at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tool_call_that_names_a_blank_mob_writes_a_row_that_names_no_mob() {
        let state_dir = tempfile::tempdir().expect("tempdir");
        let (runtime, router) = audited_console("blank", state_dir.path()).await;
        let blank_ids = ["", " ", "\t "];
        for (index, blank) in blank_ids.iter().enumerate() {
            let mut call = tool_call_of_no_member(&format!("call-blank-{index}"));
            call["mob_id"] = serde_json::json!(blank);
            let (status, answer) = post_call_tool(&router, &call).await;
            assert_eq!(
                (status, &answer["error"]),
                (
                    axum::http::StatusCode::NOT_FOUND,
                    &serde_json::json!("foreign_mob_target")
                ),
                "a call that names the blank mob {blank:?} is refused for it: {answer}"
            );
        }
        let rows = tool_call_rows(&runtime).await;
        assert_eq!(
            rows.len(),
            blank_ids.len(),
            "each call writes one row: {rows:?}"
        );
        for row in &rows {
            assert_eq!(
                row["target"],
                serde_json::json!({"identity": "worker-1", "tool": "file_ticket"}),
                "the row names the member and the tool and no mob: {row}"
            );
            assert_eq!(row["outcome"], serde_json::json!("refused"), "{row}");
        }
        runtime.shutdown().await;
    }
}
