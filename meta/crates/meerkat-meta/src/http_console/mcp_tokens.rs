//! Credential management is available only to a Console login on the
//! issuing gateway. Legacy credentials retain their router-local lease.
//! Named grants share the gateway's session record and principal fences.
use std::collections::{BTreeMap, BTreeSet, HashMap};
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
use crate::auth::mcp::{Permission, PersonalGrant};
use crate::console_audit::{ConsoleAuditActor, ConsoleAuditEntry, Identifiers};
use crate::runtime::ResolvedConsoleCaller;

pub(super) const PREFIX: &str = "mcp_pat_";
const LIMIT: usize = 1024;
const OWNER_LIMIT: usize = 32;
const MAX_TTL: u64 = 366 * 24 * 3600;

pub(super) fn available(state: &ConsoleJsonState) -> bool {
    state.decisions.console.require_app_auth
        && !state.decisions.console.read_only
        && !state.decisions.trusted_oidc.shared_account_tokens
        && state
            .runtime
            .as_ref()
            .is_none_or(crate::MobRuntime::speaks_for_composition)
}

#[derive(Clone, Default)]
pub(super) struct Grants {
    legacy: Arc<Mutex<HashMap<[u8; 32], Legacy>>>,
    // Router-local telemetry. A read never rewrites the durable session file.
    used: Arc<Mutex<HashMap<String, u64>>>,
}

struct Legacy {
    owner: String,
    expires: u64,
    caller: ResolvedConsoleCaller,
    _active: Arc<()>,
}

#[derive(Clone)]
pub(super) enum Access {
    Console,
    Legacy,
    Scoped(BTreeSet<Permission>),
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Expiration {
    Duration { seconds: u64 },
    At { epoch_seconds: u64 },
    Never {},
}

impl Expiration {
    fn deadline(&self, now: u64) -> Result<Option<u64>, StatusCode> {
        let ttl = match self {
            Self::Duration { seconds } => *seconds,
            Self::At { epoch_seconds } => epoch_seconds.saturating_sub(now),
            Self::Never {} => return Ok(None),
        };
        if !(1..=MAX_TTL).contains(&ttl) {
            return Err(StatusCode::UNPROCESSABLE_ENTITY);
        }
        now.checked_add(ttl)
            .map(Some)
            .ok_or(StatusCode::UNPROCESSABLE_ENTITY)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Issue {},
    Revoke {},
    Status {},
    List {},
    Create {
        name: String,
        permissions: BTreeSet<Permission>,
        expiration: Expiration,
    },
    RevokeNamed {
        id: String,
    },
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

fn mint() -> Result<(String, [u8; 32]), StatusCode> {
    let mut bytes = [0; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let secret = format!(
        "{PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    );
    let digest = Sha256::digest(secret.as_bytes()).into();
    Ok((secret, digest))
}

fn digest_key(digest: &[u8; 32]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

fn epoch_seconds(now: SystemTime) -> Result<u64, StatusCode> {
    Ok(now
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .as_secs())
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
        let digest: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let now = SystemTime::now();
        let key = digest_key(&digest);
        let (caller, access) = if let Some(grant) = self
            .session_fences
            .read_mcp_grants(|entries| entries.get(&key).cloned())
        {
            let caller = ResolvedConsoleCaller::scoped_mcp(
                &self.decisions,
                &self.session_fences,
                &grant,
                key,
                digest,
            )?;
            if let Ok(mut used) = grants.used.lock() {
                if used.len() >= LIMIT && !used.contains_key(&grant.id) {
                    self.session_fences.read_mcp_grants(|entries| {
                        let current: BTreeSet<_> =
                            entries.values().map(|g| g.id.as_str()).collect();
                        used.retain(|id, _| current.contains(id.as_str()));
                    });
                }
                used.insert(grant.id, epoch_seconds(now).ok()?);
            }
            (caller, Access::Scoped(grant.permissions))
        } else {
            let caller = grants.legacy.lock().ok()?.get(&digest)?.caller.clone();
            caller.verification.current_at(now)?;
            (caller, Access::Legacy)
        };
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

impl Grants {
    fn legacy(&self, caller: ResolvedConsoleCaller, owner: String, action: Action) -> Answer {
        let now = SystemTime::now();
        let second = epoch_seconds(now)?;
        let mut grants = self
            .legacy
            .lock()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        grants.retain(|_, grant| grant.expires > second);
        match action {
            Action::Status {} => {
                let expires = grants
                    .values()
                    .find(|g| g.owner == owner)
                    .filter(|g| g.caller.verification.current_at(now).is_some())
                    .map(|g| g.expires);
                Ok(json!({ "expires_at": expires }))
            }
            Action::Revoke {} => {
                grants.retain(|_, grant| grant.owner != owner);
                Ok(json!({ "expires_at": null }))
            }
            Action::Issue {} => {
                if grants.len() >= LIMIT && !grants.values().any(|g| g.owner == owner) {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                let (secret, digest) = mint()?;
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
                    Legacy {
                        owner,
                        expires,
                        caller,
                        _active: active,
                    },
                );
                Ok(json!({ "token": secret, "expires_at": expires }))
            }
            _ => Err(StatusCode::BAD_REQUEST),
        }
    }

    fn manage(
        &self,
        state: &ConsoleJsonState,
        caller: ResolvedConsoleCaller,
        owner: String,
        action: Action,
    ) -> Answer {
        let human = caller.human.as_ref().ok_or(StatusCode::FORBIDDEN)?;
        let fences = &state.session_fences;
        match action {
            Action::List {} => {
                let now = epoch_seconds(SystemTime::now())?;
                let mut grants: Vec<_> = fences.read_mcp_grants(|entries| {
                    entries
                        .values()
                        .filter(|g| belongs_to(g, human))
                        .cloned()
                        .collect()
                });
                grants.sort_by_key(|g| std::cmp::Reverse(g.created_at));
                let mut tokens = Vec::with_capacity(grants.len());
                for grant in grants {
                    let used = self
                        .used
                        .lock()
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                        .get(&grant.id)
                        .copied();
                    tokens.push(summary(state, &grant, now, used));
                }
                let legacy = self.legacy(caller, owner, Action::Status {})?;
                Ok(json!({
                    "tokens": tokens,
                    "durable": fences.is_durable(),
                    "legacy_expires_at": legacy["expires_at"],
                }))
            }
            Action::Create { .. } | Action::RevokeNamed { .. } => fences
                .edit_mcp_grants(|entries| edit(state, &caller, action, entries))
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
            _ => self.legacy(caller, owner, action),
        }
    }
}

fn belongs_to(grant: &PersonalGrant, human: &crate::runtime::AuthenticatedConsoleHuman) -> bool {
    grant.issuer == human.issuer() && grant.subject == human.subject()
}

fn summary(state: &ConsoleJsonState, grant: &PersonalGrant, now: u64, used: Option<u64>) -> Value {
    let status = if grant.revoked_at.is_some()
        || grant.principal_fence != state.session_fences.not_before(&grant.principal)
    {
        "revoked"
    } else if grant.expires_at.is_some_and(|expiry| expiry <= now) {
        "expired"
    } else if grant.created_at > now
        || ResolvedConsoleCaller::accepts_grant(&state.decisions, grant).is_none()
    {
        "restricted"
    } else {
        "active"
    };
    json!({
        "id": grant.id, "name": grant.name, "permissions": grant.permissions,
        "created_at": grant.created_at, "expires_at": grant.expires_at,
        "revoked_at": grant.revoked_at, "status": status, "last_used_at": used,
    })
}

type Entries = BTreeMap<String, PersonalGrant>;

/// Retain up to 30 days of history while there is space. Never evict
/// live credentials, including those temporarily restricted by policy.
fn make_room(
    entries: &mut Entries,
    human: &crate::runtime::AuthenticatedConsoleHuman,
    now: u64,
) -> Result<(), StatusCode> {
    entries.retain(|_, g| {
        g.revoked_at
            .or(g.expires_at)
            .is_none_or(|end| end.saturating_add(30 * 86400) > now)
    });
    for (personal, cap) in [(true, OWNER_LIMIT), (false, LIMIT)] {
        let selected = |g: &PersonalGrant| !personal || belongs_to(g, human);
        if entries.values().filter(|g| selected(g)).count() >= cap {
            let oldest = entries
                .iter()
                .filter(|(_, g)| {
                    selected(g)
                        && (g.revoked_at.is_some() || g.expires_at.is_some_and(|exp| exp <= now))
                })
                .min_by_key(|(_, g)| g.created_at)
                .map(|(key, _)| key.clone())
                .ok_or(StatusCode::TOO_MANY_REQUESTS)?;
            entries.remove(&oldest);
        }
    }
    Ok(())
}

fn edit(
    state: &ConsoleJsonState,
    caller: &ResolvedConsoleCaller,
    action: Action,
    entries: &mut Entries,
) -> Answer {
    if !caller.verification.login_current() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let human = caller.human.as_ref().ok_or(StatusCode::FORBIDDEN)?;
    let second = epoch_seconds(SystemTime::now())?;
    if let Action::RevokeNamed { id } = action {
        let grant = entries
            .values_mut()
            .find(|g| belongs_to(g, human) && g.id == id)
            .ok_or(StatusCode::NOT_FOUND)?;
        grant.revoked_at.get_or_insert(second);
        return Ok(json!({"id":grant.id,"revoked_at":grant.revoked_at}));
    }
    let Action::Create {
        name,
        permissions,
        expiration,
    } = action
    else {
        return Err(StatusCode::BAD_REQUEST);
    };
    if human
        .expires_at_epoch_seconds()
        .is_none_or(|exp| exp <= second)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || name.chars().any(char::is_control)
        || name.contains(PREFIX)
        || permissions.is_empty()
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let expires_at = expiration.deadline(second)?;
    make_room(entries, human, second)?;
    let (secret, digest) = mint()?;
    let key = digest_key(&digest);
    if entries.contains_key(&key) {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let grant = PersonalGrant {
        id: id.clone(),
        name: name.to_string(),
        permissions,
        issuer: human.issuer().to_string(),
        subject: human.subject().to_string(),
        provider: human.provider().clone(),
        principal: caller.auth.email.clone(),
        audience: state.decisions.trusted_oidc.audience.clone(),
        require_verified_email: state.decisions.trusted_oidc.require_verified_email,
        principal_fence: state.session_fences.not_before(&caller.auth.email),
        created_at: second,
        expires_at,
        revoked_at: None,
    };
    entries.insert(key, grant);
    Ok(json!({"id":id, "token":secret, "created_at":second, "expires_at":expires_at}))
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
        tokio::task::spawn_blocking(move || grants.manage(&state, caller, owner, request.action))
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
