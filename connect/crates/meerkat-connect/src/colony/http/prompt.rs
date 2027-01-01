//! A confirmed destination action owns exactly one local input. Forge and
//! the operator channel see only the action and its outcome. The private
//! launcher page contains disposable admission values, never a client secret.
use super::{HostConfinement, McpOAuthClientSecret, SlackApp};
use axum::{
    Router,
    extract::ws::{Message, WebSocket, WebSocketUpgrade},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use std::{io::Write, net::Ipv4Addr, time::Duration};
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use uuid::Uuid;

const EXPIRED: &str =
    "Slack client setup cancelled or expired. Review the account before retrying.";
const UNAVAILABLE: &str = "Could not open the local Slack client setup window.";
const MAX: usize = 4096;

pub(super) async fn request(
    app: &SlackApp,
    replacing: bool,
    confinement: &HostConfinement,
) -> Result<McpOAuthClientSecret, &'static str> {
    let guard = confinement.launch_guard();
    if guard
        .as_ref()
        .is_some_and(|untrusted| untrusted(&std::env::temp_dir(), false))
    {
        return Err(UNAVAILABLE);
    }
    timeout(
        Duration::from_secs(120),
        receive(app, replacing, move |url| {
            meerkat::open_system_browser_guarded(&url, guard.as_deref())
        }),
    )
    .await
    .map_err(|_| EXPIRED)?
}

fn local_file(headers: &HeaderMap, host: &str) -> bool {
    headers
        .get_all(header::HOST)
        .iter()
        .map(|v| v.as_bytes())
        .eq([host.as_bytes()])
        && headers
            .get_all(header::ORIGIN)
            .iter()
            .map(|v| v.as_bytes())
            .eq(["null".as_bytes()])
}

fn input(message: Message) -> Result<McpOAuthClientSecret, &'static str> {
    if let Message::Text(value) = message
        && !value.is_empty()
        && value.len() <= MAX
        && value.bytes().all(|b| b.is_ascii_graphic())
    {
        return Ok(McpOAuthClientSecret::new(value.to_string()));
    }
    Err(EXPIRED)
}

async fn receive(
    app: &SlackApp,
    replacing: bool,
    open: impl FnOnce(String) -> std::io::Result<()> + Send + 'static,
) -> Result<McpOAuthClientSecret, &'static str> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| UNAVAILABLE)?;
    let host = listener.local_addr().map_err(|_| UNAVAILABLE)?.to_string();
    let ticket = Uuid::new_v4().to_string();
    let proof = Uuid::new_v4().to_string();
    // Only a private file URL reaches the guarded opener. The two independent
    // values let the page reject a different process reusing an expired port.
    let mut builder = tempfile::Builder::new();
    builder.suffix(".html");
    #[cfg(windows)]
    let directory =
        forge_windows::temp::private_tempdir("forge-slack-", None).map_err(|_| UNAVAILABLE)?;
    #[cfg(windows)]
    let page = builder.make_in(directory.path(), |path| {
        forge_windows::storage::open_private_file(
            path,
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true),
        )
    });
    #[cfg(not(windows))]
    let page = builder.tempfile();
    let mut page = page.map_err(|_| UNAVAILABLE)?;
    let html = include_str!("prompt.html")
        .replace("@@HOST@@", &host)
        .replace("@@TICKET@@", &ticket)
        .replace("@@PROOF@@", &proof)
        .replace("@@NONCE@@", &Uuid::new_v4().simple().to_string())
        .replace("@@ACTION@@", if replacing { "Replace" } else { "Set" })
        // All three fields have restricted ASCII alphabets in SlackApp::validated.
        .replace("@@APP@@", app.app_id())
        .replace("@@CLIENT@@", app.client_id())
        .replace("@@ACCOUNT@@", app.account());
    page.write_all(html.as_bytes()).map_err(|_| UNAVAILABLE)?;
    let url = url::Url::from_file_path(page.path()).map_err(|_| UNAVAILABLE)?;
    // A Windows browser may deny write sharing. Close the writer before
    // launch and retain ownership of the path through admission or expiry.
    #[cfg(windows)]
    let page = page.into_temp_path();
    let (sender, mut admitted) = mpsc::channel::<WebSocket>(1);
    let router = Router::new().route("/input", get(move |headers: HeaderMap, ws: WebSocketUpgrade| async move {
        if !local_file(&headers, &host) {
            return StatusCode::FORBIDDEN.into_response();
        }
        ws.max_frame_size(MAX).max_message_size(MAX).on_upgrade(move |mut socket| async move {
            tokio::select! {
                _ = sender.closed() => {}
                message = timeout(Duration::from_secs(5), socket.recv()) => {
                    if let Ok(Some(Ok(Message::Text(value)))) = message && value.as_str() == ticket {
                        let _ = sender.try_send(socket);
                    }
                }
            }
        })
    }));
    // Some desktop openers wait for the browser to exit. Never hold up
    // admission or the Tokio runtime's shutdown waiting for such an opener.
    let (done, opened) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("slack-client-window".into())
        .spawn(move || {
            let _ = done.send(open(url.into()));
        })
        .map_err(|_| UNAVAILABLE)?;
    let mut socket = tokio::select! {
        _ = axum::serve(listener, router).into_future() => return Err(UNAVAILABLE),
        incoming = admitted.recv() => incoming.ok_or(EXPIRED)?,
        _ = async {
            if matches!(opened.await, Ok(Ok(()))) {
                std::future::pending::<()>().await;
            }
        } => return Err(UNAVAILABLE),
    };
    // Retire the listener and private file before enabling the field. Even
    // a reloaded page cannot join or reconnect to this interaction.
    drop(admitted);
    page.close().map_err(|_| UNAVAILABLE)?;
    socket
        .send(Message::text(proof))
        .await
        .map_err(|_| EXPIRED)?;
    let value = input(socket.recv().await.ok_or(EXPIRED)?.map_err(|_| EXPIRED)?)?;
    // Acknowledge receipt only. Core's result is shown in the original tab.
    let _ = socket.send(Message::text("received")).await;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelled_or_failed_launch_retires_the_private_window() {
        let app =
            SlackApp::from_settings("ATEST".into(), "12.34".into(), "T1:U2".into(), 3118).unwrap();
        for failed in [false, true] {
            let (opened, started) = tokio::sync::oneshot::channel();
            let result = receive(&app, false, move |url| {
                let path = url::Url::parse(&url).unwrap().to_file_path().unwrap();
                let html = std::fs::read_to_string(&path).unwrap();
                assert!(html.contains("T1:U2") && !html.contains("@@"));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
                }
                #[cfg(windows)]
                {
                    use forge_windows::storage::{verify_private_dir, verify_private_file};
                    verify_private_dir(path.parent().unwrap()).unwrap();
                    verify_private_file(&std::fs::File::open(&path).unwrap()).unwrap();
                }
                opened.send(path).unwrap();
                if failed {
                    Err(std::io::Error::other("opener unavailable"))
                } else {
                    Ok(())
                }
            });
            let path = timeout(Duration::from_secs(5), async {
                if failed {
                    assert_eq!(result.await.unwrap_err(), UNAVAILABLE);
                    return started.await.unwrap();
                }
                // Keep the pending request alive through the existence check.
                // Passing it by value cancels it before the winning arm runs.
                tokio::pin!(result);
                tokio::select! {
                    path = started => {
                        let path = path.unwrap();
                        assert!(path.exists());
                        path
                    }
                    error = &mut result => panic!("unexpected response: {error:?}"),
                }
            })
            .await
            .unwrap();
            assert!(!path.exists());
            #[cfg(windows)]
            assert!(!path.parent().unwrap().exists());
        }
    }

    #[test]
    fn accepts_only_one_local_host_and_file_origin() {
        let host = "127.0.0.1:31111";
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, host.parse().unwrap());
        assert!(!local_file(&headers, host));
        headers.insert(header::ORIGIN, "https://example.org".parse().unwrap());
        assert!(!local_file(&headers, host));
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(local_file(&headers, host));
        assert!(!local_file(&headers, "localhost:31111"));
        headers.append(header::ORIGIN, "null".parse().unwrap());
        assert!(!local_file(&headers, host));
    }

    #[test]
    fn only_a_single_bounded_value_is_accepted() {
        for text in ["", " ", "two words", "a\nb", &"a".repeat(MAX + 1)] {
            assert_eq!(input(Message::text(text.to_owned())).unwrap_err(), EXPIRED);
        }
        assert!(input(Message::Binary(vec![1].into())).is_err());
        assert!(input(Message::text("test-only")).is_ok());
    }
}
