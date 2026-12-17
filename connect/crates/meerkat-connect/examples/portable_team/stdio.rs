//! Trusted operator stdio. Only Meta interprets requests and produces replies.

use meerkat_mobkit::{UnifiedRuntime, handle_unified_rpc_json, rpc::IdentityFirstContext};
use std::{
    io::{self, BufRead, Read, Write},
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

const MAX_LINE_BYTES: u64 = 1024 * 1024;
type Request = (String, oneshot::Sender<String>);

fn exchange(requests: mpsc::Sender<Request>) -> io::Result<()> {
    let mut input = io::stdin().lock();
    loop {
        let mut line = String::new();
        let bytes = (&mut input).take(MAX_LINE_BYTES + 1).read_line(&mut line)?;
        if bytes == 0 {
            return Ok(());
        }
        if bytes as u64 > MAX_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RPC line exceeds 1 MiB",
            ));
        }
        let (reply, response) = oneshot::channel();
        if requests.blocking_send((line, reply)).is_err() {
            return Ok(());
        }
        let Ok(response) = response.blocking_recv() else {
            return Ok(());
        };
        // JSON-RPC notifications have no response.
        if !response.is_empty() {
            let mut output = io::stdout().lock();
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
}

pub(super) async fn serve(
    runtime: &UnifiedRuntime,
    entry: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let live = runtime
        .identity_first_context()
        .ok_or("missing Meta identity context")?;
    let context = IdentityFirstContext {
        runtime: live.runtime(),
        roster_provider: live.roster_provider.clone(),
        topology_provider: live.topology_provider.clone(),
        customizer: live.customizer.clone(),
        agent_memory_provider: None,
        mob_definition: Some(runtime.mob_handle().definition().clone()),
        transcript_edit_service: None,
        compaction_floors: None,
    };

    // Ask the same Meta owner that will accept requests. Materializing a
    // roster alone does not establish member readiness.
    let startup = serde_json::json!({
        "jsonrpc": "2.0", "id": "startup", "method": "meta/wait_identity_bootstrap",
        "params": {"target": "startup_ready", "timeout_ms": 60000}
    });
    let reply = handle_unified_rpc_json(
        runtime,
        &startup.to_string(),
        Duration::from_secs(65),
        None,
        Some(&context),
    )
    .await;
    let response: serde_json::Value = serde_json::from_str(&reply)?;
    let status = &response["result"];
    if status["ready"] != true || status["startup_ready"] != true || status["timed_out"] != false {
        return Err("Meta roster failed to reach startup readiness".into());
    }
    eprintln!("Team ready. Entrypoint {entry}. Send Meta JSON-RPC on stdin. EOF shuts down.");

    // A blocking terminal read cannot be cancelled. Keep it off Tokio's
    // blocking pool and give the I/O thread no runtime handle or team state.
    let (sender, mut requests) = mpsc::channel(1);
    let worker = thread::Builder::new().spawn(move || exchange(sender))?;
    tokio::select! {
        biased;
        interrupt = tokio::signal::ctrl_c() => interrupt?,
        () = async {
            while let Some((line, reply)) = requests.recv().await {
                let response = handle_unified_rpc_json(
                    runtime, &line, Duration::from_secs(60), None, Some(&context),
                ).await;
                let _ = reply.send(response);
            }
        } => worker.join().map_err(|_| "operator stdio thread panicked")??,
    }
    Ok(())
}
