//! Browser access for the single local operator. Only the private host
//! control can issue a handoff. The listener serves the static Console shell
//! publicly, but every runtime request requires an admitted tab.
use super::Result;
use axum::{
    Form, Router,
    body::{Body, to_bytes},
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use meerkat_mobkit::{ConsolePolicy, RuntimeDecisionState, UnifiedRuntime, access};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{net::TcpListener, sync::watch, task::JoinHandle, time::Instant};
use uuid::Uuid;

const HANDOFF: Duration = Duration::from_secs(30);
const SESSION: Duration = Duration::from_secs(8 * 60 * 60);
const REOPEN: &str = "This Console session has ended. Return to Forge and choose Open in Meta Console for your running colony.";

/// The browser can observe and message the reviewed roster. Only the
/// destination host can change service grants, schedules or the definition.
/// Use Meta's own checks across JSON, multipart, streams and capabilities.
pub(super) fn access() -> Result<access::AccessController> {
    use access::{AccessControlConfig, AccessController, AccessEffect, AccessRule};
    Ok(AccessController::new(AccessControlConfig {
        enabled: true,
        // The host owns the configuration. The local Console trusts no
        // issuer so a tab cannot sign in as this service principal.
        admins: vec!["svc:meerkat-colony".into()],
        rules: vec![
            AccessRule {
                id: "local-console".into(),
                effect: AccessEffect::Allow,
                actions: [
                    access::ACTION_AGENT_VIEW,
                    access::ACTION_AGENT_SEND,
                    access::ACTION_AGENT_MEMORY_READ,
                    access::ACTION_MOB_MEMORY_READ,
                    access::ACTION_MOB_OBSERVE,
                    access::ACTION_TOPOLOGY_VIEW,
                    access::ACTION_TOPOLOGY_AUDIT,
                    access::ACTION_WORKGRAPH_VIEW,
                    access::ACTION_GATING_VIEW,
                    access::ACTION_DECISIONS_VIEW,
                    access::ACTION_AUDIT_VIEW,
                ]
                .into_iter()
                .map(str::to_owned)
                .collect(),
                ..Default::default()
            },
            // Naming this explicitly prevents Meta's legacy conversion
            // that gives schedule.manage to holders of agent.send.
            AccessRule {
                id: "host-calendar".into(),
                effect: AccessEffect::Deny,
                actions: vec![access::ACTION_SCHEDULE_MANAGE.into()],
                ..Default::default()
            },
        ],
        ..Default::default()
    })?)
}

struct Ticket {
    key: Uuid,
    origin: String,
    expires: Instant,
}

// A new successful exchange supersedes the previous login. A failed
// exchange leaves it intact. Only Server owns a lasting sender.
type Login = watch::Sender<Option<(Uuid, Instant)>>;

#[derive(Clone)]
struct Gate {
    runtime: Weak<UnifiedRuntime>,
    host: String,
    pending: Arc<Mutex<Option<Ticket>>>,
    login: Weak<Login>,
}

impl Gate {
    fn live(&self) -> bool {
        self.login.strong_count() > 0
            && self
                .runtime
                .upgrade()
                .is_some_and(|r| r.speaks_for_composition())
    }
}

pub(super) struct Server {
    gate: Gate,
    login: Arc<Login>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Server {
    /// Called once after the destination confirms readiness. Dropping the
    /// login sender revokes even existing streams on every exit path.
    pub(super) async fn start(runtime: &Arc<UnifiedRuntime>) -> Result<Self> {
        if !runtime.speaks_for_composition()
            || runtime.identity_first_context().is_none()
            || !runtime
                .access_controller()
                .is_some_and(access::AccessController::enabled)
        {
            return Err("Console requires the active destination runtime".into());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let (sender, mut logins) = watch::channel(None);
        let login = Arc::new(sender);
        let gate = Gate {
            runtime: Arc::downgrade(runtime),
            host: listener.local_addr()?.to_string(),
            pending: Arc::default(),
            login: Arc::downgrade(&login),
        };
        // Host-protected mode. A local operator session is not a verified
        // OIDC person. Keep Meta's own restrictions on person-only actions.
        let decisions = RuntimeDecisionState::local_console(
            ConsolePolicy {
                require_app_auth: false,
                ..Default::default()
            },
            None,
        );
        let protected = runtime
            .build_reference_app_router(decisions)
            .layer(from_fn_with_state(gate.clone(), authorize));
        runtime.reconcile_interrupted_console_sends().await;
        // Only the stock static assets and this ticket exchange are outside
        // the session check. New runtime routes are protected by default.
        let app = runtime
            .build_console_frontend_router()
            .layer(from_fn(frontend))
            .route(
                "/colony-session.js",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/javascript")],
                        include_str!("console/session.js"),
                    )
                }),
            )
            .route("/reopen", get(|| async { REOPEN }))
            .route(
                "/admit",
                post(exchange)
                    .layer(DefaultBodyLimit::max(256))
                    .with_state(gate.clone()),
            )
            .fallback_service(protected)
            .layer(from_fn_with_state(gate.clone(), local_only));
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move { while logins.changed().await.is_ok() {} })
                .await
        });
        Ok(Self { gate, login, task })
    }

    pub(super) fn admit(&self, origin: &str) -> Result<Value> {
        let authority = origin
            .strip_prefix("http://")
            .ok_or("Expected Forge origin")?;
        let valid = authority == "127.0.0.1"
            || authority.parse::<SocketAddrV4>().is_ok_and(|addr| {
                *addr.ip() == Ipv4Addr::LOCALHOST
                    && !matches!(addr.port(), 0 | 80)
                    && authority == addr.to_string()
            });
        if !valid || authority == self.gate.host || !self.gate.live() || self.task.is_finished() {
            return Err("Console handoff unavailable".into());
        }
        let ticket = Uuid::new_v4();
        let mut pending = self
            .gate
            .pending
            .lock()
            .map_err(|_| "Console unavailable")?;
        *pending = Some(Ticket {
            key: ticket,
            origin: origin.to_owned(),
            expires: Instant::now() + HANDOFF,
        });
        Ok(
            json!({"action": format!("http://{}/admit", self.gate.host), "ticket":ticket.to_string()}),
        )
    }

    pub(super) async fn shutdown(self) {
        drop(self.login);
        // A peer may never finish reading a response. Admission is already
        // closed and the host must still get to shut down its runtime.
        let _ = tokio::time::timeout(Duration::from_secs(2), self.task).await;
    }
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

async fn local_only(State(gate): State<Gate>, request: Request, next: Next) -> Response {
    if single(request.headers(), "host") != Some(gate.host.as_str())
        || request.uri().authority().is_some()
        || !gate.live()
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.append(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "frame-ancestors 'none'; base-uri 'none'; object-src 'none'; connect-src 'self'; form-action 'none'"
    ));
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    ticket: Uuid,
}

async fn exchange(
    State(gate): State<Gate>,
    headers: HeaderMap,
    Form(form): Form<Handoff>,
) -> std::result::Result<Response, (StatusCode, &'static str)> {
    let origin = single(&headers, "origin").ok_or((StatusCode::FORBIDDEN, REOPEN))?;
    let mut pending = gate
        .pending
        .lock()
        .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, REOPEN))?;
    let now = Instant::now();
    if !pending.as_ref().is_some_and(|ticket| {
        ticket.key == form.ticket && ticket.origin == origin && now < ticket.expires
    }) {
        return Err((StatusCode::FORBIDDEN, REOPEN));
    }
    *pending = None;
    let session = Uuid::new_v4();
    let login = gate
        .login
        .upgrade()
        .ok_or((StatusCode::SERVICE_UNAVAILABLE, REOPEN))?;
    let _ = login.send_replace(Some((session, now + SESSION)));
    let nonce = Uuid::new_v4().simple();
    // Only fresh UUIDs are interpolated. Never put the ticket or session in
    // a redirect, URL, cookie, or script fetched by another origin.
    let csp = format!("default-src 'none'; script-src 'nonce-{nonce}'");
    let html = format!(
        r#"<!doctype html><title>Opening Meta Console</title>
<script nonce="{nonce}">sessionStorage.setItem("meerkat.colony","{session}");location.replace("/console");</script>
Open Meta Console from Forge with browser storage enabled."#
    );
    Ok(([(header::CONTENT_SECURITY_POLICY, csp)], Html(html)).into_response())
}

// Load the origin-scoped transport before the unmodified embedded bundle.
async fn frontend(request: Request, next: Next) -> Response {
    let index = matches!(request.uri().path(), "/console" | "/console/");
    let response = next.run(request).await;
    if !index || !response.status().is_success() {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, 256 * 1024).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(html) = std::str::from_utf8(&bytes) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Some((before, after)) = html.split_once("<head>") else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.append(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("script-src 'self'"),
    );
    Response::from_parts(
        parts,
        Body::from(format!(
            r#"{before}<head><script src="/colony-session.js"></script>{after}"#
        )),
    )
}

fn expired() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [("x-colony-session", "expired")],
        REOPEN,
    )
        .into_response()
}

async fn authorize(State(gate): State<Gate>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    if (request.method() != Method::GET || headers.contains_key(header::ORIGIN))
        && single(headers, "origin") != Some(format!("http://{}", gate.host).as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(mut stopped) = gate.login.upgrade().map(|login| login.subscribe()) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some((key, expires)) = *stopped.borrow_and_update() else {
        return expired();
    };
    if Instant::now() >= expires
        || single(headers, "x-colony-session").and_then(|s| s.parse::<Uuid>().ok()) != Some(key)
    {
        return expired();
    }
    request.headers_mut().remove("x-colony-session");
    request.headers_mut().remove(header::COOKIE);
    request.headers_mut().remove(header::AUTHORIZATION);
    let response = tokio::select! {
        biased;
        _ = stopped.changed() => return expired(),
        _ = tokio::time::sleep_until(expires) => return expired(),
        result = next.run(request) => result,
    };
    // Keep expiry and revocation effective for already-open event streams.
    let (parts, body) = response.into_parts();
    let stream = stream::unfold(
        (body.into_data_stream(), stopped),
        move |(mut body, mut stopped)| async move {
            tokio::select! {
                biased;
                _ = stopped.changed() => None,
                _ = tokio::time::sleep_until(expires) => None,
                item = body.next() => Some((item?, (body, stopped))),
            }
        },
    );
    Response::from_parts(parts, Body::from_stream(stream))
}

#[cfg(test)]
mod tests;
