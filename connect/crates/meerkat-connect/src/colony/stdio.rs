//! Trusted operator stdio. Only Meta interprets requests and produces replies.

use super::{
    Id, daily,
    http::{AccountAction, Accounts},
    operator, playtest,
    playtest::replay,
    release, reload,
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
    Warm(String),
    Iterate(String, Option<replay::Pair>),
    Account { server: Id, action: AccountAction },
}

enum Request {
    Operator(Command, oneshot::Sender<String>),
    Daily(daily::Action, oneshot::Sender<String>),
    Profile(oneshot::Sender<Option<super::service::Profile>>),
    Recent(oneshot::Sender<Option<replay::Recent>>),
    Compare(replay::Selection, oneshot::Sender<Option<replay::Pair>>),
    Delivery(release::Candidate, oneshot::Sender<Option<String>>),
    Playtest(release::Candidate, oneshot::Sender<Option<playtest::Test>>),
    Trial(
        playtest::Trial,
        oneshot::Sender<Option<(String, serde_json::Value)>>,
    ),
    Hold(release::Candidate, oneshot::Sender<Option<release::Prompt>>),
    Decide(bool, oneshot::Sender<String>),
    Find(
        super::finder::ConfirmedNeed,
        oneshot::Sender<super::Result<super::finder::Answer>>,
    ),
    Cache(Vec<u8>, oneshot::Sender<super::Result<std::path::PathBuf>>),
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
        return operator::run_local(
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
            |command, args, input, suggested| {
                let preview = |bytes| -> super::Result<_> {
                    let (reply, response) = oneshot::channel();
                    requests
                        .blocking_send(Request::Preview(bytes, reply))
                        .map_err(|_| "Meta stopped")?;
                    Ok(response
                        .blocking_recv()
                        .map_err(|_| "no preview received")??)
                };
                let cache = |bytes| {
                    let (reply, response) = oneshot::channel();
                    requests
                        .blocking_send(Request::Cache(bytes, reply))
                        .map_err(|_| "Meta stopped")?;
                    response
                        .blocking_recv()
                        .map_err(|_| "Read storage interrupted")?
                };
                #[cfg(unix)]
                if command == "/background" {
                    let (reply, response) = oneshot::channel();
                    requests
                        .blocking_send(Request::Profile(reply))
                        .map_err(|_| "Meta stopped")?;
                    let Some(profile) = response
                        .blocking_recv()
                        .map_err(|_| "Service review interrupted")?
                    else {
                        println!(
                            "Check the current deployment and /schedules. At least one active, matching schedule is required."
                        );
                        return Ok(None);
                    };
                    return Ok(profile.background(input)?.map(reload::Change::Background));
                }
                if command == "/connect" {
                    return reload::connect(
                        &reads,
                        args,
                        suggested,
                        input,
                        |need| {
                            let (reply, response) = oneshot::channel();
                            requests
                                .blocking_send(Request::Find(need, reply))
                                .map_err(|_| "Meta stopped")?;
                            response.blocking_recv().map_err(|_| "Finder stopped")?
                        },
                        preview,
                        cache,
                    );
                }
                reload::request(&reads, command, args, input, preview, cache)
            },
            |action, input| {
                let candidate = match action {
                    operator::Local::Warm(name) => {
                        operator::warm(&reads, &name, |line| submit(Command::Warm(line)));
                        return Ok(());
                    }
                    operator::Local::Daily(action) => {
                        let (reply, response) = oneshot::channel();
                        requests
                            .blocking_send(Request::Daily(action, reply))
                            .map_err(|_| io::Error::other("Meta stopped"))?;
                        println!(
                            "{}",
                            response.blocking_recv().map_err(|_| io::Error::other(
                                "Schedule change uncertain. Check /schedules."
                            ))?
                        );
                        return Ok(());
                    }
                    operator::Local::Service(path) => {
                        let (reply, response) = oneshot::channel();
                        requests
                            .blocking_send(Request::Profile(reply))
                            .map_err(|_| io::Error::other("Meta stopped"))?;
                        let Some(profile) = response
                            .blocking_recv()
                            .map_err(|_| io::Error::other("Meta stopped during service review"))?
                        else {
                            println!(
                                "Check the current deployment and /schedules. At least one active, matching schedule is required."
                            );
                            return Ok(());
                        };
                        if let Err(err) = profile.save(&path, input) {
                            println!("Service profile unconfirmed. {:?}", err.to_string());
                        }
                        return Ok(());
                    }
                    operator::Local::Compare(selection) => {
                        let selection = match selection {
                            Some(pick) => pick,
                            None => {
                                let (reply, response) = oneshot::channel();
                                requests
                                    .blocking_send(Request::Recent(reply))
                                    .map_err(|_| io::Error::other("Meta stopped"))?;
                                let Some(menu) = response.blocking_recv().map_err(|_| {
                                    io::Error::other("Meta stopped during build lookup")
                                })?
                                else {
                                    println!("Private build history is unavailable for this team.");
                                    return Ok(());
                                };
                                let Some(pick) = menu.choose(input)? else {
                                    return Ok(());
                                };
                                pick
                            }
                        };
                        let (reply, response) = oneshot::channel();
                        requests
                            .blocking_send(Request::Compare(selection, reply))
                            .map_err(|_| io::Error::other("Meta stopped"))?;
                        let Some(pair) = response
                            .blocking_recv()
                            .map_err(|_| io::Error::other("Meta stopped during comparison"))?
                        else {
                            println!(
                                "No matching private deliveries. Check both run IDs, the build step and the private files."
                            );
                            return Ok(());
                        };
                        if let Some((name, params)) = pair.prompt(input)? {
                            operator::offer_iteration(&reads.flows, name, params, input, |line| {
                                submit(Command::Iterate(line, Some(pair.clone())))
                            })?;
                        }
                        return Ok(());
                    }
                    operator::Local::Delivery(candidate) => {
                        let (reply, response) = oneshot::channel();
                        requests
                            .blocking_send(Request::Delivery(candidate, reply))
                            .map_err(|_| io::Error::other("Meta stopped"))?;
                        let status = response
                            .blocking_recv()
                            .map_err(|_| io::Error::other("Meta stopped during delivery check"))?;
                        println!("{}", status.as_deref().unwrap_or(
                            "Delivery unverified. Check the workflow, reviewed inputs and destination."
                        ));
                        println!(
                            "File contents alone cannot establish who saved a build or which approval applied."
                        );
                        return Ok(());
                    }
                    operator::Local::Playtest(candidate) => {
                        let Some(runner) = reads.playtest_runner.as_ref() else {
                            return Ok(());
                        };
                        let (reply, response) = oneshot::channel();
                        requests
                            .blocking_send(Request::Playtest(candidate, reply))
                            .map_err(|_| io::Error::other("Meta stopped"))?;
                        let Some(test) = response.blocking_recv().map_err(|_| {
                            io::Error::other("Meta stopped during playtest selection")
                        })?
                        else {
                            println!(
                                "No matching private delivery for this completed workflow. No browser started."
                            );
                            return Ok(());
                        };
                        let Some(trial) = test.confirm(input, runner.path())? else {
                            println!("Playtest cancelled. No browser started.");
                            return Ok(());
                        };
                        let (reply, response) = oneshot::channel();
                        requests
                            .blocking_send(Request::Trial(trial, reply))
                            .map_err(|_| io::Error::other("Meta stopped"))?;
                        let Some((name, params)) = response
                            .blocking_recv()
                            .map_err(|_| io::Error::other("Meta stopped during playtest"))?
                        else {
                            println!(
                                "Playtest unconfirmed. Check the deployment, delivered file, runner and browser before retrying."
                            );
                            return Ok(());
                        };
                        return operator::offer_iteration(
                            &reads.flows,
                            name,
                            params,
                            input,
                            |line| submit(Command::Iterate(line, None)),
                        );
                    }
                    operator::Local::Publish(candidate) => candidate,
                };
                let (reply, response) = oneshot::channel();
                requests
                    .blocking_send(Request::Hold(candidate, reply))
                    .map_err(|_| io::Error::other("Meta stopped"))?;
                let Some(prompt) = response
                    .blocking_recv()
                    .map_err(|_| io::Error::other("Meta stopped before review"))?
                else {
                    println!("Meta could not verify and hold this publication. No file delivered.");
                    return Ok(());
                };
                let answer = prompt.confirm(input);
                let (reply, response) = oneshot::channel();
                requests
                    .blocking_send(Request::Decide(matches!(answer, Ok(true)), reply))
                    .map_err(|_| io::Error::other("Meta stopped"))?;
                println!(
                    "{}",
                    response
                        .blocking_recv()
                        .map_err(|_| io::Error::other("Publication outcome unknown"))?
                );
                answer.map(|_| ())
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
    runtime: &Arc<UnifiedRuntime>,
    entry: &str,
    interactive: Option<Arc<operator::Review>>,
    inputs: &reload::Inputs<'_>,
    accounts: Option<&Accounts<'_>>,
    generation: &std::path::Path,
    startup: Option<super::service::Startup>,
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
    let bootstrap = serde_json::json!({
        "jsonrpc": "2.0", "id": "startup", "method": "meta/wait_identity_bootstrap",
        "params": {"target": "startup_ready", "timeout_ms": 60000}
    });
    // Keep the large native RPC and login futures off the operator stack.
    let reply = Box::pin(handle_unified_rpc_json(
        runtime,
        &bootstrap.to_string(),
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
    if inputs.unattended {
        let host = startup.ok_or("missing service startup")?;
        return Box::pin(host.run(
            runtime,
            interactive.ok_or("missing service review")?,
            #[cfg(unix)]
            inputs.background,
        ))
        .await;
    }
    let scheduler = match &interactive {
        Some(review) if !review.flows.reviewed.is_empty() => Some(daily::Daily::start(
            runtime,
            review.clone(),
            daily::calendar(generation, None).await?,
        )?),
        _ => None,
    };
    #[cfg(any(unix, windows))]
    if inputs.browser() {
        // The unattended service path returned above. Browser commands
        // share this runtime and the same Core calendar as the terminal.
        let result = Box::pin(super::background::run_browser(
            runtime,
            interactive.ok_or("missing browser review")?,
            inputs,
            accounts,
            scheduler.as_ref(),
            &context,
            generation,
        ))
        .await;
        if let Some(owner) = scheduler {
            tokio::time::timeout(super::background::DRAIN, owner.shutdown())
                .await
                .map_err(|_| "Scheduled work still pending. Check schedules after restart.")??;
        }
        return result.map(|()| None);
    }
    let result = Box::pin(serve_commands(
        runtime,
        entry,
        interactive,
        inputs,
        accounts,
        scheduler.as_ref(),
        &context,
    ))
    .await;
    if let Some(owner) = scheduler {
        Box::pin(owner.shutdown()).await?;
    }
    result
}

async fn serve_commands(
    runtime: &UnifiedRuntime,
    entry: &str,
    interactive: Option<Arc<operator::Review>>,
    inputs: &reload::Inputs<'_>,
    accounts: Option<&Accounts<'_>>,
    scheduler: Option<&daily::Daily>,
    context: &IdentityFirstContext,
) -> super::Result<Option<reload::Change>> {
    let entry = entry.to_owned();

    // A blocking terminal read cannot be cancelled. Keep it off Tokio's
    // blocking pool and give the I/O thread no runtime handle or team state.
    let (sender, mut requests) = mpsc::channel(1);
    let review = interactive.clone();
    let worker = thread::Builder::new().spawn(move || exchange(sender, entry, interactive))?;
    // Keep the held gate here. The terminal sees only its prompt, and
    // interrupting the read cannot drop the sole handle to a pending gate.
    let mut pending: Option<release::Held> = None;
    let mut submitted = None;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        let request = tokio::select! {
            biased;
            signal = &mut interrupt => {
                if let Some(held) = pending.take() {
                    Box::pin(held.withdraw(runtime)).await?;
                }
                signal?;
                return Ok(None);
            }
            request = requests.recv() => request,
        };
        let Some(request) = request else {
            if let Some(held) = pending.take() {
                Box::pin(held.withdraw(runtime)).await?;
            }
            return Ok(worker
                .join()
                .map_err(|_| "operator stdio thread panicked")??);
        };
        if let Some(held) = pending.take() {
            let Request::Decide(approve, reply) = request else {
                Box::pin(held.withdraw(runtime)).await?;
                return Err("expected publication decision".into());
            };
            let status = Box::pin(held.settle(runtime, inputs, approve))
                .await
                .unwrap_or_else(|_| {
                    "Meta could not confirm the decision. No file delivered.".to_owned()
                });
            let _ = reply.send(status);
            continue;
        }
        if let Request::Daily(action, reply) = request {
            let status = match (&scheduler, &review) {
                (Some(owner), Some(plan)) if runtime.speaks_for_composition() => {
                    if matches!(action, daily::Action::Create(_)) && !inputs.files_unchanged() {
                        "Cannot schedule after a reviewed file changed. Restore the original files."
                            .into()
                    } else {
                        Box::pin(owner.execute(runtime, plan, action)).await.unwrap_or_else(|_| {
                            "Schedule operation unconfirmed. Check the time zone and /schedules before retrying.".into()
                        })
                    }
                }
                _ => "Daily workflows require the active reviewed team.".into(),
            };
            let _ = reply.send(status);
            continue;
        }
        if let Request::Hold(candidate, reply) = request {
            let result = match &review {
                Some(review) => Box::pin(release::hold(
                    runtime,
                    inputs,
                    review,
                    candidate,
                    submitted.take(),
                ))
                .await
                .ok(),
                None => None,
            };
            let prompt = result.map(|(held, prompt)| {
                pending = Some(held);
                prompt
            });
            let _ = reply.send(prompt);
            continue;
        }
        if matches!(request, Request::Decide(..)) {
            return Err("no pending publication".into());
        }
        let response = async {
            let (command, reply) = match request {
                Request::Operator(cmd, reply) => (cmd, reply),
                Request::Find(need, reply) => {
                    let result = match review.as_ref().and_then(|plan| plan.finder.as_ref()) {
                        Some(settings)
                            if inputs.files_unchanged() && runtime.speaks_for_composition() =>
                        {
                            let finder = super::finder::Finder {
                                settings,
                                config: inputs.config,
                            };
                            Box::pin(finder.query(need)).await
                        }
                        _ => Err("Finder unavailable for this deployment".into()),
                    };
                    let _ = reply.send(result);
                    return;
                }
                Request::Cache(bytes, reply) => {
                    let result = match inputs.options.state_dir.as_deref() {
                        Some(root)
                            if inputs.files_unchanged()
                                && runtime.speaks_for_composition()
                                && review.as_ref().is_some_and(|plan| plan.managed) =>
                        {
                            super::managed::save(
                                root,
                                &bytes,
                                &super::ContentDigest::of_bytes(&bytes),
                            )
                        }
                        _ => Err("The selected deployment changed".into()),
                    };
                    let _ = reply.send(result);
                    return;
                }
                Request::Profile(reply) => {
                    let profile = match (&review, scheduler) {
                        (Some(plan), Some(owner))
                            if runtime.speaks_for_composition()
                                && owner.ready(plan).await.is_ok() =>
                        {
                            super::service::Profile::capture(inputs).ok()
                        }
                        _ => None,
                    };
                    let _ = reply.send(profile);
                    return;
                }
                Request::Recent(reply) => {
                    submitted = None;
                    let recent = match &review {
                        Some(plan) => Box::pin(replay::Recent::load(runtime, inputs, plan))
                            .await
                            .ok(),
                        None => None,
                    };
                    let _ = reply.send(recent);
                    return;
                }
                Request::Compare(selection, reply) => {
                    submitted = None;
                    let pair = match &review {
                        Some(plan) => {
                            Box::pin(replay::Pair::prepare(runtime, inputs, plan, selection))
                                .await
                                .ok()
                        }
                        None => None,
                    };
                    let _ = reply.send(pair);
                    return;
                }
                Request::Delivery(candidate, reply) => {
                    submitted = None;
                    let status = match &review {
                        Some(plan) => {
                            Box::pin(playtest::delivery(runtime, inputs, plan, candidate))
                                .await
                                .ok()
                        }
                        None => None,
                    };
                    let _ = reply.send(status);
                    return;
                }
                Request::Playtest(candidate, reply) => {
                    submitted = None;
                    let test = match &review {
                        Some(plan) if plan.playtest_runner.is_some() => {
                            Box::pin(playtest::prepare(runtime, inputs, plan, candidate))
                                .await
                                .ok()
                        }
                        _ => None,
                    };
                    let _ = reply.send(test);
                    return;
                }
                Request::Trial(trial, reply) => {
                    let report = match &inputs.options.playtest_runner {
                        Some(runner) => Box::pin(runner.run(runtime, inputs, trial)).await.ok(),
                        None => None,
                    };
                    let _ = reply.send(report);
                    return;
                }
                Request::Preview(bytes, reply) => {
                    let result = match &review {
                        Some(review) => Box::pin(inputs.preview(runtime, review, bytes))
                            .await
                            .map_err(|e| e.to_string()),
                        None => Err("not an operator session".to_owned()),
                    };
                    let _ = reply.send(result);
                    return;
                }
                Request::Decide(..) | Request::Daily(..) | Request::Hold(..) => unreachable!(),
            };
            let response = match command {
                Command::Iterate(_, ref builds)
                    if !runtime.speaks_for_composition()
                        || !inputs.files_unchanged()
                        || match builds {
                            Some(pair) => !Box::pin(pair.current(runtime, inputs)).await,
                            None => false,
                        } =>
                {
                    let _ = reply.send(String::new());
                    return;
                }
                Command::Warm(_)
                    if !runtime.speaks_for_composition() || !inputs.files_unchanged() =>
                {
                    let _ = reply.send(String::new());
                    return;
                }
                Command::Rpc(line) | Command::Warm(line) | Command::Iterate(line, _) => {
                    let scope = match &review {
                        Some(review) if !review.publications.is_empty() => {
                            Box::pin(release::capture(runtime, review, &line, &mut submitted)).await
                        }
                        _ => None,
                    };
                    let reply = Box::pin(handle_unified_rpc_json(
                        runtime,
                        &line,
                        Duration::from_secs(60),
                        None,
                        Some(context),
                    ))
                    .await;
                    if let Some(scope) = scope {
                        submitted = release::Submission::from_reply(scope, &reply);
                    }
                    reply
                }
                Command::Account { server, action } => match accounts {
                    Some(owner) => Box::pin(owner.command(&server, action)).await.to_owned(),
                    None => "No HTTP reads configured.".to_owned(),
                },
            };
            let _ = reply.send(response);
        };
        tokio::select! {
            biased;
            signal = &mut interrupt => {signal?; return Ok(None)},
            () = response => (),
        }
    }
}
