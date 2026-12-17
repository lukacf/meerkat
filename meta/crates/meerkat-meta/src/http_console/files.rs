//! The local Console's file surface. Each request resolves a fresh caller and
//! addresses the launch mob. Only bounded raw byte frames cross the byte routes.
pub(super) mod send;

use super::{ConsoleCallerRefusal, ConsoleHttpAuthContext, ConsoleJsonState, MobRuntime};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, FromRequest, Path, Request, State, rejection::PathRejection},
    http::{HeaderValue, StatusCode, header},
    middleware::map_response,
    response::{IntoResponse, Response},
    routing::post,
};
use meerkat_core::{PrincipalKind, PrincipalRef};
use meerkat_files::{FileCommand, FileError, FileRange, MAX_CHUNK_BYTES};
use serde::Deserialize;
use serde_json::{Map, Value, json};

const EXPECTED_CALLER: &str = "x-meerkat-expected-caller-scope";

pub(super) fn routes() -> Router<ConsoleJsonState> {
    Router::new()
        .route(
            "/console/files/v1/{operation}",
            post(control).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/console/files/v1/chunks/{upload_id}/{attempt}/{offset}",
            post(chunk).layer(DefaultBodyLimit::max(MAX_CHUNK_BYTES)),
        )
        .layer(map_response(|mut response: Response| async {
            let headers = response.headers_mut();
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            headers.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            response
        }))
}

pub(super) fn advertise(body: &mut Value, state: &ConsoleJsonState, auth: &ConsoleHttpAuthContext) {
    if actor(state, auth).is_some() && runtime(state).is_ok() {
        body["files"] = json!({
            "available": true,
            "can_manage": !state.decisions.console.read_only,
            "can_send": send::supported(state),
        });
    }
}

fn actor(state: &ConsoleJsonState, auth: &ConsoleHttpAuthContext) -> Option<PrincipalRef> {
    // Use exactly the qualified human Console sends carry as requester.
    auth.verification.as_ref()?;
    auth.sender(&state.decisions).requester
}

fn runtime(state: &ConsoleJsonState) -> Result<&MobRuntime, FileError> {
    state
        .runtime
        .as_ref()
        .filter(|runtime| runtime.files_configured() && runtime.speaks_for_composition())
        .ok_or(FileError::Unavailable)
}

struct Caller {
    auth: ConsoleHttpAuthContext,
    principal: PrincipalRef,
}

impl Caller {
    fn resolve(
        state: &ConsoleJsonState,
        request: &Request,
        media_type: &str,
    ) -> Result<Self, Problem> {
        let headers = request.headers();
        let auth = super::console_write_auth_context(state, headers, request.uri())
            .ok_or(Problem::Unauthenticated)?;
        let principal = actor(state, &auth).ok_or(Problem::Unauthenticated)?;
        let mut values = headers.get_all(EXPECTED_CALLER).iter();
        let expected = values
            .next()
            .map(HeaderValue::to_str)
            .transpose()
            .map_err(|_| FileError::InvalidRequest)?;
        if values.next().is_some() || request.uri().query().is_some() {
            return Err(FileError::InvalidRequest.into());
        }
        auth.refuse_other_caller(expected)?;
        runtime(state)?;
        if !headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case(media_type))
        {
            return Err(Problem::MediaType);
        }
        Ok(Self { auth, principal })
    }

    fn check(&self, runtime: &MobRuntime) -> Result<(), Problem> {
        if !runtime.speaks_for_composition() {
            return Err(FileError::Unavailable.into());
        }
        super::refuse_unless_current(self.auth.verification.as_ref())?;
        Ok(())
    }
}

async fn frame(state: &ConsoleJsonState, request: Request) -> Result<Bytes, FileError> {
    Bytes::from_request(request, state).await.map_err(|err| {
        if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
            FileError::TooLarge
        } else {
            FileError::InvalidRequest
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberRequest {
    member: String,
}

/// Both lookup and issue require a live visible member in the caller's
/// audience. A previously resolved principal is never proof of current access.
async fn recipient(
    state: &ConsoleJsonState,
    caller: &Caller,
    member: &str,
) -> Result<(String, PrincipalRef), FileError> {
    let runtime = runtime(state)?;
    let candidates = super::lookup_visible_member_alias_candidates_with_session(
        &runtime.handle(),
        state.visibility_policy.as_ref(),
        member,
    )
    .await;
    let [alias] = candidates.as_slice() else {
        return Err(FileError::NotFound);
    };
    super::console_send_gate_of(
        &state.decisions,
        Some(runtime),
        None,
        state.console_aggregator.as_ref(),
        state.access.as_ref(),
        Some(&caller.auth.audience),
        &alias.identity,
    )
    .await
    .map_err(|_| FileError::NotFound)?;
    check_audience(caller, &alias.identity)?;
    let principal = runtime
        .file_member_principal(&alias.member.agent_identity)
        .await
        .map_err(|_| FileError::NotFound)?;
    Ok((alias.identity.clone(), principal))
}

fn check_audience(caller: &Caller, identity: &str) -> Result<(), FileError> {
    let view = caller.auth.audience.refreshed();
    if view.hides_agent(identity)
        || view.withholds_unknown_member(identity)
        || (view.enforced()
            && (!view.allows_agent(super::ACTION_AGENT_VIEW, identity)
                || !view.allows_agent(super::ACTION_AGENT_SEND, identity)))
    {
        return Err(FileError::NotFound);
    }
    Ok(())
}

async fn check_grantee(
    state: &ConsoleJsonState,
    caller: &Caller,
    grantee: &PrincipalRef,
) -> Result<String, FileError> {
    // Only the live member roster can prove a recipient is in this
    // audience. A shared issuer alone cannot authorize another person.
    if !matches!(
        grantee.kind,
        PrincipalKind::PersonalAgent | PrincipalKind::SharedAgent
    ) {
        return Err(FileError::Denied);
    }
    let member = runtime(state)?
        .file_member_for_principal(grantee)
        .await
        .map_err(|_| FileError::NotFound)?;
    let alias = crate::member_comms_id::runtime_alias_str(member.as_str());
    let (identity, principal) = recipient(state, caller, &alias).await?;
    if &principal != grantee {
        return Err(FileError::NotFound);
    }
    Ok(identity)
}

async fn control(
    State(state): State<ConsoleJsonState>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Response, Problem> {
    let caller = Caller::resolve(&state, &request, "application/json")?;
    let Path(operation) = path.map_err(|_| FileError::InvalidRequest)?;
    let body = frame(&state, request).await?;
    match operation.as_str() {
        "send" => {
            require_write(&state)?;
            send::dispatch(&state, caller, &body).await
        }
        "range" => {
            let range: FileRange =
                serde_json::from_slice(&body).map_err(|_| FileError::InvalidRequest)?;
            execute(&state, caller, move |service, caller| {
                let bytes = service.read_range(
                    &caller.principal,
                    &range.file,
                    range.offset,
                    range.length,
                )?;
                Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
            })
            .await
        }
        "member" => {
            require_write(&state)?;
            let MemberRequest { member } =
                serde_json::from_slice(&body).map_err(|_| FileError::InvalidRequest)?;
            let (identity, principal) = recipient(&state, &caller, &member).await?;
            caller.check(runtime(&state)?)?;
            check_audience(&caller, &identity)?;
            Ok(Json(json!({"principal":principal})).into_response())
        }
        _ => {
            let mut object: Map<String, Value> =
                serde_json::from_slice(&body).map_err(|_| FileError::InvalidRequest)?;
            if object
                .insert("op".into(), Value::String(operation))
                .is_some()
            {
                return Err(FileError::InvalidRequest.into());
            }
            let command: FileCommand = serde_json::from_value(Value::Object(object))
                .map_err(|_| FileError::InvalidRequest)?;
            if command.is_mutating() {
                require_write(&state)?;
            }
            let audience = match &command {
                FileCommand::Share { grantee, .. } => {
                    Some(check_grantee(&state, &caller, grantee).await?)
                }
                _ => None,
            };
            execute(&state, caller, move |service, caller| {
                if let Some(identity) = audience {
                    check_audience(caller, &identity)?;
                }
                Ok(Json(service.command(&caller.principal, command)?).into_response())
            })
            .await
        }
    }
}

fn require_write(state: &ConsoleJsonState) -> Result<(), Problem> {
    if state.decisions.console.read_only {
        return Err(Problem::ReadOnly);
    }
    Ok(())
}

async fn chunk(
    State(state): State<ConsoleJsonState>,
    path: Result<Path<(String, u64, u64)>, PathRejection>,
    request: Request,
) -> Result<Response, Problem> {
    let caller = Caller::resolve(&state, &request, "application/octet-stream")?;
    require_write(&state)?;
    let Path((upload_id, attempt, offset)) = path.map_err(|_| FileError::InvalidRequest)?;
    let bytes = frame(&state, request).await?;
    execute(&state, caller, move |service, caller| {
        Ok(
            Json(service.append(&caller.principal, &upload_id, attempt, offset, &bytes)?)
                .into_response(),
        )
    })
    .await
}

// Opening the service can involve durable recovery. Resolve it off the async
// executor and check the same login again immediately before the operation.
async fn execute(
    state: &ConsoleJsonState,
    caller: Caller,
    run: impl FnOnce(&meerkat_files::FileService, &Caller) -> Result<Response, FileError>
    + Send
    + 'static,
) -> Result<Response, Problem> {
    let runtime = runtime(state)?.clone();
    tokio::task::spawn_blocking(move || {
        let service = runtime.file_service().map_err(|_| FileError::Unavailable)?;
        caller.check(&runtime)?;
        Ok(run(&service, &caller)?)
    })
    .await
    .map_err(|_| FileError::Unavailable)?
}

enum Problem {
    Unauthenticated,
    FileMessageDenied,
    FileMemberStartup,
    Caller(ConsoleCallerRefusal),
    ReadOnly,
    MediaType,
    File(FileError),
}
impl From<FileError> for Problem {
    fn from(error: FileError) -> Self {
        Self::File(error)
    }
}
impl From<ConsoleCallerRefusal> for Problem {
    fn from(error: ConsoleCallerRefusal) -> Self {
        Self::Caller(error)
    }
}
impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Sign in as a person to use files.".into(),
            ),
            Self::FileMessageDenied => (
                StatusCode::FORBIDDEN,
                FileError::Denied.code(),
                "Check that you and this agent can read every attached revision and that you may message this agent.".into(),
            ),
            Self::FileMemberStartup => (
                StatusCode::UNPROCESSABLE_ENTITY,
                FileError::Unsupported.code(),
                "The agent could not start. Check its startup status, comms = true and shared_files tools before retrying. No message was dispatched.".into(),
            ),
            Self::Caller(error) => (
                match error {
                    ConsoleCallerRefusal::Changed => StatusCode::CONFLICT,
                    ConsoleCallerRefusal::NotCurrent => StatusCode::UNAUTHORIZED,
                },
                error.kind(),
                error.message().into(),
            ),
            Self::ReadOnly => (
                StatusCode::FORBIDDEN,
                "read_only",
                "This Console is read-only.".into(),
            ),
            Self::MediaType => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "Unexpected file request content type.".into(),
            ),
            Self::File(error) => {
                let status = match error {
                    FileError::InvalidRequest => StatusCode::BAD_REQUEST,
                    FileError::InvalidRange => StatusCode::RANGE_NOT_SATISFIABLE,
                    FileError::NotFound => StatusCode::NOT_FOUND,
                    FileError::Denied => StatusCode::FORBIDDEN,
                    FileError::Conflict => StatusCode::CONFLICT,
                    FileError::Expired => StatusCode::GONE,
                    FileError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                    FileError::OwnerQuota | FileError::TotalQuota => {
                        StatusCode::INSUFFICIENT_STORAGE
                    }
                    FileError::Integrity | FileError::Unsupported => {
                        StatusCode::UNPROCESSABLE_ENTITY
                    }
                    FileError::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                };
                (status, error.code(), error.to_string())
            }
        };
        (status, Json(json!({"code":code,"message":message}))).into_response()
    }
}
