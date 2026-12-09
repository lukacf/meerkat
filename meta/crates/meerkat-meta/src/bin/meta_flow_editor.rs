use std::net::SocketAddr;

use meerkat_meta::{flow_editor_router, flow_editor_router_with_host_deploy};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // SAFETY: the first statement of main: no other thread exists yet and
    // nothing has used SQLite, as the switch requires.
    #[allow(unsafe_code)]
    let _ = unsafe { meerkat_sqlite::disable_memory_statistics_at_process_start() };
    // The worker count follows meerkat's `RKAT_WORKER_THREADS`, then
    // `TOKIO_WORKER_THREADS`, as for the gateways; unset, Tokio starts one
    // worker per available CPU. Unlike the gateways' runtime, this one does
    // not pass `meerkat_runtime::host_stack::mark_runtime_thread`: the
    // process hosts no session (a host deploy runs `rkat` as a process of
    // its own), so no wait for an operations registry's durable write is
    // ever made on these workers.
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    runtime.enable_all();
    if let Some(workers) = meerkat_runtime::host_stack::worker_threads_from_env()? {
        runtime.worker_threads(workers.get());
    }
    runtime.build()?.block_on(serve())
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    // Predecessor environment variables would be silently ignored.
    meerkat_meta::storage_predecessor::refuse_predecessor_environment()?;
    let options = server_options()?;
    let listen = options.listen;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    let addr = listener.local_addr()?;
    // Callers may pass `--listen 127.0.0.1:0` and read the bound address
    // from this line (see console/fixture-ready.cjs).
    println!("META_FIXTURE_READY {{\"addr\":\"{addr}\"}}");
    if options.allow_host_deploy {
        eprintln!("meta flow editor listening on http://{addr}/flow-editor (host deploy enabled)");
        // The host-deploy surface is UNAUTHENTICATED and runs `rkat mob run` on
        // this host. On a loopback bind that is contained to local users, but a
        // non-loopback bind exposes unauthenticated host code execution to the
        // network. Warn loudly so an operator cannot do this unknowingly.
        if !addr.ip().is_loopback() {
            eprintln!(
                "WARNING: host deploy is enabled on a NON-LOOPBACK address ({addr}). This \
                 exposes an UNAUTHENTICATED surface that runs `rkat mob run` on this host to \
                 anyone who can reach {addr} — i.e. network-reachable remote code execution. \
                 Bind to 127.0.0.1 (the default) unless you have placed an authenticating proxy \
                 in front of this listener."
            );
        }
        axum::serve(listener, served_app(true)).await?;
    } else {
        eprintln!("meta flow editor listening on http://{addr}/flow-editor");
        axum::serve(listener, served_app(false)).await?;
    }
    Ok(())
}

/// The application this binary serves: the flow editor's routes, with host
/// deploy when the operator allowed it, behind the walk every Meta listener
/// puts in front of its routes: a request whose JSON body uses a key the
/// JSON layer reserves for itself, or nests deeper than a value is kept, is
/// refused before a route runs.
fn served_app(allow_host_deploy: bool) -> axum::Router {
    let routes = if allow_host_deploy {
        flow_editor_router_with_host_deploy()
    } else {
        flow_editor_router()
    };
    meerkat_meta::reserved_json_keys::refusing_reserved_json_keys(routes)
}

struct ServerOptions {
    listen: SocketAddr,
    allow_host_deploy: bool,
}

fn server_options() -> Result<ServerOptions, Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut listen = None;
    let mut allow_host_deploy = env_flag("META_FLOW_EDITOR_ALLOW_HOST_DEPLOY");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => {
                let value = args.next().ok_or("--listen requires HOST:PORT")?;
                listen = Some(value.parse()?);
            }
            "--allow-host-deploy" => {
                allow_host_deploy = true;
            }
            "--help" | "-h" => {
                eprintln!("Usage: meta_flow_editor [--listen HOST:PORT] [--allow-host-deploy]");
                std::process::exit(0);
            }
            other => {
                return Err(format!("unknown argument: {other}").into());
            }
        }
    }
    let listen = match listen {
        Some(value) => value,
        None => std::env::var("META_FLOW_EDITOR_LISTEN_ADDR")
            .unwrap_or_else(|_| "127.0.0.1:4191".to_string())
            .parse()?,
    };
    Ok(ServerOptions {
        listen,
        allow_host_deploy,
    })
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false)
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::served_app;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    /// The application this binary serves refuses a request whose JSON body
    /// uses a key that begins with `$serde_json::private::` before a route
    /// runs, as every Meta listener does, with host deploy and without. The
    /// request is answered as JSON-RPC under its own id, and a body that only
    /// resembles such a key reaches its route.
    #[tokio::test]
    async fn the_served_flow_editor_refuses_a_json_body_with_a_reserved_key() {
        async fn post(app: axum::Router, body: &str) -> (StatusCode, String) {
            let response = app
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/flow-editor/rpc")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .expect("request"),
                )
                .await
                .expect("response");
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("body");
            (status, String::from_utf8_lossy(&bytes).into_owned())
        }

        for allow_host_deploy in [false, true] {
            let (status, said) = post(
                served_app(allow_host_deploy),
                r#"{"jsonrpc":"2.0","id":"edit-1","method":"flow_editor/validate","params":{"item":"private-notes","$serde_json::private::RawValue":"{}"}}"#,
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{said}");
            let answer: serde_json::Value = serde_json::from_str(&said).expect("a JSON answer");
            assert_eq!(answer["id"], "edit-1", "{said}");
            assert_eq!(answer["error"]["code"], -32600, "{said}");
            assert!(
                said.contains("a key that begins with `$serde_json::private::`"),
                "{said}"
            );
            assert!(
                !said.contains("private-notes") && !said.contains("RawValue"),
                "{said}"
            );

            let (_status, said) = post(
                served_app(allow_host_deploy),
                r#"{"jsonrpc":"2.0","id":"edit-2","method":"flow_editor/validate","params":{"text":"$serde_json::private::RawValue","$serde_json":1}}"#,
            )
            .await;
            assert!(
                !said.contains("which is reserved"),
                "a body that only resembles the key reaches its route: {said}"
            );
        }
    }
}
