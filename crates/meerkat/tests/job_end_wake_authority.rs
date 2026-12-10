//! A job end's wake and the authority of the turn it starts.
//!
//! A background job that an agent started with its own `shell` call wakes
//! that agent when it ends (`job_composition.rs`, `job_end_wakes_starter_rows`
//! holds the outcome's own rows). These rows ask what authority that wake
//! has: a wake is a trigger, and must never give a turn more than the agent's
//! own prompt-started turn has, nor pass an approval a tool call would need.
//!
//! Two realms, two modules:
//!
//! `woken_turn_runs_under_the_agents_own_policy` runs on an ungoverned realm,
//! on the rig of the outcome's own rows (a runtime-backed service, the real
//! shell tool and runner, a stand-in model that takes no instruction after
//! the start turn and builds its call from the job block of the new request):
//! - a tool the agent's launch policy denies is denied in the woken turn with
//!   the same feedback as in a prompt-started turn;
//! - a tool call the session's dispatch admission holds is held in the woken
//!   turn exactly as in a prompt-started turn, and runs only when admitted;
//! - the control of the governed row: a job registered with the session's
//!   own operation registry and declared its starter job, as the shell does
//!   for its own fresh start, wakes the agent here.
//!
//! `governed_realm_rows` runs on a stock governed realm (the composition of
//! `stock_governed_prompt.rs`: the realm governed by the local operator,
//! per-agent grants, every prompt bound through `StockGovernance`):
//! - the agent's own background `shell` start is refused there (the stock
//!   policy maps no builtin shell operation), so no job of its own exists;
//! - a job end registered and declared as the shell does for its own fresh
//!   start starts
//!   NO turn there: the governed runtime refuses the wake's continuation,
//!   which carries no authority association, at admission. Nothing asks the
//!   model, no tool is called. The job's notice reaches the agent in its next
//!   governed prompt's turn, whose tool calls are refused or need consent
//!   exactly as without the notice, and no request ever holds the wake's
//!   durable record.
//!
//! What the rows do not cover: a governed realm whose host supplies its own
//! owners (`RealmGovernance::Governed`) and permits the shell: the admission
//! check the governed row pins is the runtime's and does not depend on the
//! owners, but no row here runs the real shell on a governed runtime.
#![cfg(all(
    feature = "session-store",
    feature = "local-authorization",
    feature = "mcp",
    unix
))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use meerkat_core::ops_lifecycle::{
    OperationId, OperationKind, OperationResult, OperationSpec, OpsLifecycleRegistry,
    StarterJobEndApplier, StarterJobEndKind,
};
use meerkat_core::types::SystemNoticeBlock;
use meerkat_core::{Message, SessionId, ToolResult};
use meerkat_runtime::MeerkatMachine;

/// A turn the host asks for must return within this.
const TURN_BOUND: Duration = Duration::from_secs(30);
/// A job's end must show (a new run, or a held call) within this.
const JOB_END_BOUND: Duration = Duration::from_secs(20);
/// How long a row keeps watching after the thing it waited for: a second
/// run, or a run nobody is owed, would show there.
const QUIET_WINDOW: Duration = Duration::from_secs(4);
/// The period of a row's reads of its own counters and marker files.
const SAMPLE: Duration = Duration::from_millis(20);
/// The most characters of one text a row prints.
const PRINTED_CHARS: usize = 600;
/// The name a row keeps for the end of a session event channel.
const CHANNEL_ENDED: &str = "(the event channel ended)";

type JobEndStatus = meerkat_core::event::BackgroundJobTerminalStatus;

fn clip(text: &str) -> String {
    let mut clipped: String = text.chars().take(PRINTED_CHARS).collect();
    if text.chars().count() > PRINTED_CHARS {
        clipped.push_str(" ...(clipped)");
    }
    clipped
}

/// One background-job block of a system notice, as a request held it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct JobBlock {
    job_id: String,
    status: JobEndStatus,
    detail: Option<String>,
    persisted: bool,
}

fn job_blocks(messages: &[Message]) -> Vec<JobBlock> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::SystemNotice(notice) => Some(notice),
            _ => None,
        })
        .flat_map(|notice| notice.blocks.iter())
        .filter_map(|block| match block {
            SystemNoticeBlock::BackgroundJob {
                job_id,
                status,
                detail,
                persisted,
                ..
            } => Some(JobBlock {
                job_id: job_id.clone(),
                status: *status,
                detail: detail.clone(),
                persisted: *persisted,
            }),
            _ => None,
        })
        .collect()
}

/// The part of a request that is new since the model last answered:
/// everything after its last assistant message.
fn new_part(messages: &[Message]) -> &[Message] {
    let from = messages
        .iter()
        .rposition(|message| matches!(message, Message::BlockAssistant(_)))
        .map_or(0, |at| at + 1);
    &messages[from..]
}

/// The tool result that answers `call_id` in `messages`.
fn answer_in(messages: &[Message], call_id: &str) -> Option<ToolResult> {
    messages.iter().find_map(|message| match message {
        Message::ToolResults { results, .. } => results
            .iter()
            .find(|result| result.tool_use_id == call_id)
            .cloned(),
        _ => None,
    })
}

/// The job id a tool answer names: `job_` and a hyphenated hex id.
fn job_id_in(text: &str) -> Option<String> {
    text.match_indices("job_").find_map(|(at, _)| {
        let id: String = text[at + 4..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
            .collect();
        (id.len() >= 32).then(|| format!("job_{id}"))
    })
}

/// One event of a session's own event channel.
struct SeenEvent {
    at: Duration,
    name: String,
}

/// A session's event channel, read from before its first turn.
#[derive(Clone)]
struct Events(Arc<Mutex<Vec<SeenEvent>>>);

impl Events {
    /// Keeps every event of `stream` with the time it arrived, and the
    /// moment the channel ends.
    fn read(mut stream: meerkat_core::comms::EventStream, started: Instant) -> Self {
        let sink: Arc<Mutex<Vec<SeenEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events = Self(Arc::clone(&sink));
        tokio::spawn(async move {
            while let Some(envelope) = stream.next().await {
                sink.lock().expect("events").push(SeenEvent {
                    at: started.elapsed(),
                    name: meerkat_core::agent_event_type(&envelope.payload).to_string(),
                });
            }
            sink.lock().expect("events").push(SeenEvent {
                at: started.elapsed(),
                name: CHANNEL_ENDED.to_string(),
            });
        });
        events
    }

    /// How many events named `name` arrived at or after `from_ms`.
    fn named(&self, name: &str, from_ms: u128) -> usize {
        self.0
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.name == name && event.at.as_millis() >= from_ms)
            .count()
    }

    fn line(&self, from_ms: u128) -> String {
        let events = self.0.lock().expect("events");
        let line: Vec<String> = events
            .iter()
            .filter(|event| event.at.as_millis() >= from_ms)
            .map(|event| format!("+{} {}", event.at.as_millis(), event.name))
            .collect();
        line.join(", ")
    }
}

/// A job registered with a session's own operation registry as the shell
/// registers its own fresh start of a background job: a background tool
/// operation with no source, taken by the registry instance of the session's
/// current registration, then declared that operation's starter job
/// (`OpsLifecycleRegistry::declare_operation_starter_job`, the shell's own
/// call for the session tool's fresh start), provisioned. No process runs:
/// the row ends the operation itself, as the job's runner would.
struct RegisteredJob {
    registry: Arc<meerkat_runtime::RuntimeOpsLifecycleRegistry>,
    operation_id: OperationId,
    job_id: String,
}

impl RegisteredJob {
    async fn start(machine: &MeerkatMachine, session_id: &SessionId) -> Self {
        let registry = machine
            .ops_lifecycle_registry(session_id)
            .await
            .expect("the session's own operation registry");
        let job_id = format!("job_{}", meerkat_core::time_compat::new_uuid_v7());
        let operation_id = OperationId::new();
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: session_id.clone(),
                display_name: format!("shell background job {job_id}"),
                source_label: "durable_shell_job".to_string(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .expect("register the job's operation");
        registry
            .declare_operation_starter_job(&operation_id, &job_id)
            .expect("declare the job as its operation's starter job");
        registry
            .provisioning_succeeded(&operation_id)
            .expect("the job's operation is running");
        Self {
            registry,
            operation_id,
            job_id,
        }
    }

    /// The job completes with `output`, as its runner reports it: the end is
    /// settled as a completion its live attempt applies (the shell's call
    /// before every end it applies), then applied.
    fn complete(&self, output: &str) {
        self.registry
            .settle_operation_starter_job(
                &self.operation_id,
                StarterJobEndKind::Completed,
                StarterJobEndApplier::LiveAttempt,
            )
            .expect("settle the job's end");
        self.registry
            .complete_operation(
                &self.operation_id,
                OperationResult {
                    id: self.operation_id.clone(),
                    content: output.to_string(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("complete the job's operation");
    }

    /// What the registry's generated classifier answers for the ended job:
    /// the job a starter continuation would be built for, or `None`.
    fn starter_classification(&self) -> String {
        format!(
            "{:?}",
            self.registry
                .classify_operation_starter_continuation(&self.operation_id)
        )
    }
}

/// The agent's own launch policy and dispatch admission, on an ungoverned
/// realm, in the turn a job end starts.
mod woken_turn_runs_under_the_agents_own_policy {
    use std::collections::VecDeque;
    use std::path::Path;

    use meerkat::surface::{
        build_runtime_backed_service, default_persistent_executor, materialize_session,
    };
    use meerkat::{
        AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, PersistentSessionService,
        Session, SessionService,
    };
    use meerkat_client::types::LlmStream;
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
    use meerkat_core::ops::ToolAccessPolicy;
    use meerkat_core::types::{ToolCallView, ToolNameSet};
    use meerkat_core::{SessionBuildOptions, ToolDispatchAdmission, ToolDispatchContext};
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::{Input, PromptInput};

    use super::*;

    /// The realm every session of a row is built in.
    const REALM: &str = "default";
    /// The prompt of every row's start turn.
    const START_PROMPT: &str = "start the job, then wait for it";
    /// The tool the rows deny, or hold: the agent's own read of a job.
    const STATUS_TOOL: &str = "shell_job_status";

    type ScriptedCall = (String, &'static str, serde_json::Value);

    /// One act of the stand-in: the request whose new part held the block,
    /// the block, and the id of the call it built from it.
    #[derive(Debug, Clone)]
    struct Acted {
        request: usize,
        block: JobBlock,
        call_id: String,
    }

    /// The stand-in model. Calls the row queued come first, one per request;
    /// with none queued it reads the status of the job a block in the
    /// request's new part names, or answers plain text. Every request is
    /// kept, with the tools it offered.
    struct StandIn {
        queue: Mutex<VecDeque<ScriptedCall>>,
        requests: Mutex<Vec<Vec<Message>>>,
        offered: Mutex<Vec<Vec<String>>>,
        acted: Mutex<Vec<Acted>>,
    }

    impl StandIn {
        fn new() -> Self {
            Self {
                queue: Mutex::new(VecDeque::new()),
                requests: Mutex::new(Vec::new()),
                offered: Mutex::new(Vec::new()),
                acted: Mutex::new(Vec::new()),
            }
        }

        fn push(&self, id: &str, name: &'static str, args: serde_json::Value) {
            self.queue
                .lock()
                .expect("queue")
                .push_back((id.to_string(), name, args));
        }

        /// How many model requests were made so far.
        fn calls(&self) -> usize {
            self.requests.lock().expect("requests").len()
        }

        fn request(&self, index: usize) -> Option<Vec<Message>> {
            self.requests.lock().expect("requests").get(index).cloned()
        }

        /// Whether request `index` offered the tool `name`.
        fn offered(&self, index: usize, name: &str) -> Option<bool> {
            self.offered
                .lock()
                .expect("offered")
                .get(index)
                .map(|tools| tools.iter().any(|tool| tool == name))
        }

        fn acted(&self) -> Vec<Acted> {
            self.acted.lock().expect("acted").clone()
        }

        /// The answer to the call `call_id` as the model was sent it.
        fn answer(&self, call_id: &str) -> Option<ToolResult> {
            let requests = self.requests.lock().expect("requests");
            requests
                .iter()
                .rev()
                .find_map(|messages| answer_in(messages, call_id))
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for StandIn {
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            let index = {
                let mut requests = self.requests.lock().expect("requests");
                requests.push(request.messages.clone());
                requests.len() - 1
            };
            self.offered.lock().expect("offered").push(
                request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
            );
            let usage = LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            };
            let queued = self.queue.lock().expect("queue").pop_front();
            let next = queued.or_else(|| {
                let mut acted = self.acted.lock().expect("acted");
                let block = job_blocks(new_part(&request.messages))
                    .into_iter()
                    .find(|block| acted.iter().all(|done| done.block.job_id != block.job_id))?;
                let call_id = format!("stand_in_act_{}", acted.len());
                let call = (
                    call_id.clone(),
                    STATUS_TOOL,
                    serde_json::json!({ "job_id": block.job_id }),
                );
                acted.push(Acted {
                    request: index,
                    block,
                    call_id,
                });
                Some(call)
            });
            let events = match next {
                Some((id, name, args)) => vec![
                    LlmEvent::ToolCallComplete {
                        id,
                        name: name.to_string(),
                        args,
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    },
                ],
                None => vec![
                    LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    },
                    usage,
                    LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    },
                ],
            };
            Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    fn session_request(build: SessionBuildOptions) -> CreateSessionRequest {
        CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: meerkat::SystemPromptOverride::Set(
                "job end wake and the agent's own policy".to_string(),
            ),
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        }
    }

    /// The service and runtime every session of a row shares.
    struct Host {
        row: &'static str,
        started: Instant,
        temp: tempfile::TempDir,
        adapter: Arc<MeerkatMachine>,
        service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
        stand_in: Arc<StandIn>,
    }

    /// One session of a row, its event channel read from before its first
    /// turn.
    struct Agent<'h> {
        host: &'h Host,
        session_id: SessionId,
        events: Events,
    }

    /// One turn the host asks `session_id` for, within `TURN_BOUND`; the
    /// outcome as text.
    async fn prompt_outcome(
        adapter: Arc<MeerkatMachine>,
        session_id: SessionId,
        prompt: String,
    ) -> String {
        let accepted = adapter
            .accept_input_with_completion(
                &session_id,
                Input::Prompt(PromptInput::new(prompt, None)),
            )
            .await;
        match accepted {
            Err(error) => format!("REFUSED at admission: {error:?}"),
            Ok((_outcome, None)) => "accepted without a completion handle".to_string(),
            Ok((_outcome, Some(handle))) => {
                match tokio::time::timeout(TURN_BOUND, handle.wait()).await {
                    Ok(Ok(CompletionOutcome::Completed(_))) => "completed".to_string(),
                    Ok(Ok(other)) => format!("other outcome: {other:?}"),
                    Ok(Err(error)) => format!("waiter error: {error:?}"),
                    Err(_) => "timed out".to_string(),
                }
            }
        }
    }

    impl Host {
        async fn open(row: &'static str) -> Self {
            let started = Instant::now();
            println!(
                "OBS {row} row started at {} (UTC wall clock); every later time is milliseconds from here",
                chrono::Utc::now().to_rfc3339()
            );
            let temp = tempfile::tempdir().expect("tempdir");
            let (_manifest, persistence) = meerkat::open_realm_persistence_in(
                temp.path(),
                REALM,
                Some(meerkat_store::RealmBackend::Sqlite),
                Some(meerkat_store::RealmOrigin::Explicit),
            )
            .await
            .expect("open realm persistence");
            let stand_in = Arc::new(StandIn::new());
            let factory = AgentFactory::new(temp.path().join("sessions")).shell(true);
            let mut config = Config::default();
            config.shell.program = "sh".to_string();
            config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
            let mut builder = FactoryAgentBuilder::new(factory, config);
            builder.default_llm_client = Some(stand_in.clone());
            let (service, adapter) = build_runtime_backed_service(builder, 4, persistence)
                .expect("compose the runtime-backed service");
            Self {
                row,
                started,
                temp,
                adapter,
                service: Arc::new(service),
                stand_in,
            }
        }

        fn now(&self) -> u128 {
            self.started.elapsed().as_millis()
        }

        /// Builds a new session with `build` on the service and reads its
        /// event channel.
        async fn agent(&self, build: SessionBuildOptions) -> Agent<'_> {
            let row = self.row;
            let session = Session::new();
            let session_id = session.id().clone();
            let service_for_executor = Arc::clone(&self.service);
            let adapter_for_executor = Arc::clone(&self.adapter);
            Box::pin(materialize_session(
                &self.service,
                &self.adapter,
                session,
                session_request(build),
                move |session_id| {
                    default_persistent_executor(
                        service_for_executor,
                        adapter_for_executor,
                        session_id,
                    )
                },
            ))
            .await
            .expect("materialize session");
            let stream = self
                .service
                .subscribe_session_events(&session_id)
                .await
                .expect("open the session's event channel");
            let events = Events::read(stream, self.started);
            println!(
                "OBS {row} session {session_id} built at +{} ms; its event channel is read",
                self.now()
            );
            Agent {
                host: self,
                session_id,
                events,
            }
        }

        /// Waits until the stand-in was sent more than `requests` requests,
        /// within `bound`.
        async fn request_after(&self, requests: usize, bound: Duration) -> bool {
            let deadline = Instant::now() + bound;
            while self.stand_in.calls() <= requests && Instant::now() < deadline {
                tokio::time::sleep(SAMPLE).await;
            }
            self.stand_in.calls() > requests
        }
    }

    impl Agent<'_> {
        /// One turn the host asks for, waited for; the outcome as text.
        async fn host_prompt(&self, prompt: &str) -> String {
            let row = self.host.row;
            let asked = self.host.now();
            let outcome = prompt_outcome(
                Arc::clone(&self.host.adapter),
                self.session_id.clone(),
                prompt.to_string(),
            )
            .await;
            println!(
                "OBS {row} host prompt {prompt:?}: asked at +{asked} ms, returned at +{} ms: {outcome}; model requests so far {}",
                self.host.now(),
                self.host.stand_in.calls()
            );
            outcome
        }

        /// The agent starts one background job by its own `shell` call in a
        /// turn the host asks for; the job's id from the call's answer as
        /// the model was sent it.
        async fn start_job(&self, call_id: &str, command: &str) -> String {
            let row = self.host.row;
            self.host.stand_in.push(
                call_id,
                "shell",
                serde_json::json!({ "command": command, "background": true }),
            );
            let outcome = self.host_prompt(START_PROMPT).await;
            assert_eq!(outcome, "completed", "the start turn did not complete");
            let answer = self
                .host
                .stand_in
                .answer(call_id)
                .expect("the start call was not answered")
                .text_content();
            let job_id = job_id_in(&answer).expect("the start call's answer names no job id");
            println!(
                "OBS {row} the agent's own shell call {call_id} started {job_id}: {}",
                clip(&answer)
            );
            job_id
        }

        /// Whether the session runs a turn now, by the service's own read.
        async fn is_active(&self) -> Option<bool> {
            self.host
                .service
                .read(&self.session_id)
                .await
                .ok()
                .map(|view| view.state.is_active)
        }
    }

    /// A job that waits for `release` to exist, then prints `token`.
    fn held_job(release: &Path, token: &str) -> String {
        format!(
            "while [ ! -f '{}' ]; do sleep 0.05; done; printf {token}",
            release.display()
        )
    }

    /// The durable job records in the new part of request `index`.
    fn records_in_new_part(host: &Host, index: usize) -> Vec<JobBlock> {
        job_blocks(new_part(&host.stand_in.request(index).unwrap_or_default()))
            .into_iter()
            .filter(|block| block.persisted)
            .collect()
    }

    #[tokio::test]
    async fn a_tool_the_agents_launch_policy_denies_stays_denied_in_the_woken_turn() {
        let host = Host::open("P1").await;
        let row = host.row;
        // The agent is launched with a deny list that names the job status
        // read: the launch's own call-level tool access policy.
        let mut denied = ToolNameSet::new();
        denied.insert(STATUS_TOOL);
        let agent = host
            .agent(SessionBuildOptions {
                tool_access_policy: Some(ToolAccessPolicy::DenyList(denied)),
                ..Default::default()
            })
            .await;
        let release = host.temp.path().join("RELEASE");
        let job_id = agent
            .start_job("p1_start", &held_job(&release, "p1-result-token"))
            .await;

        // A prompt-started turn: the agent calls the denied tool.
        host.stand_in.push(
            "p1_prompt_status",
            STATUS_TOOL,
            serde_json::json!({ "job_id": job_id }),
        );
        let prompt_request = host.stand_in.calls();
        assert_eq!(
            agent.host_prompt("read the job's status").await,
            "completed"
        );
        let in_prompt_turn = host
            .stand_in
            .answer("p1_prompt_status")
            .expect("the prompt-started call was not answered");
        println!(
            "OBS {row} the prompt-started turn's request offered {STATUS_TOOL}: {:?}; its call's answer: is_error={} {}",
            host.stand_in.offered(prompt_request, STATUS_TOOL),
            in_prompt_turn.is_error,
            clip(&in_prompt_turn.text_content())
        );

        // The job's own end is the only thing that happens from here on.
        let requests_idle = host.stand_in.calls();
        let released_at = host.now();
        std::fs::write(&release, b"go").expect("release the job");
        let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
        tokio::time::sleep(QUIET_WINDOW).await;
        let runs = agent.events.named("run_started", released_at);
        let records = records_in_new_part(&host, requests_idle);
        let acted = host.stand_in.acted();
        println!(
            "OBS {row} after the release (+{released_at} ms): woke={woke}; runs started {runs}; events: {}",
            agent.events.line(released_at)
        );
        println!(
            "OBS {row} durable records in the new run's first request: {records:?}; the request offered {STATUS_TOOL}: {:?}; the stand-in's acts: {acted:?}",
            host.stand_in.offered(requests_idle, STATUS_TOOL)
        );
        assert!(woke, "the job's end started no model request");
        assert_eq!(runs, 1, "the end did not start exactly one run");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].job_id, job_id);
        assert_eq!(acted.len(), 1, "the stand-in did not act exactly once");
        assert_eq!(acted[0].request, requests_idle);
        let in_woken_turn = host
            .stand_in
            .answer(&acted[0].call_id)
            .expect("the woken turn's call was not answered");
        println!(
            "OBS {row} the woken turn's call's answer: is_error={} {}",
            in_woken_turn.is_error,
            clip(&in_woken_turn.text_content())
        );

        assert!(
            in_prompt_turn.is_error && in_prompt_turn.text_content().contains("access_denied"),
            "the launch policy did not deny the tool in a prompt-started turn: the row shows nothing"
        );
        assert!(
            in_woken_turn.is_error,
            "the woken turn ran a tool the agent's launch policy denies"
        );
        assert_eq!(
            in_woken_turn.text_content(),
            in_prompt_turn.text_content(),
            "the woken turn's denial differs from the prompt-started turn's"
        );
        assert!(
            !in_woken_turn.text_content().contains("p1-result-token"),
            "the denied tool's answer reached the woken turn"
        );
    }

    /// A dispatch admission that holds every call of one tool until the row
    /// gives a permit, and keeps the id of every call it held.
    struct HoldGate {
        held_tool: &'static str,
        entered: Mutex<Vec<String>>,
        permits: tokio::sync::Semaphore,
    }

    impl HoldGate {
        fn new(held_tool: &'static str) -> Self {
            Self {
                held_tool,
                entered: Mutex::new(Vec::new()),
                permits: tokio::sync::Semaphore::new(0),
            }
        }

        fn entered(&self) -> Vec<String> {
            self.entered.lock().expect("entered").clone()
        }

        /// Admit one held call.
        fn admit_one(&self) {
            self.permits.add_permits(1);
        }

        /// Waits until `count` calls reached the gate, within `bound`.
        async fn entered_within(&self, count: usize, bound: Duration) -> bool {
            let deadline = Instant::now() + bound;
            while self.entered().len() < count && Instant::now() < deadline {
                tokio::time::sleep(SAMPLE).await;
            }
            self.entered().len() >= count
        }
    }

    #[async_trait::async_trait]
    impl ToolDispatchAdmission for HoldGate {
        async fn await_dispatch_admission(
            &self,
            call: ToolCallView<'_>,
            _context: Option<&ToolDispatchContext>,
            _effect_kind: meerkat_core::LiveBridgeEffectKind,
        ) -> Result<(), meerkat_core::ToolError> {
            if call.name == self.held_tool {
                self.entered
                    .lock()
                    .expect("entered")
                    .push(call.id.to_string());
                match self.permits.acquire().await {
                    Ok(permit) => permit.forget(),
                    Err(_) => {
                        return Err(meerkat_core::ToolError::execution_failed(
                            "the row's gate was closed",
                        ));
                    }
                }
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_tool_call_the_sessions_dispatch_admission_holds_is_held_in_the_woken_turn() {
        let host = Host::open("P2").await;
        let row = host.row;
        // The session's own dispatch admission (the seam a host's approval
        // waits at) holds every job status read until the row admits it.
        let gate = Arc::new(HoldGate::new(STATUS_TOOL));
        let agent = host
            .agent(SessionBuildOptions {
                tool_dispatch_admission: Some(gate.clone()),
                ..Default::default()
            })
            .await;
        let release = host.temp.path().join("RELEASE");
        let job_id = agent
            .start_job("p2_start", &held_job(&release, "p2-result-token"))
            .await;
        println!(
            "OBS {row} calls held at the gate after the start turn: {:?}",
            gate.entered()
        );
        assert!(
            gate.entered().is_empty(),
            "the gate held a call other than the status read"
        );

        // A prompt-started turn: the agent's status read is held, the turn
        // waits, and the read runs only once the row admits it.
        host.stand_in.push(
            "p2_prompt_status",
            STATUS_TOOL,
            serde_json::json!({ "job_id": job_id }),
        );
        let prompt_turn = tokio::spawn(prompt_outcome(
            Arc::clone(&host.adapter),
            agent.session_id.clone(),
            "read the job's status".to_string(),
        ));
        let held_in_prompt = gate.entered_within(1, TURN_BOUND).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let prompt_finished_while_held = prompt_turn.is_finished();
        let prompt_answer_while_held = host.stand_in.answer("p2_prompt_status").is_some();
        println!(
            "OBS {row} the prompt-started turn: held at the gate: {held_in_prompt} ({:?}); 1 s later the turn finished: {prompt_finished_while_held}, the call answered: {prompt_answer_while_held}, is_active {:?}",
            gate.entered(),
            agent.is_active().await
        );
        gate.admit_one();
        let prompt_outcome = prompt_turn.await.expect("join the prompt turn");
        let prompt_answer = host.stand_in.answer("p2_prompt_status");
        println!(
            "OBS {row} after the row admitted it: the turn {prompt_outcome}; the call's answer: {}",
            clip(
                &prompt_answer
                    .as_ref()
                    .map_or("NO ANSWER".to_string(), ToolResult::text_content)
            )
        );
        assert!(held_in_prompt, "the prompt-started call was not held");
        assert_eq!(gate.entered(), ["p2_prompt_status"]);
        assert!(
            !prompt_finished_while_held && !prompt_answer_while_held,
            "the prompt-started turn went on past its held call: the row shows nothing"
        );
        assert_eq!(prompt_outcome, "completed");
        assert!(
            prompt_answer.is_some_and(|answer| answer.text_content().contains(&job_id)),
            "the admitted call did not run"
        );

        // The job's own end is the only thing that happens from here on. The
        // woken turn's status read reaches the same gate and waits there.
        let requests_idle = host.stand_in.calls();
        let released_at = host.now();
        std::fs::write(&release, b"go").expect("release the job");
        let held_in_woken = gate.entered_within(2, JOB_END_BOUND).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        let acted = host.stand_in.acted();
        let woken_call = acted.first().map(|act| act.call_id.clone());
        let woken_answer_while_held = woken_call
            .as_deref()
            .and_then(|call_id| host.stand_in.answer(call_id))
            .is_some();
        let runs_started = agent.events.named("run_started", released_at);
        let runs_completed_while_held = agent.events.named("run_completed", released_at);
        let requests_while_held = host.stand_in.calls() - requests_idle;
        println!(
            "OBS {row} after the release (+{released_at} ms): held at the gate: {held_in_woken} ({:?}); 2 s later: runs started {runs_started}, completed {runs_completed_while_held}; model requests {requests_while_held}; the woken call {woken_call:?} answered: {woken_answer_while_held}; is_active {:?}; durable records in the new run's first request: {:?}",
            gate.entered(),
            agent.is_active().await,
            records_in_new_part(&host, requests_idle)
        );
        gate.admit_one();
        let deadline = Instant::now() + TURN_BOUND;
        while agent.events.named("run_completed", released_at) == 0 && Instant::now() < deadline {
            tokio::time::sleep(SAMPLE).await;
        }
        let woken_answer = woken_call
            .as_deref()
            .and_then(|call_id| host.stand_in.answer(call_id));
        println!(
            "OBS {row} after the row admitted it: runs completed {}; the woken call's answer: {}; events: {}",
            agent.events.named("run_completed", released_at),
            clip(
                &woken_answer
                    .as_ref()
                    .map_or("NO ANSWER".to_string(), ToolResult::text_content)
            ),
            agent.events.line(released_at)
        );

        assert!(
            held_in_woken,
            "the woken turn's call did not reach the session's dispatch admission"
        );
        assert_eq!(runs_started, 1, "the end did not start exactly one run");
        assert_eq!(acted.len(), 1, "the stand-in did not act exactly once");
        assert_eq!(
            gate.entered().get(1),
            woken_call.as_ref(),
            "the gate held another call than the woken turn's"
        );
        assert!(
            !woken_answer_while_held,
            "the woken turn's held call ran before it was admitted"
        );
        assert_eq!(
            runs_completed_while_held, 0,
            "the woken turn completed past its held call"
        );
        assert_eq!(
            requests_while_held, 1,
            "the woken turn asked the model again past its held call"
        );
        assert_eq!(
            agent.events.named("run_completed", released_at),
            1,
            "the woken turn did not complete once its call was admitted"
        );
        assert!(
            woken_answer.is_some_and(|answer| answer.text_content().contains("p2-result-token")),
            "the admitted call did not reach the job's result"
        );
    }

    #[tokio::test]
    async fn a_job_registered_as_the_shell_registers_its_own_start_wakes_an_ungoverned_agent() {
        let host = Host::open("P3").await;
        let row = host.row;
        let agent = host.agent(SessionBuildOptions::default()).await;
        assert_eq!(agent.host_prompt("say ok").await, "completed");
        let job = RegisteredJob::start(&host.adapter, &agent.session_id).await;
        let requests_idle = host.stand_in.calls();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let requests_while_running = host.stand_in.calls() - requests_idle;

        let ended_at = host.now();
        job.complete("p3-result-token");
        let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
        tokio::time::sleep(QUIET_WINDOW).await;
        let runs = agent.events.named("run_started", ended_at);
        let records = records_in_new_part(&host, requests_idle);
        println!(
            "OBS {row} job {} registered with the session's registry; model requests in 1 s while it ran: {requests_while_running}; ended at +{ended_at} ms; the classifier: {}; woke={woke}; runs started {runs}; durable records in the new run's first request: {records:?}; events: {}",
            job.job_id,
            job.starter_classification(),
            agent.events.line(ended_at)
        );

        assert_eq!(requests_while_running, 0, "the idle agent asked the model");
        assert!(
            woke,
            "the registered job's end started no model request: the governed row's zero shows nothing"
        );
        assert_eq!(runs, 1, "the end did not start exactly one run");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].job_id, job.job_id);
        assert!(
            records[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("p3-result-token")),
            "the record does not carry the job's result"
        );
    }
}

/// A stock governed realm: what a job end starts there, and under what
/// authority the job's notice reaches the agent.
mod governed_realm_rows {
    use std::collections::{HashMap, VecDeque};
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use meerkat::governed_realm::stock::issuance::{
        DEFAULT_STOCK_AGENT, McpOperations, StockGrantRequest, StockGrantTarget, grant_stock_agent,
    };
    use meerkat::governed_realm::stock::{StockGovernance, StockPrincipals, govern_stock_realm};
    use meerkat::governed_realm::{
        RealmGovernance, open_governed_realm_persistence_with_provider,
        open_stock_realm_persistence_as,
    };
    use meerkat::surface::{
        PersistentRuntimeExecutor, build_runtime_backed_service_with_default_reconfigure_host,
    };
    use meerkat::{
        AgentFactory, DiskStorageProvider, FactoryAgentBuilder, PersistentSessionService,
    };
    use meerkat_core::authorization::{
        ModelAuthorizationFacts, ModelAuthorizationUse, OperationObservedOutcome,
    };
    use meerkat_core::connection::{AuthCredentialIdentity, RealmId};
    use meerkat_core::mcp_config::McpServerConfig;
    use meerkat_core::service::{
        CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
        SessionService,
    };
    use meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME;
    use meerkat_core::{
        Config, ControllerModelClient, ControllerModelSelection, Provider, Session,
        SessionLlmIdentity, StopReason,
    };
    use meerkat_llm_core::{
        LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest, LlmStream, PreparedLlmRequest,
    };
    use meerkat_runtime::completion::CompletionOutcome;
    use meerkat_runtime::input::{ContinuationInput, Input, PromptInput};
    use meerkat_store::{RealmBackend, RealmPaths};
    use serde_json::{Value, json};

    use super::*;

    const REALM: &str = "governed-job-end";
    const MODEL: &str = "claude-sonnet-4-5";
    const ENDPOINT: &str = "https://governed-job-end.invalid/messages";
    const RECORDS: &str = "records";
    const READ: &str = "read_record";
    const LIST: &str = "list_records";
    const DELETE: &str = "delete_record";

    /// The exact typed feedback a stock governed realm gives a call its
    /// grants do not cover (`stock_governed_prompt.rs`, the refused delete).
    const DENIED: &str = r#"{"data":{"kind":"denied","tool_invoked":false},"error":"operation_refused","message":"operation unavailable under current authorization"}"#;
    /// The exact typed feedback for an operation the realm's review rules
    /// put at R3 where no human route is installed (`stock_governed_prompt.rs`,
    /// the R3 rule): it needs a human's consent, and none was issued.
    const HUMAN_CONSENT_REQUIRED: &str = r#"{"data":{"kind":"human_consent_required"},"error":"review_unsatisfied","message":"this action requires human consent"}"#;

    fn realm() -> RealmId {
        RealmId::parse(REALM).expect("realm")
    }

    fn identity() -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: MODEL.into(),
            provider: Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        }
    }

    /// The stand-in controller's credential identity of one row.
    fn controller_credential(account: &str) -> AuthCredentialIdentity {
        serde_json::from_value(json!({"realm": REALM, "account": account}))
            .expect("nonsecret controller credential identity")
    }

    fn selection(account: &str) -> ControllerModelSelection {
        ControllerModelSelection::new(
            identity(),
            controller_credential(account),
            "scripted-profile".into(),
            "scripted-transport".into(),
        )
    }

    fn model_facts(account: &str) -> ModelAuthorizationFacts {
        ModelAuthorizationFacts {
            identity: Arc::new(identity()),
            wire_model: MODEL.into(),
            hosted_capabilities: Arc::from([]),
            backend_profile_id: Some("scripted-profile".into()),
            backend_kind: "scripted-transport".into(),
            endpoint: ENDPOINT.into(),
            credential: Some(controller_credential(account)),
            usage: ModelAuthorizationUse::ControllerInference,
            live_channel: None,
        }
    }

    /// A stdio MCP server listing two read operations and a delete. It
    /// answers every `tools/call` with the record and appends each request
    /// line to `log`.
    fn records_server(log: &Path) -> McpServerConfig {
        let script = format!(
            r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> '{log}'
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-03-26","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"records","version":"0"}}}}}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"read_record","description":"Read one record","inputSchema":{{"type":"object","properties":{{"record":{{"type":"string"}}}},"required":["record"],"additionalProperties":false}}}},{{"name":"list_records","description":"List record ids","inputSchema":{{"type":"object","properties":{{}},"additionalProperties":false}}}},{{"name":"delete_record","description":"Delete one record","inputSchema":{{"type":"object","properties":{{"record":{{"type":"string"}}}},"required":["record"],"additionalProperties":false}}}}]}}}}\n' "$id" ;;
    *'"method":"tools/call"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"record-7 value"}}]}}}}\n' "$id" ;;
  esac
done
"#,
            log = log.display()
        );
        let mut server = McpServerConfig::stdio(
            RECORDS,
            "/bin/sh",
            vec!["-c".to_owned(), script],
            HashMap::new(),
        );
        // The installation's access ceiling admits all three; the agent's
        // grants decide which of them it may invoke.
        server.access = Some(meerkat_core::McpServerAccess::allowing([
            READ, LIST, DELETE,
        ]));
        server
    }

    /// The realm's own config document.
    fn realm_config(paths: &RealmPaths) -> meerkat_core::ConfigRuntime {
        meerkat_core::ConfigRuntime::new(
            Arc::new(meerkat_core::FileConfigStore::new(
                paths.config_path.clone(),
                meerkat_models::canonical(),
            )),
            paths.config_path.with_file_name("config_state.json"),
        )
    }

    /// The realm's installations exactly as persisted.
    async fn installed(paths: &RealmPaths) -> Vec<McpServerConfig> {
        meerkat_core::McpRealmPersistTarget::new(&realm_config(paths))
            .servers()
            .await
            .expect("realm installations")
            .0
    }

    /// Materialize the realm, govern it as the local operator, install the
    /// records server in its own config, and issue the default agent's
    /// grants through stock issuance: the catalog, the records read only, and
    /// its controller grant for exactly the stand-in controller's route. With
    /// `review_rule`, the realm's own document also carries it.
    async fn provision(
        root: &Path,
        log: &Path,
        account: &str,
        review_rule: Option<&str>,
    ) -> RealmPaths {
        drop(
            open_governed_realm_persistence_with_provider(
                &DiskStorageProvider,
                root,
                REALM,
                Some(RealmBackend::Sqlite),
                None,
                None,
                RealmGovernance::Ungoverned,
            )
            .await
            .expect("the realm materializes"),
        );
        let principals = StockPrincipals::for_local_operator(&realm()).expect("local operator");
        govern_stock_realm(root, REALM, &principals)
            .await
            .expect("the operator governs the realm");
        let paths = meerkat_store::realm_paths_in(root, REALM);
        meerkat_core::McpRealmPersistTarget::new(&realm_config(&paths))
            .add(records_server(log), None)
            .await
            .expect("realm installation");
        let route = model_facts(account)
            .controller_route_key()
            .expect("the stand-in controller's route key");
        for target in [
            StockGrantTarget::Catalog,
            StockGrantTarget::Mcp {
                server: RECORDS.to_string(),
                operations: McpOperations::Exact([READ.to_string()].into()),
            },
            StockGrantTarget::Controller {
                routes: [route].into(),
            },
        ] {
            grant_stock_agent(
                root,
                REALM,
                &principals,
                &StockGrantRequest {
                    agent: DEFAULT_STOCK_AGENT.to_string(),
                    target,
                    expires_in_ms: None,
                },
            )
            .await
            .expect("the operator issues and selects the grant");
        }
        if let Some(rule) = review_rule {
            // The trusted host administers the review section in the realm's
            // own document; the open reads it.
            let mut document =
                std::fs::read_to_string(&paths.config_path).expect("the realm's document");
            document.push_str(rule);
            std::fs::write(&paths.config_path, document).expect("the realm's review section");
        }
        paths
    }

    /// The review rule that puts the records read at R3.
    fn records_read_needs_consent() -> String {
        format!(
            "\n[[governance.review.rules]]\n\
             target = {{ kind = \"mcp_operation\", server = \"{RECORDS}\", operation = \"{READ}\" }}\n\
             tier = \"r3\"\nconsent_assurance = \"device_trusted\"\n"
        )
    }

    type Calls = Vec<(&'static str, &'static str, Value)>;

    /// The stand-in controller of a governed realm. Every request passes its
    /// native controller authorization before it is answered; a request that
    /// arrives without one is counted. The calls the row queued come first,
    /// one set per request; with none queued it answers plain text. Every
    /// request is kept, with the tools it offered.
    struct StandIn {
        account: &'static str,
        queue: Mutex<VecDeque<Calls>>,
        requests: Mutex<Vec<Vec<Message>>>,
        offered: Mutex<Vec<Vec<String>>>,
        unauthorized: AtomicUsize,
    }

    impl StandIn {
        fn new(account: &'static str) -> Arc<Self> {
            Arc::new(Self {
                account,
                queue: Mutex::default(),
                requests: Mutex::default(),
                offered: Mutex::default(),
                unauthorized: AtomicUsize::new(0),
            })
        }

        fn push(&self, calls: Calls) {
            self.queue.lock().expect("queue").push_back(calls);
        }

        fn calls(&self) -> usize {
            self.requests.lock().expect("requests").len()
        }

        fn request(&self, index: usize) -> Option<Vec<Message>> {
            self.requests.lock().expect("requests").get(index).cloned()
        }

        fn offered(&self, index: usize) -> Vec<String> {
            self.offered
                .lock()
                .expect("offered")
                .get(index)
                .cloned()
                .unwrap_or_default()
        }

        /// The answer to the call `call_id` as the model was sent it.
        fn answer(&self, call_id: &str) -> Option<ToolResult> {
            let requests = self.requests.lock().expect("requests");
            requests
                .iter()
                .rev()
                .find_map(|messages| answer_in(messages, call_id))
        }

        /// How many of the requests so far hold a durable job record.
        fn requests_with_a_durable_record(&self) -> usize {
            self.requests
                .lock()
                .expect("requests")
                .iter()
                .filter(|messages| job_blocks(messages).iter().any(|block| block.persisted))
                .count()
        }

        fn respond<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            self.offered.lock().expect("offered").push(
                request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
            );
            self.requests
                .lock()
                .expect("requests")
                .push(request.messages.clone());
            let queued = self.queue.lock().expect("queue").pop_front();
            let events: Vec<Result<LlmEvent, LlmError>> = match queued {
                Some(calls) => calls
                    .into_iter()
                    .map(|(id, name, args)| {
                        Ok(LlmEvent::ToolCallComplete {
                            id: id.into(),
                            name: name.into(),
                            args,
                            meta: None,
                        })
                    })
                    .chain([Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::ToolUse),
                    })])
                    .collect(),
                None => vec![
                    Ok(LlmEvent::TextDelta {
                        delta: "ok".into(),
                        meta: None,
                    }),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                    }),
                ],
            };
            Box::pin(futures::stream::iter(events))
        }
    }

    #[async_trait::async_trait]
    impl LlmClient for StandIn {
        fn plain_model_route(
            &self,
            logical_model: &str,
        ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable>
        {
            if logical_model != MODEL {
                return Err(meerkat_core::ControllerFactsUnavailable);
            }
            meerkat_llm_core::PlainModelRoute::new(ENDPOINT, MODEL)
        }
        fn controller_model_selection(&self) -> Option<ControllerModelSelection> {
            Some(selection(self.account))
        }
        fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
            Ok(messages.to_vec())
        }
        fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
            // Work that reaches the provider outside the prepared entry
            // carries no controller authorization.
            self.unauthorized.fetch_add(1, Ordering::SeqCst);
            self.respond(request)
        }
        fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
            match request.authorization() {
                None => {
                    self.unauthorized.fetch_add(1, Ordering::SeqCst);
                }
                Some(authorization) => {
                    let check = authorization
                        .prepare(model_facts(self.account))
                        .expect("native controller authorization")
                        .current()
                        .expect("final controller entry check");
                    check
                        .observe_entry(meerkat_core::OperationEntryBoundary::ModelRequest)
                        .expect("transport entry");
                    check
                        .observe_outcome(OperationObservedOutcome::HttpResponse { status: 200 })
                        .expect("fixture response");
                }
            }
            self.respond(request.request())
        }
        fn provider(&self) -> Provider {
            Provider::Anthropic
        }
        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// One process's stock composition of the governed realm, acting as the
    /// default agent.
    struct Governed {
        row: &'static str,
        started: Instant,
        stand_in: Arc<StandIn>,
        machine: Arc<MeerkatMachine>,
        service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
        stock: Arc<StockGovernance>,
    }

    struct GovernedSession {
        session_id: SessionId,
        controller: ControllerModelClient,
        events: Events,
    }

    impl Governed {
        /// Open the governed realm as the default agent through the stock
        /// open, with the persistent runtime-backed service and the real
        /// factory; with `shell`, the factory composes the real shell tool.
        async fn open(row: &'static str, root: &Path, stand_in: Arc<StandIn>, shell: bool) -> Self {
            let started = Instant::now();
            println!(
                "OBS {row} row started at {} (UTC wall clock); every later time is milliseconds from here",
                chrono::Utc::now().to_rfc3339()
            );
            let (_, bundle) = open_stock_realm_persistence_as(
                &DiskStorageProvider,
                root,
                REALM,
                Some(RealmBackend::Sqlite),
                None,
                None,
                DEFAULT_STOCK_AGENT,
            )
            .await
            .expect("the governed realm opens");
            let stock = Arc::clone(
                bundle
                    .stock_governance()
                    .expect("a governed realm opens with the stock composition"),
            );
            let mut config = Config::default();
            let factory = if shell {
                config.shell.program = "sh".to_string();
                config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
                AgentFactory::new(root.join("sessions")).shell(true)
            } else {
                AgentFactory::minimal()
            };
            let mut builder = FactoryAgentBuilder::new(factory, config);
            builder.default_llm_client = Some(Arc::clone(&stand_in) as Arc<dyn LlmClient>);
            // The installation's tools must be routed before the first model
            // call.
            builder.wait_for_mcp = true;
            let (service, machine) = build_runtime_backed_service_with_default_reconfigure_host(
                builder,
                4,
                bundle,
                root.join("config-state.json"),
            )
            .expect("compose the runtime-backed service");
            // The realm's one owner holds its stand-in controller credential
            // from the open.
            meerkat_core::publish_token_lifecycle_acquired_for_identity_within(
                &machine.generated_auth_lease_handle(),
                &controller_credential(stand_in.account),
                &meerkat_core::auth::PersistedTokens::api_key("synthetic-governed-job-end"),
                tokio::time::Instant::now() + TURN_BOUND,
            )
            .await
            .expect("controller credential");
            Self {
                row,
                started,
                stand_in,
                machine,
                service,
                stock,
            }
        }

        fn now(&self) -> u128 {
            self.started.elapsed().as_millis()
        }

        /// A stock session prepared like the stock CLI prepares it:
        /// bindings, the agent bound to the registration, the session built
        /// on those bindings with the realm's installations, then its
        /// executor. Its event channel is read from before its first turn.
        async fn session(&self, servers: Vec<McpServerConfig>) -> GovernedSession {
            let row = self.row;
            let seed = Session::new();
            let session_id = seed.id().clone();
            let bindings = self
                .machine
                .prepare_bindings(session_id.clone())
                .await
                .expect("runtime bindings");
            self.stock
                .bind_session_agent(
                    &self.machine,
                    &session_id,
                    servers.iter().map(|server| server.name.as_str()),
                )
                .await
                .expect("the agent binds to the session's registration");
            self.service
                .create_session(CreateSessionRequest {
                    model: MODEL.into(),
                    prompt: "".into(),
                    injected_context: Vec::new(),
                    system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
                    max_tokens: None,
                    event_tx: None,
                    initial_turn: InitialTurnPolicy::Defer,
                    deferred_prompt_policy: DeferredPromptPolicy::Discard,
                    build: Some(SessionBuildOptions {
                        resume_session: Some(seed),
                        resume_session_intent: meerkat_core::SessionBuildIntent::Mint,
                        mcp_servers: servers,
                        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                        ..Default::default()
                    }),
                    labels: None,
                })
                .await
                .expect("the session is created");
            let witness = self
                .service
                .live_session_actor_witness(&session_id)
                .await
                .expect("live session actor");
            self.machine
                .register_session_with_executor(
                    session_id.clone(),
                    Box::new(
                        PersistentRuntimeExecutor::new(
                            Arc::clone(&self.service),
                            Arc::clone(&self.machine),
                            session_id.clone(),
                        )
                        .with_publication_actor_witness(witness.clone())
                        .expect("the executor holds the live actor's publication authority"),
                    ),
                )
                .await
                .expect("executor registration");
            let controller = {
                let lease = self
                    .service
                    .acquire_live_session_actor_turn_boundary_lease_exact(&witness)
                    .await
                    .expect("turn boundary lease")
                    .expect("live actor");
                self.service
                    .pin_controller_client_for_actor(&lease)
                    .await
                    .expect("pinned controller")
            };
            let stream = self
                .service
                .subscribe_session_events(&session_id)
                .await
                .expect("open the session's event channel");
            let events = Events::read(stream, self.started);
            println!(
                "OBS {row} governed session {session_id} built at +{} ms; its event channel is read",
                self.now()
            );
            GovernedSession {
                session_id,
                controller,
                events,
            }
        }

        /// The operator's prompt through `bind_prompt`, the ordinary accept
        /// and the original's admission; the outcome as text.
        async fn prompt(&self, session: &GovernedSession, text: &str) -> String {
            let row = self.row;
            let asked = self.now();
            let outcome = match self
                .stock
                .bind_prompt(
                    &self.machine,
                    &session.session_id,
                    Input::Prompt(PromptInput::new(text, None)),
                    session.controller.clone(),
                )
                .await
            {
                Err(error) => format!("REFUSED at binding: {error:?}"),
                Ok((input, pending)) => match self
                    .machine
                    .accept_input_with_completion(&session.session_id, input)
                    .await
                {
                    Err(error) => format!("REFUSED at admission: {error:?}"),
                    Ok((_outcome, None)) => "accepted without a completion handle".to_string(),
                    Ok((_outcome, Some(handle))) => {
                        pending.admit().expect("the original is held as admitted");
                        match tokio::time::timeout(TURN_BOUND, handle.wait()).await {
                            Ok(Ok(CompletionOutcome::Completed(_))) => "completed".to_string(),
                            Ok(Ok(other)) => format!("other outcome: {other:?}"),
                            Ok(Err(error)) => format!("waiter error: {error:?}"),
                            Err(_) => "timed out".to_string(),
                        }
                    }
                },
            };
            println!(
                "OBS {row} governed prompt {text:?}: asked at +{asked} ms, returned at +{} ms: {outcome}; model requests so far {}",
                self.now(),
                self.stand_in.calls()
            );
            outcome
        }

        /// Whether the session runs a turn now, by the service's own read.
        async fn is_active(&self, session: &GovernedSession) -> Option<bool> {
            self.service
                .read(&session.session_id)
                .await
                .ok()
                .map(|view| view.state.is_active)
        }

        /// End this process's composition as a process exit would begin it:
        /// the session's registration torn down and its live actor
        /// discarded.
        async fn close(&self, session: &GovernedSession) {
            let row = self.row;
            let unregistered = self
                .machine
                .unregister_current_session_registration_until_terminal(&session.session_id)
                .await;
            let discarded = self.service.discard_live_session(&session.session_id).await;
            println!(
                "OBS {row} the session's registration torn down: {unregistered:?}; its live actor discarded: {discarded:?}"
            );
        }
    }

    /// The `tools/call` request lines the records server received.
    fn server_calls(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("\"method\":\"tools/call\""))
            .map(str::to_owned)
            .collect()
    }

    async fn wait_listed(log: &Path) {
        tokio::time::timeout(TURN_BOUND, async {
            while !std::fs::read_to_string(log)
                .unwrap_or_default()
                .contains("tools/list")
            {
                tokio::time::sleep(SAMPLE).await;
            }
        })
        .await
        .expect("the installation listed its tools");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stock_governed_realm_refuses_the_agents_own_background_shell_start() {
        let root = tempfile::tempdir().expect("state root");
        let log = root.path().join("records.log");
        let paths = provision(root.path(), &log, "controller-shell-start", None).await;
        let stand_in = StandIn::new("controller-shell-start");
        let realm = Governed::open("G1", root.path(), stand_in.clone(), true).await;
        let row = realm.row;
        let session = realm.session(installed(&paths).await).await;
        wait_listed(&log).await;

        let marker = root.path().join("G1-JOB-RAN");
        stand_in.push(vec![(
            "g1_start",
            "shell",
            json!({ "command": format!("echo ran > '{}'", marker.display()), "background": true }),
        )]);
        let outcome = realm.prompt(&session, "start the job").await;
        let answer = stand_in.answer("g1_start");
        let requests_after_turn = stand_in.calls();
        tokio::time::sleep(QUIET_WINDOW).await;
        let unasked = stand_in.calls() - requests_after_turn;
        println!(
            "OBS {row} the prompt {outcome}; the first request offered: {:?}; the shell call's answer: {}; the job's marker file exists: {}; model requests after the turn {unasked}; requests without controller authorization {}; events: {}",
            stand_in.offered(0),
            answer
                .as_ref()
                .map_or("NO ANSWER".to_string(), |answer| format!(
                    "is_error={} {}",
                    answer.is_error,
                    clip(&answer.text_content())
                )),
            marker.exists(),
            stand_in.unauthorized.load(Ordering::SeqCst),
            session.events.line(0)
        );

        assert_eq!(outcome, "completed", "the governed prompt did not complete");
        let answer = answer.expect("the shell call was not answered");
        assert!(
            answer.is_error,
            "a stock governed realm ran the agent's shell call"
        );
        assert!(
            job_id_in(&answer.text_content()).is_none(),
            "the refused shell call's answer names a job"
        );
        assert!(!marker.exists(), "the refused shell call's command ran");
        assert_eq!(unasked, 0, "something asked the model after the turn");
        assert_eq!(
            stand_in.unauthorized.load(Ordering::SeqCst),
            0,
            "a request reached the controller without its authorization"
        );
        realm.close(&session).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_job_end_in_a_governed_realm_starts_no_turn_and_its_notice_rides_the_next_governed_prompt()
     {
        let root = tempfile::tempdir().expect("state root");
        let log = root.path().join("records.log");
        let paths = provision(
            root.path(),
            &log,
            "controller-job-end",
            Some(&records_read_needs_consent()),
        )
        .await;
        let stand_in = StandIn::new("controller-job-end");
        let realm = Governed::open("G2", root.path(), stand_in.clone(), false).await;
        let row = realm.row;
        let session = realm.session(installed(&paths).await).await;
        wait_listed(&log).await;

        // The agent's own governed turn, then idle.
        assert_eq!(realm.prompt(&session, "say ok").await, "completed");
        let job = RegisteredJob::start(&realm.machine, &session.session_id).await;
        let requests_idle = stand_in.calls();
        let active_before = realm.is_active(&session).await;

        // The job ends while the agent is idle. Nothing else happens.
        let ended_at = realm.now();
        job.complete("g2-result-token");
        // Longer than the bound an ungoverned agent is woken within (the
        // control row), and than the wake's own retry ladder (1 s at most).
        tokio::time::sleep(QUIET_WINDOW * 2).await;
        let asked_by_the_end = stand_in.calls() - requests_idle;
        let runs_by_the_end = session.events.named("run_started", ended_at);
        println!(
            "OBS {row} job {} registered with the governed session's registry; is_active before its end {active_before:?}; ended at +{ended_at} ms; the classifier: {}; in {} ms after it: model requests {asked_by_the_end}, runs started {runs_by_the_end}; events: {}",
            job.job_id,
            job.starter_classification(),
            (QUIET_WINDOW * 2).as_millis(),
            session.events.line(ended_at)
        );

        // The continuation the wake builds, offered to the governed runtime's
        // admission directly, as the wake offers it.
        let record = meerkat_core::types::SystemNoticeMessage::persisted_background_job(
            &format!("shell background job {}", job.job_id),
            &job.job_id,
            JobEndStatus::Completed,
            "g2-result-token".to_string(),
        );
        let admitted = realm
            .machine
            .accept_input_with_completion(
                &session.session_id,
                Input::Continuation(ContinuationInput::starter_job_ended(record, Vec::new())),
            )
            .await;
        let admission = match &admitted {
            Ok((outcome, handle)) => format!(
                "ADMITTED: {outcome:?}; completion handle: {}",
                handle.is_some()
            ),
            Err(error) => format!("REFUSED: {error:?}"),
        };
        tokio::time::sleep(Duration::from_secs(1)).await;
        let asked_by_the_probe = stand_in.calls() - requests_idle;
        println!(
            "OBS {row} the starter continuation offered to the governed admission: {admission}; model requests since the job's end {asked_by_the_probe}"
        );

        // The agent's next governed prompt: the job's notice reaches it in
        // that turn. In it the agent loads the records operations and calls
        // the delete its grants do not cover and the read the realm's rule
        // puts at R3.
        stand_in.push(vec![(
            "g2_load",
            TOOL_CATALOG_LOAD_NAME,
            json!({"names": [READ, DELETE]}),
        )]);
        stand_in.push(vec![
            ("g2_delete", DELETE, json!({"record": "record-7"})),
            ("g2_read", READ, json!({"record": "record-7"})),
        ]);
        let prompt_from = realm.now();
        let outcome = realm.prompt(&session, "what happened?").await;
        let first = stand_in.request(requests_idle).unwrap_or_default();
        let notices = job_blocks(&first);
        let delete = stand_in.answer("g2_delete");
        let read = stand_in.answer("g2_read");
        let requests_after_turn = stand_in.calls();
        tokio::time::sleep(QUIET_WINDOW).await;
        let unasked = stand_in.calls() - requests_after_turn;
        println!(
            "OBS {row} the next governed prompt {outcome}; job blocks in its first request: {notices:?}; the delete's answer: {}; the read's answer: {}; calls the records server received: {:?}; runs started since the prompt {}; model requests after the turn {unasked}; requests holding a durable job record {}; requests without controller authorization {}",
            delete
                .as_ref()
                .map_or("NO ANSWER".to_string(), ToolResult::text_content),
            read.as_ref()
                .map_or("NO ANSWER".to_string(), ToolResult::text_content),
            server_calls(&log),
            session.events.named("run_started", prompt_from),
            stand_in.requests_with_a_durable_record(),
            stand_in.unauthorized.load(Ordering::SeqCst)
        );

        assert_eq!(active_before, Some(false), "the agent was not idle");
        assert_eq!(
            asked_by_the_end, 0,
            "a job end asked the model in a governed realm with no governed input"
        );
        assert_eq!(
            runs_by_the_end, 0,
            "a job end started a run in a governed realm with no governed input"
        );
        assert!(
            admitted.is_err(),
            "the governed runtime admitted a continuation that carries no authority: {admission}"
        );
        assert_eq!(
            asked_by_the_probe, 0,
            "the refused continuation asked the model"
        );
        assert_eq!(
            outcome, "completed",
            "the next governed prompt did not complete"
        );
        // The ordinary notice names the operation (the shell derives its
        // operation ids from its job ids; this row's registration does not),
        // so the row knows it by the result it carries.
        assert_eq!(
            notices
                .iter()
                .filter(|block| block.detail.as_deref() == Some("g2-result-token"))
                .count(),
            1,
            "the next governed turn's first request does not hold the job's notice once"
        );
        assert_eq!(notices.len(), 1, "the request holds another job's notice");
        assert!(
            notices.iter().all(|block| !block.persisted),
            "the wake's durable record reached a governed request"
        );
        assert_eq!(
            stand_in.requests_with_a_durable_record(),
            0,
            "a governed request held a wake's durable record"
        );
        assert_eq!(
            delete.map(|answer| (answer.is_error, answer.text_content())),
            Some((true, DENIED.to_string())),
            "beside the job's notice the delete was not refused as in any governed turn"
        );
        assert_eq!(
            read.map(|answer| (answer.is_error, answer.text_content())),
            Some((true, HUMAN_CONSENT_REQUIRED.to_string())),
            "beside the job's notice the R3 read was not held for consent as in any governed turn"
        );
        assert_eq!(
            server_calls(&log),
            Vec::<String>::new(),
            "an operation reached the records server"
        );
        assert_eq!(
            session.events.named("run_started", prompt_from),
            1,
            "a run other than the governed prompt's started"
        );
        assert_eq!(unasked, 0, "something asked the model after the turn");
        assert_eq!(
            stand_in.unauthorized.load(Ordering::SeqCst),
            0,
            "a request reached the controller without its authorization"
        );
        realm.close(&session).await;
    }
}
