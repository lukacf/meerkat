//! Separate player-only listener. The link secret stays in the URL fragment
//! and is sent in a request header by the shell. The opaque game frame has
//! no operator, analytics, persistence or network API.
use super::{Slot, current, now};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::Html,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Weak, time::Duration};
use tokio::{net::TcpListener, task::JoinHandle};
use uuid::Uuid;

#[derive(Clone)]
struct Player {
    slot: Weak<Slot>,
    key: Uuid,
    addr: SocketAddr,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Games {},
    Launch { game: String },
    Replay { ticket: Uuid },
}

impl Player {
    fn check(&self, headers: &HeaderMap, write: bool) -> Result<(), StatusCode> {
        let addr = self.addr.to_string();
        let exact = |name: &str, expected: &str| {
            let mut values = headers.get_all(name).iter();
            values
                .next()
                .is_some_and(|v| v.as_bytes() == expected.as_bytes())
                && values.next().is_none()
        };
        if !exact("host", &addr)
            || (write
                && !(exact("origin", &format!("http://{addr}"))
                    && exact("content-type", "application/json")
                    && exact("x-arcade-key", &self.key.to_string())))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(())
    }

    fn apply(&self, action: Option<Action>) -> crate::Result<Value> {
        let slot = self.slot.upgrade().ok_or("studio stopped")?;
        let mut state = current(&slot)?;
        let live = state
            .as_mut()
            .filter(|s| s.key == self.key)
            .ok_or("studio closed")?;
        let stamp = now()?;
        live.tick(stamp)?;
        match action {
            None => Ok(Value::Null),
            Some(Action::Games {}) => Ok(json!({"games":live.catalog.menu()})),
            Some(Action::Launch { game }) => live.visit(&game, stamp),
            Some(Action::Replay { ticket }) => live.replay(ticket, stamp),
        }
    }
}

async fn shell(
    State(player): State<Player>,
    headers: HeaderMap,
) -> Result<Html<&'static str>, StatusCode> {
    player.check(&headers, false)?;
    Ok(Html(include_str!("player.html")))
}

async fn play(
    State(player): State<Player>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Json<Value>, StatusCode> {
    player.check(&headers, true)?;
    let action = serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    tokio::task::spawn_blocking(move || player.apply(Some(action)))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        .map(Json)
        .map_err(|_| StatusCode::CONFLICT)
}

async fn private_headers(mut response: axum::response::Response) -> axum::response::Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    const POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; media-src data:; connect-src 'self'; frame-src 'none'; worker-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        header::HeaderValue::from_static(POLICY),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        "cross-origin-opener-policy",
        header::HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        header::HeaderValue::from_static("same-origin"),
    );
    const PERMISSIONS: &str = "camera=(), microphone=(), geolocation=(), payment=(), clipboard-read=(), clipboard-write=()";
    headers.insert(
        "permissions-policy",
        header::HeaderValue::from_static(PERMISSIONS),
    );
    response
}

pub(super) fn spawn(
    listener: TcpListener,
    slot: Weak<Slot>,
    key: Uuid,
    addr: SocketAddr,
) -> JoinHandle<()> {
    let player = Player { slot, key, addr };
    let router = Router::new()
        .route("/", get(shell))
        .route("/play", post(play))
        .layer(DefaultBodyLimit::max(256))
        .layer(axum::middleware::map_response(private_headers))
        .with_state(player.clone());
    tokio::spawn(async move {
        let maintenance = async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let p = player.clone();
                if !matches!(
                    tokio::task::spawn_blocking(move || p.apply(None)).await,
                    Ok(Ok(_))
                ) {
                    return;
                }
            }
        };
        tokio::select! {
            _ = axum::serve(listener,router).into_future() => {},
            _ = maintenance => {},
        }
    })
}
