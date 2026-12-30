//! Serve the live operator on the existing Meta and Core owners. Closing
//! Forge drops a client. Only an explicit stop or host shutdown ends the loop.
use super::Result;
use crate::{browser_commands, console, daily, http, operator, reload};
use meerkat_mobkit::{UnifiedRuntime, rpc::IdentityFirstContext};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::signal::unix::{SignalKind, signal};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Handoff {
    Console { origin: String },
}

async fn dispatch(
    command: &str,
    commands: &mut browser_commands::Commands,
    host: &browser_commands::Host<'_>,
    console: &console::Server,
) -> Value {
    let result = if let Ok(request) = serde_json::from_str(command) {
        Box::pin(commands.execute(request, host)).await
    } else if let Ok(Handoff::Console { origin }) = serde_json::from_str(command) {
        console
            .admit(&origin)
            .map_err(|_| "Could not open Meta Console. Check this colony and try again.")
    } else {
        Box::pin(commands.execute_package(command, host)).await
    };
    result.unwrap_or_else(|message| json!({"error":message}))
}

pub(crate) async fn run_browser(
    runtime: &Arc<UnifiedRuntime>,
    baseline: Arc<operator::Review>,
    inputs: &reload::Inputs<'_>,
    accounts: Option<&http::Accounts<'_>>,
    scheduler: Option<&daily::Daily>,
    context: &IdentityFirstContext,
    generation: &std::path::Path,
) -> Result<()> {
    let control = inputs.background.ok_or("Missing local colony control")?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let actor = runtime.mob_handle().actor_task_watch();
    let console = console::Server::start(runtime).await?;
    // Scheduler and workflow identity stay fixed. The browser projects new
    // durable bindings on its next serialized request, including after restart.
    let mut review = Arc::clone(&baseline);
    let health = async {
        loop {
            if actor.has_ended()
                || !runtime.speaks_for_composition()
                || scheduler.is_some_and(|s| !s.running())
            {
                return Err("The colony lost its Meta owner or Core scheduler.".into());
            }
            if let Some(studio) = &baseline.studio
                && studio.approval(&baseline.flows.binding).is_some()
                && (!inputs.files_unchanged()
                    || !baseline
                        .flows
                        .matches_definition(runtime.mob_handle().definition()))
            {
                studio.stop();
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    };
    let shutdown = async {
        tokio::select! {
            signal = interrupt.recv() => signal.ok_or_else(|| "Interrupt listener stopped".into()),
            signal = terminate.recv() => signal.ok_or_else(|| "Termination listener stopped".into()),
        }
    };
    let mut commands = browser_commands::Commands::default();
    let result = tokio::select! {
        biased;
        lost = health => lost,
        result = control.serve_browser(shutdown, async |command| {
            if let Err(message) = browser_commands::refresh_reads(&baseline, &mut review) {
                return json!({"error":message});
            }
            let host = browser_commands::Host {runtime,review:&review,inputs,accounts,scheduler,context,generation};
            dispatch(command, &mut commands, &host, &console).await
        }) => result,
    };
    // Revoke existing browser sessions before the caller drains Core and
    // shuts down Meta. Only the caller may confirm a successful stop.
    if let Some(studio) = &baseline.studio {
        studio.stop();
    }
    control.browser_shutdown.notify_one();
    console.shutdown().await;
    commands.withdraw(runtime).await?;
    result
}
