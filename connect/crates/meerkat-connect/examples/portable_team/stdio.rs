//! Trusted operator stdio. Only Meta interprets requests and produces replies.

use super::{
    Id,
    http::{AccountAction, Accounts},
    operator, reload,
};
use meerkat_mobkit::{UnifiedRuntime, handle_unified_rpc_json, rpc::IdentityFirstContext};
use std::{
    io::{self, BufRead, Read, Write},
    sync::Arc,
    thread,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

const MAX_LINE_BYTES: u64 = 1024 * 1024;
enum Command {
    Rpc(String),
    Account { server: Id, action: AccountAction },
}

enum Request {
    Operator(Command, oneshot::Sender<String>),
    Preview(Vec<u8>, oneshot::Sender<Result<reload::Preview, String>>),
}

pub(super) fn read_line(input: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = Vec::new();
    let bytes = input
        .take(MAX_LINE_BYTES + 1)
        .read_until(b'\n', &mut line)?;
    if bytes as u64 > MAX_LINE_BYTES {
        // A failed draft returns to the operator prompt. Never interpret
        // the tail of an oversized answer as a new command.
        if !line.ends_with(b"\n") {
            input.skip_until(b'\n')?;
        }
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Input exceeds 1 MiB",
        ));
    }
    let line = String::from_utf8(line)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Expected UTF-8 operator input"))?;
    Ok((bytes != 0).then_some(line))
}

fn exchange(
    requests: mpsc::Sender<Request>,
    entry: String,
    interactive: Option<Arc<operator::Review>>,
    project: String,
) -> io::Result<Option<reload::Change>> {
    let mut input = io::stdin().lock();
    let submit = |command| {
        let (reply, response) = oneshot::channel();
        requests
            .blocking_send(Request::Operator(command, reply))
            .map_err(|_| io::Error::other("Meta stopped"))?;
        response
            .blocking_recv()
            .map_err(|_| io::Error::other("Meta stopped before replying"))
    };
    let send = |line| submit(Command::Rpc(line));
    if let Some(reads) = interactive {
        return operator::run(
            &entry,
            &reads,
            &mut input,
            send,
            |row, action| {
                let Some(server) = row.mcp_server.clone() else {
                    return Ok(());
                };
                if action == AccountAction::Login {
                    println!("Checking the account. Complete any sign-in in your local browser.");
                    io::stdout().flush()?;
                }
                let result = submit(Command::Account { server, action })?;
                println!("{result}");
                Ok(())
            },
            |command, args, input| {
                reload::request(&project, &reads, command, args, input, |bytes| {
                    let (reply, response) = oneshot::channel();
                    requests
                        .blocking_send(Request::Preview(bytes, reply))
                        .map_err(|_| "Meta stopped")?;
                    Ok(response
                        .blocking_recv()
                        .map_err(|_| "no preview received")??)
                })
            },
        );
    }
    while let Some(line) = read_line(&mut input)? {
        let response = send(line)?;
        // JSON-RPC notifications have no response.
        if !response.is_empty() {
            let mut output = io::stdout().lock();
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(None)
}

pub(super) async fn serve(
    runtime: &UnifiedRuntime,
    entry: &str,
    interactive: Option<Arc<operator::Review>>,
    inputs: &reload::Inputs<'_>,
    accounts: Option<&Accounts<'_>>,
) -> super::Result<Option<reload::Change>> {
    if let Some(review) = &interactive
        && !review
            .flows
            .matches_definition(runtime.mob_handle().definition())
    {
        return Err("Meta workflows differ from the reviewed team".into());
    }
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
    // Keep the large native RPC and login futures off the operator stack.
    let reply = Box::pin(handle_unified_rpc_json(
        runtime,
        &startup.to_string(),
        Duration::from_secs(65),
        None,
        Some(&context),
    ))
    .await;
    let response: serde_json::Value = serde_json::from_str(&reply)?;
    let status = &response["result"];
    if status["ready"] != true || status["startup_ready"] != true || status["timed_out"] != false {
        return Err("Meta roster failed to reach startup readiness".into());
    }
    if interactive.is_none() {
        eprintln!("Team ready. Entrypoint {entry}. Send Meta JSON-RPC on stdin. EOF shuts down.");
    }
    let entry = entry.to_owned();

    // A blocking terminal read cannot be cancelled. Keep it off Tokio's
    // blocking pool and give the I/O thread no runtime handle or team state.
    let (sender, mut requests) = mpsc::channel(1);
    let project = inputs.options.project.clone();
    let review = interactive.clone();
    let worker =
        thread::Builder::new().spawn(move || exchange(sender, entry, interactive, project))?;
    tokio::select! {
        biased;
        interrupt = tokio::signal::ctrl_c() => {interrupt?; Ok(None)},
        () = async {
            while let Some(request) = requests.recv().await {
                let (command,reply) = match request {
                    Request::Operator(cmd, reply) => (cmd,reply),
                    Request::Preview(bytes,reply) => {
                        let result = match &review {
                            Some(review) => Box::pin(inputs.preview(runtime,review,bytes)).await.map_err(|e| e.to_string()),
                            None => Err("not an operator session".to_owned()),
                        };
                        let _ = reply.send(result);
                        continue;
                    }
                };
                let response = match command {
                    Command::Rpc(line) => Box::pin(handle_unified_rpc_json(
                        runtime, &line, Duration::from_secs(60), None, Some(&context),
                    )).await,
                    Command::Account { server, action } => match accounts {
                        Some(owner) => Box::pin(owner.command(&server, action)).await.to_owned(),
                        None => "No HTTP reads configured.".to_owned(),
                    },
                };
                let _ = reply.send(response);
            }
        } => Ok(worker.join().map_err(|_| "operator stdio thread panicked")??),
    }
}
