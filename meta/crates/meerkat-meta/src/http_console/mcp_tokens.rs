//! Personal MCP tokens live in one Console router. The table retains only
//! SHA-256 digests and the identity verified at issuance. Its sole strong
//! lease is dropped by rotation, revocation or router shutdown.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use axum::Json;
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use rand_core::{OsRng, RngCore as _};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::{ConsoleHttpAuthContext, ConsoleJsonState};
use crate::runtime::ResolvedConsoleCaller;

pub(super) const PREFIX: &str = "mcp_pat_";
const LIMIT: usize = 1024;

pub(super) fn available(decisions: &crate::RuntimeDecisionState) -> bool {
    decisions.console.require_app_auth
        && !decisions.console.read_only
        && !decisions.trusted_oidc.shared_account_tokens
}

#[derive(Clone, Default)]
pub(super) struct Grants(Arc<Mutex<HashMap<[u8; 32], Grant>>>);

struct Grant {
    owner: String,
    expires: u64,
    caller: ResolvedConsoleCaller,
    _active: Arc<()>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Issue,
    Revoke,
    Status,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Management {
    action: Action,
    expected_caller_scope: String,
}

impl Grants {
    pub(super) fn resolve(
        &self,
        access: Option<&crate::access::AccessController>,
        token: &str,
    ) -> Option<ConsoleHttpAuthContext> {
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let caller = self.0.lock().ok()?.get(&digest)?.caller.clone();
        caller.verification.current_at(SystemTime::now())?;
        // Resolve today's permissions, never a snapshot from issuance.
        Some(super::console_caller_auth_context(caller, access))
    }

    fn manage(
        &self,
        state: &ConsoleJsonState,
        headers: &HeaderMap,
        uri: &Uri,
        request: Management,
    ) -> Result<Value, StatusCode> {
        // This route is deliberately outside the listed-origin CORS layer.
        // A browser must explicitly make a same-origin JSON request.
        if !available(&state.decisions)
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
        let login = super::header_bearer_token(headers).ok_or(StatusCode::UNAUTHORIZED)?;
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
        let now = SystemTime::now();
        let second = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
            .as_secs();
        let mut grants = self.0.lock().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        grants.retain(|_, grant| grant.expires > second);
        match request.action {
            Action::Status => {
                let expires = grants
                    .values()
                    .find(|g| g.owner == owner)
                    .filter(|g| g.caller.verification.current_at(now).is_some())
                    .map(|g| g.expires);
                Ok(json!({ "expires_at": expires }))
            }
            Action::Revoke => {
                grants.retain(|_, grant| grant.owner != owner);
                Ok(json!({ "expires_at": null }))
            }
            Action::Issue => {
                if grants.len() >= LIMIT && !grants.values().any(|g| g.owner == owner) {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                let mut bytes = [0; 32];
                OsRng
                    .try_fill_bytes(&mut bytes)
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                let secret = format!(
                    "{PREFIX}{}",
                    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
                );
                let digest: [u8; 32] = Sha256::digest(secret.as_bytes()).into();
                if grants.contains_key(&digest) {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                let active = Arc::new(());
                let (caller, expires) = caller
                    .personal_mcp(Arc::downgrade(&active), digest, now)
                    .ok_or(StatusCode::FORBIDDEN)?;
                grants.retain(|_, grant| grant.owner != owner);
                grants.insert(
                    digest,
                    Grant {
                        owner,
                        expires,
                        caller,
                        _active: active,
                    },
                );
                Ok(json!({ "token": secret, "expires_at": expires }))
            }
        }
    }
}

pub(super) async fn manage(
    State(state): State<ConsoleJsonState>,
    Extension(grants): Extension<Grants>,
    headers: HeaderMap,
    uri: Uri,
    Json(request): Json<Management>,
) -> Response {
    let response = match grants.manage(&state, &headers, &uri, request) {
        Ok(body) => Json(body).into_response(),
        Err(status) => status.into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}
