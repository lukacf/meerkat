//! HTTP management validates the site, login and expected Console scope.
//! The credential owner implements all issuance, retention and revocation.
use super::{ConsoleHttpAuthContext, ConsoleJsonState};
use crate::auth::mcp::{self, Action, Answer as Change, Permission, Refusal};
pub(super) use crate::auth::mcp::{Grants, PREFIX};
use crate::console_audit::{ConsoleAuditActor, ConsoleAuditEntry, Identifiers};
use axum::Json;
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn authoritative(state: &ConsoleJsonState) -> bool {
    state
        .runtime
        .as_ref()
        .is_none_or(crate::MobRuntime::speaks_for_composition)
}

pub(super) fn available(state: &ConsoleJsonState) -> bool {
    mcp::enabled(&state.decisions, authoritative(state))
}

#[derive(Clone)]
pub(super) enum Access {
    Console,
    Legacy,
    Scoped(BTreeSet<Permission>),
}

impl Action {
    fn audit_method(&self) -> Option<&'static str> {
        match self {
            Self::Issue {} => Some("/console/mcp/token/issue"),
            Self::Revoke {} => Some("/console/mcp/token/revoke"),
            Self::Status {} | Self::List {} => None,
            Self::Create { .. } => Some("/console/mcp/token/create"),
            Self::RevokeNamed { .. } => Some("/console/mcp/token/revoke_named"),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Management {
    expected_caller_scope: String,
    #[serde(flatten)]
    action: Action,
}

type Answer = Result<Value, StatusCode>;

fn present(change: Result<Change, Refusal>) -> Answer {
    let answer = change.map_err(|refusal| match refusal {
        Refusal::Invalid => StatusCode::UNPROCESSABLE_ENTITY,
        Refusal::Missing => StatusCode::NOT_FOUND,
        Refusal::LoginRequired => StatusCode::UNAUTHORIZED,
        Refusal::Forbidden => StatusCode::FORBIDDEN,
        Refusal::Capacity => StatusCode::TOO_MANY_REQUESTS,
        Refusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
    })?;
    Ok(match answer {
        Change::Legacy { expires_at, issued } => {
            let mut response = json!({"expires_at":expires_at});
            if let Some(secret) = issued {
                response["token"] = Value::String(secret.present());
            }
            response
        }
        Change::Created {
            id,
            secret,
            created_at,
            expires_at,
        } => {
            json!({"id":id,"token":secret.present(),"created_at":created_at,"expires_at":expires_at})
        }
        Change::Revoked { id, revoked_at } => json!({"id":id,"revoked_at":revoked_at}),
        Change::Listed {
            tokens,
            durable,
            legacy_expires_at,
        } => json!({"tokens":tokens,"durable":durable,"legacy_expires_at":legacy_expires_at}),
    })
}

impl ConsoleJsonState {
    pub(super) fn resolve_mcp_caller(
        &self,
        grants: &Grants,
        token: &str,
    ) -> Option<(ConsoleHttpAuthContext, Access)> {
        if !available(self) {
            return None;
        }
        let (caller, scopes) = grants.resolve(&self.decisions, &self.session_fences, token)?;
        let access = scopes.map_or(Access::Legacy, Access::Scoped);
        let mut context = super::console_caller_auth_context(caller, self.access.as_ref());
        // The memory panel's projection also controls history, aggregates
        // and cross-runtime reads. Keep one visibility rule for all of them.
        if matches!(&access, Access::Scoped(scopes) if !scopes.contains(&Permission::ApprovalsRead))
        {
            context.audience = context.audience.without_quarantine_evidence();
            context.access_view = self.access.as_ref().map(|_| context.audience.clone());
        }
        Some((context, access))
    }
}

fn audit_row(
    actor: ConsoleAuditActor,
    method: String,
    mut target: Identifiers,
    answer: &Answer,
) -> ConsoleAuditEntry {
    // Use only server-minted identifiers. Never pass the body containing
    // the bearer (or a user-controlled name or unverified id) to audit.
    if let Ok(value) = answer
        && let Some(id) = value.get("id")
    {
        target.fields.insert("token_id".into(), id.clone());
    }
    let status = answer.as_ref().err().copied().unwrap_or(StatusCode::OK);
    ConsoleAuditEntry::answered_http(actor, method, target, status.as_u16(), &Value::Null, false)
}

async fn authorized(
    state: ConsoleJsonState,
    grants: Grants,
    headers: HeaderMap,
    uri: Uri,
    request: Management,
) -> Answer {
    if !available(&state)
        || uri.query().is_some()
        || headers.get_all(header::AUTHORIZATION).iter().count() != 1
        || headers
            .get("x-meerkat-console")
            .is_none_or(|v| v != "personal-mcp")
        || headers
            .get("sec-fetch-site")
            .is_some_and(|v| v != "same-origin")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let login = super::header_bearer_token(&headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let caller = crate::runtime::resolve_authorized_console_caller_from_token(
        &state.decisions,
        &state.session_fences,
        &login,
    )
    .ok_or(StatusCode::UNAUTHORIZED)?;
    let owner = caller
        .human
        .as_ref()
        .map(super::console_person_private_owner_key)
        .ok_or(StatusCode::FORBIDDEN)?;
    if request.expected_caller_scope != owner {
        return Err(StatusCode::CONFLICT);
    }
    let audit = request.action.audit_method().and_then(|method| {
        let log = state.console_audit.clone()?;
        let auth = super::console_caller_auth_context(caller.clone(), state.access.as_ref());
        Some(super::audit::ConsoleAuditIntent::new(
            log,
            &auth,
            method.to_string(),
            Identifiers::default(),
        ))
    });
    let change = async move {
        tokio::task::spawn_blocking(move || {
            present(grants.manage(
                &state.decisions,
                &state.session_fences,
                authoritative(&state),
                caller,
                request.action,
            ))
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    };
    match audit {
        Some(intent) => intent
            .run(change, Err(StatusCode::SERVICE_UNAVAILABLE), audit_row)
            .await
            .unwrap_or(Err(StatusCode::SERVICE_UNAVAILABLE)),
        None => change.await,
    }
}

pub(super) async fn manage(
    State(state): State<ConsoleJsonState>,
    Extension(grants): Extension<Grants>,
    served: Option<Extension<crate::gateway_composition::ServedHosts>>,
    headers: HeaderMap,
    uri: Uri,
    body: Result<Json<Management>, axum::extract::rejection::JsonRejection>,
) -> Response {
    if !crate::console_listed_gateways::mcp_origin_allowed(
        &headers,
        served.as_ref().map(|ext| &ext.0),
        None,
    ) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let response = match body {
        Ok(Json(request)) => match authorized(state, grants, headers, uri, request).await {
            Ok(body) => Json(body).into_response(),
            Err(status) => status.into_response(),
        },
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}
