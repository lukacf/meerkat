//! A mob member's own background job end starts a turn for that member.
//!
//! A member of a mob is an agent. These rows run the outcome "a background
//! job's end wakes the agent that started it" on mob members: a real mob over
//! a runtime-backed service on a real SQLite realm, members built with the
//! real shell tool and runner, and one stand-in model for every member. The
//! stand-in is given no instruction after a member's start turn: with nothing
//! queued for the member a request belongs to, it builds its call from the
//! job block in the new part of that request, or answers plain text.
//!
//! A request belongs to the member whose tag its user messages hold: every
//! prompt a row sends a member starts with that member's tag, and the row
//! sends a member nothing else. Runs are counted on each member's own session
//! event channel.
//!
//! What the rows show:
//! - member A starts a background job with its own `shell` call and goes
//!   idle; the job ends; exactly one run starts for A, whose first request
//!   holds the job's durable record; member B, idle in the same mob on the
//!   same runtime, gets no run, no request and no event that names the job;
//! - A's registration still serves afterwards: a prompt through the mob
//!   completes, and a second job A starts wakes A again;
//! - the chain bound holds for a member: eight runs for job ends in a row,
//!   then none, with B untouched; after the ninth end (taken as the ordinary
//!   notice-only wake) the member still has its registration, and a prompt
//!   through the mob lets a job end start a run again;
//! - the helper result cut (`ForkJobRecord::durable_terminal_result`), read
//!   on the transcripts the product writes: a helper that replied and whose
//!   own shell job ends later keeps its reply as its result (the woken turn
//!   is a later turn); a helper whose own job ended before it replied has
//!   the reply after it as its result.
//!
//! What the rows do not cover: a member on another host (placed members), a
//! host restart, a flow-driven member, a member whose tools are governed, and
//! a helper seated by a real `fork_off` (the helper rows read the cut on a
//! member's transcript; a fork child on a runtime-backed host has its result
//! read from the runtime's receipt, not from this cut).

#![cfg(any(target_os = "linux", target_os = "macos"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use meerkat::{
    AgentFactory, Config, FactoryAgentBuilder, PersistentSessionService, SessionId, SessionService,
};
use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::types::{HandlingMode, SystemNoticeBlock};
use meerkat_core::{AgentEvent, Message};
use meerkat_mob::{
    AgentIdentity, ForkJobRecord, MemberTurnOptions, MobBuilder, MobDefinition, MobHandle, MobId,
    MobRuntimeMode, MobStorage, Profile, ProfileBinding, ProfileName, SpawnMemberSpec, ToolConfig,
};
use meerkat_runtime::MeerkatMachine;

/// A turn the row asks a member for must return within this.
const TURN_BOUND: Duration = Duration::from_secs(30);
/// A job's end must show (a new model request) within this.
const JOB_END_BOUND: Duration = Duration::from_secs(20);
/// How long a row keeps watching after the thing it waited for: a second
/// run, or a run nobody is owed, would show there.
const QUIET_WINDOW: Duration = Duration::from_secs(4);
/// The period of a row's reads of its own counters.
const SAMPLE: Duration = Duration::from_millis(20);
/// The most characters of one text a row prints.
const PRINTED_CHARS: usize = 600;
/// The name a row keeps for the end of a session event channel.
const CHANNEL_ENDED: &str = "(the event channel ended)";
/// The realm the service is opened in. A member builds under its mob's own
/// realm name; the job store is this realm's.
const REALM: &str = "member-job-end-realm";
/// The tag of every prompt sent to member A, and to member B.
const TAG_A: &str = "[member-a]";
const TAG_B: &str = "[member-b]";
/// The job the chain row's stand-in starts from a job block. It outlasts the
/// turn that starts it, so its end finds the member idle.
const CHAINED_JOB: &str = "sleep 0.4; printf chained";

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

fn user_texts(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::User(user) => Some(meerkat_core::types::text_content(&user.content)),
            _ => None,
        })
        .collect()
}

/// Whether a request belongs to the member with `tag`: one of its user
/// messages holds the tag.
fn belongs_to(messages: &[Message], tag: &str) -> bool {
    user_texts(messages).iter().any(|text| text.contains(tag))
}

/// The tool result that answers `call_id` in `messages`, as JSON text.
fn answer_in(messages: &[Message], call_id: &str) -> Option<String> {
    messages.iter().find_map(|message| match message {
        Message::ToolResults { results, .. } => results
            .iter()
            .find(|result| result.tool_use_id == call_id)
            .map(|result| serde_json::to_string(result).expect("tool result as json")),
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

/// What the stand-in does with a job block it has not acted on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OnJobBlock {
    /// Read the job's status by the id the block names.
    ReadStatus,
    /// Start another background job (the chain row).
    StartAnotherJob,
}

/// One act of the stand-in: the request whose new part held the block, the
/// block, and the id of the call it built from it.
#[derive(Debug, Clone)]
struct Acted {
    request: usize,
    block: JobBlock,
    call_id: String,
}

/// One call a row queued for the member with `tag`.
struct QueuedCall {
    tag: &'static str,
    id: String,
    name: &'static str,
    args: serde_json::Value,
}

/// The stand-in model of every member. A call the row queued for the member
/// a request belongs to comes first, one per request; with none queued it
/// acts on a job block in the request's new part, or answers plain text.
/// Every request is kept.
struct StandIn {
    queue: Mutex<Vec<QueuedCall>>,
    requests: Mutex<Vec<Vec<Message>>>,
    acted: Mutex<Vec<Acted>>,
    on_job_block: Mutex<OnJobBlock>,
}

impl StandIn {
    fn new() -> Self {
        Self {
            queue: Mutex::new(Vec::new()),
            requests: Mutex::new(Vec::new()),
            acted: Mutex::new(Vec::new()),
            on_job_block: Mutex::new(OnJobBlock::ReadStatus),
        }
    }

    fn push(&self, tag: &'static str, id: &str, name: &'static str, args: serde_json::Value) {
        self.queue.lock().expect("queue").push(QueuedCall {
            tag,
            id: id.to_string(),
            name,
            args,
        });
    }

    /// How many model requests were made so far.
    fn calls(&self) -> usize {
        self.requests.lock().expect("requests").len()
    }

    fn request(&self, index: usize) -> Option<Vec<Message>> {
        self.requests.lock().expect("requests").get(index).cloned()
    }

    /// The requests from `from` on that belong to the member with `tag`.
    fn requests_of(&self, tag: &str, from: usize) -> Vec<usize> {
        let requests = self.requests.lock().expect("requests");
        (from..requests.len())
            .filter(|index| belongs_to(&requests[*index], tag))
            .collect()
    }

    fn acted(&self) -> Vec<Acted> {
        self.acted.lock().expect("acted").clone()
    }

    /// The answer to the call `call_id` as the model was sent it.
    fn answer(&self, call_id: &str) -> Option<String> {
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
        let usage = LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::OpenAI,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        };
        let queued = {
            let mut queue = self.queue.lock().expect("queue");
            queue
                .iter()
                .position(|call| belongs_to(&request.messages, call.tag))
                .map(|at| queue.remove(at))
                .map(|call| (call.id, call.name, call.args))
        };
        let next = queued.or_else(|| {
            let mut acted = self.acted.lock().expect("acted");
            let block = job_blocks(new_part(&request.messages))
                .into_iter()
                .find(|block| acted.iter().all(|done| done.block.job_id != block.job_id))?;
            let call_id = format!("stand_in_act_{}", acted.len());
            let call = match *self.on_job_block.lock().expect("on job block") {
                OnJobBlock::ReadStatus => (
                    call_id.clone(),
                    "shell_job_status",
                    serde_json::json!({ "job_id": block.job_id }),
                ),
                OnJobBlock::StartAnotherJob => (
                    call_id.clone(),
                    "shell",
                    serde_json::json!({ "command": CHAINED_JOB, "background": true }),
                ),
            };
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
                    // Every plain answer is its own text: a row tells one
                    // turn's reply from another's.
                    delta: format!("reply-{index}"),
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

/// One event of a member's own session event channel.
struct SeenEvent {
    at: Duration,
    name: String,
    /// The job id of a `background_job_completed` event.
    job: Option<String>,
}

/// Keeps every event of `stream` with the time it arrived, and the moment
/// the channel ends.
fn collect_events(
    mut stream: meerkat_core::comms::EventStream,
    sink: Arc<Mutex<Vec<SeenEvent>>>,
    started: Instant,
) {
    tokio::spawn(async move {
        while let Some(envelope) = stream.next().await {
            let job = match &envelope.payload {
                AgentEvent::BackgroundJobCompleted { job_id, .. } => Some(job_id.clone()),
                _ => None,
            };
            sink.lock().expect("events").push(SeenEvent {
                at: started.elapsed(),
                name: meerkat_core::agent_event_type(&envelope.payload).to_string(),
                job,
            });
        }
        sink.lock().expect("events").push(SeenEvent {
            at: started.elapsed(),
            name: CHANNEL_ENDED.to_string(),
            job: None,
        });
    });
}

fn mob_definition(mob_id: &str) -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        ProfileName::from("worker"),
        ProfileBinding::Inline(Box::new(Profile {
            model_fallback: None,
            model: "gpt-5.4".to_string(),
            provider: None,
            self_hosted_server_id: None,
            auth_binding: None,
            image_generation_provider: None,
            auto_compact_threshold: None,
            resume_overrides: Vec::new(),
            skills: vec![],
            tools: ToolConfig {
                shell: true,
                comms: true,
                ..Default::default()
            },
            peer_description: "Runs background shell jobs".to_string(),
            external_addressable: true,
            backend: None,
            runtime_mode: MobRuntimeMode::TurnDriven,
            max_inline_peer_notifications: None,
            output_schema: None,
            provider_params: None,
            durable: false,
        })),
    );
    let mut definition = MobDefinition::explicit(MobId::from(mob_id.to_string()));
    definition.profiles = profiles;
    definition
}

/// The mob, the service and runtime its members run on, and the job store.
struct Host {
    row: &'static str,
    started: Instant,
    temp: tempfile::TempDir,
    adapter: Arc<MeerkatMachine>,
    service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
    jobs: meerkat::DetachedJobService,
    handle: MobHandle,
    stand_in: Arc<StandIn>,
}

/// One member of the row's mob, its session event channel read from before
/// its first turn.
struct Member<'h> {
    host: &'h Host,
    tag: &'static str,
    identity: AgentIdentity,
    session_id: SessionId,
    events: Arc<Mutex<Vec<SeenEvent>>>,
}

impl Host {
    async fn open(row: &'static str) -> Self {
        let started = Instant::now();
        println!(
            "OBS {row} row started at {} (UTC wall clock); every later time is milliseconds from here",
            chrono::Utc::now().to_rfc3339()
        );
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().to_path_buf();
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            &root,
            REALM,
            Some(meerkat_store::RealmBackend::Sqlite),
            Some(meerkat_store::RealmOrigin::Explicit),
        )
        .await
        .expect("open realm persistence");
        let jobs = meerkat::DetachedJobService::new(persistence.job_store());
        let project = root.join("project");
        std::fs::create_dir_all(&project).expect("project dir");
        let stand_in = Arc::new(StandIn::new());
        let factory = AgentFactory::new(root.join("sessions"))
            .runtime_root(root.join("realm"))
            .project_root(&project)
            .builtins(true)
            .shell(true)
            .comms(true);
        let mut config = Config::default();
        config.shell.program = "sh".to_string();
        config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
        let mut builder = FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(stand_in.clone());
        let (service, adapter) =
            meerkat::surface::build_runtime_backed_service(builder, 8, persistence)
                .expect("compose the runtime-backed service");
        let service = Arc::new(service);
        let mob_id = format!("job-end-mob-{}", meerkat_core::time_compat::new_uuid_v7());
        let storage = MobStorage::persistent(root.join("mob.db")).expect("persistent mob storage");
        let handle = MobBuilder::new(mob_definition(&mob_id), storage)
            .with_session_service(Arc::clone(&service) as Arc<dyn meerkat_mob::MobSessionService>)
            .with_default_llm_client(Arc::clone(&stand_in) as Arc<dyn LlmClient>)
            .create()
            .await
            .expect("create the mob");
        println!(
            "OBS {row} mob {mob_id} created at +{} ms",
            started.elapsed().as_millis()
        );
        Self {
            row,
            started,
            temp,
            adapter,
            service,
            jobs,
            handle,
            stand_in,
        }
    }

    fn now(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    /// Spawns one worker and reads its session event channel.
    async fn member(&self, tag: &'static str, name: &str) -> Member<'_> {
        let row = self.row;
        let identity = AgentIdentity::from(format!(
            "{name}-{}",
            meerkat_core::time_compat::new_uuid_v7().simple()
        ));
        self.handle
            .spawn_spec(SpawnMemberSpec::new("worker", identity.clone()))
            .await
            .expect("spawn the worker");
        let session_id = self
            .handle
            .resolve_bridge_session_id(&identity)
            .await
            .expect("the member's session id");
        let events: Arc<Mutex<Vec<SeenEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let stream = self
            .service
            .subscribe_session_events(&session_id)
            .await
            .expect("open the member's session event channel");
        collect_events(stream, Arc::clone(&events), self.started);
        println!(
            "OBS {row} member {identity} ({tag}) spawned at +{} ms on session {session_id}; its event channel is read; model requests so far {}",
            self.now(),
            self.stand_in.calls()
        );
        Member {
            host: self,
            tag,
            identity,
            session_id,
            events,
        }
    }

    /// The job's durable record, read from the job store, as one line.
    async fn durable(&self, job_id: &str) -> String {
        let found = self
            .jobs
            .get(&meerkat::JobId::new(job_id).expect("job id"))
            .await
            .expect("read the job record");
        match found {
            None => "NO RECORD".to_string(),
            Some(snapshot) => format!(
                "phase={:?} terminal_result={:?} attempts={}",
                snapshot.phase, snapshot.terminal_result, snapshot.attempt_count
            ),
        }
    }

    /// The member's durable transcript, by the read the fork re-link reads a
    /// child's reply from (the committed session, a provisional tail
    /// tolerated).
    async fn durable_transcript(&self, session_id: &SessionId) -> meerkat::Session {
        meerkat_mob::MobSessionService::load_persisted_session_tolerating_tail(
            &*self.service,
            session_id,
        )
        .await
        .expect("read the durable transcript")
        .expect("the store holds the session")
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

    async fn shutdown(&self) {
        let row = self.row;
        let outcome = tokio::time::timeout(TURN_BOUND, self.handle.shutdown()).await;
        println!("OBS {row} mob shutdown at +{} ms: {outcome:?}", self.now());
    }
}

impl Member<'_> {
    /// One turn the row asks the member for through the mob, within
    /// `TURN_BOUND`; the outcome as text. The prompt carries the member's tag.
    async fn prompt(&self, text: &str) -> String {
        let row = self.host.row;
        let asked = self.host.now();
        let prompt = format!("{} {text}", self.tag);
        let outcome = match tokio::time::timeout(TURN_BOUND, async {
            let member = self
                .host
                .handle
                .member(&self.identity)
                .await
                .map_err(|error| format!("no member handle: {error:?}"))?;
            let turn = member
                .start_turn(
                    prompt.clone(),
                    HandlingMode::Queue,
                    MemberTurnOptions::default(),
                    None,
                )
                .await
                .map_err(|error| format!("REFUSED at admission: {error:?}"))?;
            turn.wait()
                .await
                .map(|_| "completed".to_string())
                .map_err(|error| format!("turn error: {error:?}"))
        })
        .await
        {
            Ok(Ok(outcome) | Err(outcome)) => outcome,
            Err(_) => "timed out".to_string(),
        };
        println!(
            "OBS {row} {} prompt {prompt:?}: asked at +{asked} ms, returned at +{} ms: {outcome}; model requests so far {}",
            self.tag,
            self.host.now(),
            self.host.stand_in.calls()
        );
        outcome
    }

    /// The member starts one background job by its own `shell` call in a
    /// turn the row asks for; the job's id from the call's answer as the
    /// model was sent it.
    async fn start_job(&self, call_id: &str, command: &str) -> String {
        let row = self.host.row;
        self.host.stand_in.push(
            self.tag,
            call_id,
            "shell",
            serde_json::json!({ "command": command, "background": true }),
        );
        let outcome = self.prompt("start the job, then wait for it").await;
        assert_eq!(outcome, "completed", "the start turn did not complete");
        let answer = self
            .host
            .stand_in
            .answer(call_id)
            .expect("the start call was not answered");
        let job_id = job_id_in(&answer).expect("the start call's answer names no job id");
        println!(
            "OBS {row} {}'s own shell call {call_id} started {job_id}: {}",
            self.tag,
            clip(&answer)
        );
        job_id
    }

    /// Whether the member's session runs a turn now, by the service's read.
    async fn is_active(&self) -> Option<bool> {
        self.host
            .service
            .read(&self.session_id)
            .await
            .ok()
            .map(|view| view.state.is_active)
    }

    /// Whether the runtime holds a registration for the member's session.
    async fn registered(&self) -> bool {
        self.host
            .adapter
            .ops_lifecycle_registry(&self.session_id)
            .await
            .is_some()
    }

    /// The member's status in the mob's member list, as one line.
    async fn roster_line(&self) -> String {
        self.host
            .handle
            .list_members()
            .await
            .into_iter()
            .find(|entry| entry.agent_identity == self.identity)
            .map_or_else(
                || "NOT IN THE MEMBER LIST".to_string(),
                |entry| format!("status={:?} error={:?}", entry.status, entry.error),
            )
    }

    /// How many events named `name` arrived at or after `from_ms`.
    fn events_named(&self, name: &str, from_ms: u128) -> usize {
        self.events
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.name == name && event.at.as_millis() >= from_ms)
            .count()
    }

    /// How many events of this member's channel name `job_id`.
    fn job_events(&self, job_id: &str) -> usize {
        self.events
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.job.as_deref() == Some(job_id))
            .count()
    }

    fn print_events(&self, from_ms: u128) {
        let row = self.host.row;
        let events = self.events.lock().expect("events");
        let line: Vec<String> = events
            .iter()
            .filter(|event| event.at.as_millis() >= from_ms)
            .map(|event| format!("+{} {}", event.at.as_millis(), event.name))
            .collect();
        println!(
            "OBS {row} {} session {} events from +{from_ms} ms: {}",
            self.tag,
            self.session_id,
            line.join(", ")
        );
    }
}

/// A job that waits for `release` to exist, then prints `token`.
fn held_job(release: &Path, token: &str) -> String {
    format!(
        "while [ ! -f '{}' ]; do sleep 0.05; done; printf {token}",
        release.display()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_members_own_job_end_starts_one_run_for_that_member_and_none_for_another() {
    let host = Host::open("M1").await;
    let row = host.row;
    let a = host.member(TAG_A, "member-a").await;
    let b = host.member(TAG_B, "member-b").await;
    // B takes one turn first: it is a live, idle member with a registration
    // of its own on the same runtime when A's job ends.
    assert_eq!(b.prompt("say ok").await, "completed");
    let release = host.temp.path().join("RELEASE");
    let job_id = a
        .start_job("m1_start", &held_job(&release, "m1-result-token"))
        .await;

    // Both idle, by reads that are not the stand-in's: both turns returned,
    // the service says neither session runs a turn, and for a window with
    // the job still held nothing asks the model anything.
    let requests_idle = host.stand_in.calls();
    let (active_a, active_b) = (a.is_active().await, b.is_active().await);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let requests_while_held = host.stand_in.calls() - requests_idle;
    println!(
        "OBS {row} before the release: is_active A={active_a:?} B={active_b:?}; model requests in 1 s with the job held: {requests_while_held}; A registered {}, B registered {}; A roster {}; the job's durable record: {}",
        a.registered().await,
        b.registered().await,
        a.roster_line().await,
        host.durable(&job_id).await
    );
    assert_eq!(active_a, Some(false), "member A was not idle");
    assert_eq!(active_b, Some(false), "member B was not idle");
    assert_eq!(requests_while_held, 0, "an idle member asked the model");

    // The job's own end is the only thing that happens from here on.
    let released_at = host.now();
    std::fs::write(&release, b"go").expect("release the job");
    let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
    tokio::time::sleep(QUIET_WINDOW).await;
    a.print_events(released_at);
    b.print_events(released_at);

    let new_requests = host.stand_in.calls() - requests_idle;
    let of_a = host.stand_in.requests_of(TAG_A, requests_idle);
    let of_b = host.stand_in.requests_of(TAG_B, requests_idle);
    let runs_a = a.events_named("run_started", released_at);
    let runs_a_completed = a.events_named("run_completed", released_at);
    let runs_b = b.events_named("run_started", released_at);
    let first = host.stand_in.request(requests_idle).unwrap_or_default();
    let blocks = job_blocks(new_part(&first));
    let acted = host.stand_in.acted();
    println!(
        "OBS {row} after the release (+{released_at} ms): woke={woke}; new model requests {new_requests} (A's {of_a:?}, B's {of_b:?}); runs started for A {runs_a} (completed {runs_a_completed}), for B {runs_b}; events naming the job on A's channel {}, on B's {}",
        a.job_events(&job_id),
        b.job_events(&job_id)
    );
    println!("OBS {row} job blocks in the new part of the first new request: {blocks:?}");
    println!(
        "OBS {row} user messages in that request: {:?}; in its new part: {:?}",
        user_texts(&first),
        user_texts(new_part(&first))
    );
    println!("OBS {row} the stand-in's acts: {acted:?}");

    assert!(woke, "the member's job end started no model request");
    assert_eq!(runs_a, 1, "the end did not start exactly one run for A");
    assert_eq!(runs_a_completed, 1, "A's new run did not complete");
    assert_eq!(runs_b, 0, "member A's job started a run for member B");
    assert_eq!(
        b.job_events(&job_id),
        0,
        "member A's job was noticed on member B's channel"
    );
    assert!(
        of_b.is_empty(),
        "a model request of member B followed member A's job end"
    );
    assert_eq!(
        of_a.len(),
        new_requests,
        "a new request belongs to neither member's transcript"
    );
    assert!(
        belongs_to(&first, TAG_A) && !belongs_to(&first, TAG_B),
        "the new run's first request is not member A's transcript"
    );
    let record: Vec<&JobBlock> = blocks.iter().filter(|block| block.persisted).collect();
    assert_eq!(
        record.len(),
        1,
        "the new run's first request does not hold exactly one durable job record"
    );
    assert_eq!(
        record[0].job_id, job_id,
        "the record names another job than the start answer"
    );
    assert_eq!(record[0].status, JobEndStatus::Completed);
    assert!(
        record[0]
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("m1-result-token")),
        "the record does not carry the job's result"
    );
    assert!(
        user_texts(new_part(&first)).is_empty(),
        "a user message is newer than member A's last answer"
    );
    assert_eq!(acted.len(), 1, "the stand-in did not act exactly once");
    assert_eq!(acted[0].request, requests_idle);
    assert_eq!(acted[0].block.job_id, job_id);
    let status_answer = host
        .stand_in
        .answer(&acted[0].call_id)
        .expect("the call built from the block was not answered");
    println!(
        "OBS {row} the answer to the call built from the block: {}",
        clip(&status_answer)
    );
    assert!(
        status_answer.contains("m1-result-token"),
        "member A's next action did not reach the job's result"
    );
    assert_eq!(
        new_requests, 2,
        "the new run made other requests than the block's and the call's answer"
    );

    // A's registration still serves: a prompt through the mob completes, and
    // a second job A starts in this same life wakes A again.
    let registered_after_wake = a.registered().await;
    println!(
        "OBS {row} after the wake: A registered {registered_after_wake}; A roster {}; B registered {}",
        a.roster_line().await,
        b.registered().await
    );
    assert!(
        registered_after_wake,
        "member A lost its registration to its own job end's run"
    );
    let prompt_from = host.now();
    assert_eq!(
        a.prompt("anything else?").await,
        "completed",
        "member A's registration did not serve a following prompt"
    );
    let second = a
        .start_job("m1_second", "sleep 0.4; printf m1-second-token")
        .await;
    let requests_second = host.stand_in.calls();
    let woke_again = host.request_after(requests_second, JOB_END_BOUND).await;
    tokio::time::sleep(QUIET_WINDOW).await;
    a.print_events(prompt_from);
    b.print_events(prompt_from);
    let first_second = host.stand_in.request(requests_second).unwrap_or_default();
    let record_second: Vec<JobBlock> = job_blocks(new_part(&first_second))
        .into_iter()
        .filter(|block| block.persisted)
        .collect();
    let runs_a_later = a.events_named("run_started", prompt_from);
    let runs_b_later = b.events_named("run_started", prompt_from);
    println!(
        "OBS {row} the second job {second}: its end woke A again: {woke_again}; runs started since the following prompt for A {runs_a_later}, for B {runs_b_later}; the durable record in the new run's first request: {record_second:?}; A registered {}",
        a.registered().await
    );
    assert!(woke_again, "member A's second job end started no run");
    assert_eq!(
        runs_a_later, 3,
        "the following prompt, the second start turn and one run for the second job's end"
    );
    assert_eq!(runs_b_later, 0, "member B got a run");
    assert_eq!(record_second.len(), 1);
    assert_eq!(record_second[0].job_id, second);
    assert!(
        host.stand_in.requests_of(TAG_B, requests_idle).is_empty(),
        "a model request of member B followed one of member A's job ends"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_members_chain_of_job_end_runs_stops_at_eight_until_a_prompt_is_admitted() {
    let host = Host::open("M2").await;
    let row = host.row;
    let a = host.member(TAG_A, "member-a").await;
    let b = host.member(TAG_B, "member-b").await;
    assert_eq!(b.prompt("say ok").await, "completed");
    let requests_b = host.stand_in.calls();
    // Every wake starts another job: a member that never stops by itself.
    *host.stand_in.on_job_block.lock().expect("on job block") = OnJobBlock::StartAnotherJob;
    let from = host.now();
    a.start_job("m2_start", CHAINED_JOB).await;

    // The chain runs until an end starts no run: watch until the count of
    // A's runs has not moved for the quiet window.
    let mut runs = a.events_named("run_started", from);
    let mut quiet_since = Instant::now();
    let deadline = Instant::now() + Duration::from_mins(1);
    while quiet_since.elapsed() < QUIET_WINDOW && Instant::now() < deadline {
        tokio::time::sleep(SAMPLE).await;
        let now = a.events_named("run_started", from);
        if now != runs {
            runs = now;
            quiet_since = Instant::now();
        }
    }
    let chained = host.stand_in.acted().len();
    let registered = a.registered().await;
    let active = a.is_active().await;
    a.print_events(from);
    println!(
        "OBS {row} the chain stopped at +{} ms: runs started for A {runs} (the start turn and {} for job ends); jobs the stand-in started from a job block {chained}; after the ninth end A registered {registered}, is_active {active:?}, roster {}; runs started for B {}; B's model requests since its own turn {:?}",
        host.now(),
        runs - 1,
        a.roster_line().await,
        b.events_named("run_started", from),
        host.stand_in.requests_of(TAG_B, requests_b)
    );

    assert_eq!(
        runs, 9,
        "the start turn and exactly eight runs for job ends, then none"
    );
    assert_eq!(chained, 8, "each of the eight runs started one more job");
    assert_eq!(
        b.events_named("run_started", from),
        0,
        "member A's chain started a run for member B"
    );
    assert!(
        host.stand_in.requests_of(TAG_B, requests_b).is_empty(),
        "member A's chain asked the model for member B"
    );
    // The ninth end was taken as the notice-only wake every other job end
    // is. The mob's composition owns the member's registration: it stays.
    assert!(
        registered,
        "the ninth end's notice-only wake retired the member's registration"
    );

    // A prompt through the mob: the chain may start again. The stand-in now
    // only reads a job's status, so the row ends.
    *host.stand_in.on_job_block.lock().expect("on job block") = OnJobBlock::ReadStatus;
    let prompt_from = host.now();
    let job_after_prompt = a
        .start_job("m2_again", "sleep 0.4; printf after-the-prompt")
        .await;
    let requests_after_prompt = host.stand_in.calls();
    let woke_again = host
        .request_after(requests_after_prompt, JOB_END_BOUND)
        .await;
    tokio::time::sleep(QUIET_WINDOW).await;
    a.print_events(prompt_from);
    let runs_after_prompt = a.events_named("run_started", prompt_from);
    let first_after = host
        .stand_in
        .request(requests_after_prompt)
        .unwrap_or_default();
    let record_after: Vec<JobBlock> = job_blocks(new_part(&first_after))
        .into_iter()
        .filter(|block| block.persisted)
        .collect();
    println!(
        "OBS {row} after the prompt: job {job_after_prompt}; its end woke A: {woke_again}; runs started for A since the prompt {runs_after_prompt}; the durable record in the new run's first request: {record_after:?}; A registered {}",
        a.registered().await
    );
    assert!(
        woke_again,
        "after an admitted prompt a member's job end did not start a run again"
    );
    assert_eq!(
        runs_after_prompt, 2,
        "the prompt's turn and one run for the job it started"
    );
    assert_eq!(record_after.len(), 1);
    assert_eq!(record_after[0].job_id, job_after_prompt);
    assert_eq!(b.events_named("run_started", from), 0, "member B got a run");
    host.shutdown().await;
}

// ---------------------------------------------------------------------------
// The helper result cut and a helper's own shell job
// ---------------------------------------------------------------------------
//
// A fork child's (a helper's) result is cut from its durable transcript by
// `ForkJobRecord::durable_terminal_result` where its record holds no turn
// delivery identity: the child's own exchange after the fork prefix, up to
// the first durable completion record admitted after the child had replied.
// Until now only a fork or a council produced such a record; a helper's own
// shell background job now produces one too when it ends and wakes the
// helper. These rows read the cut on transcripts the product writes for a
// member that plays the helper: its transcript before its job turn is the
// fork prefix, and the turn that starts the background job is its job turn.

/// One entry per message of a transcript: what it is, and what a row tells
/// it by.
fn shape(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .map(|message| match message {
            Message::System(_) => "system".to_string(),
            Message::User(user) => format!(
                "user({})",
                clip(&meerkat_core::types::text_content(&user.content))
            ),
            Message::BlockAssistant(reply) => {
                let calls: Vec<&str> = reply.tool_calls().map(|call| call.name).collect();
                if calls.is_empty() {
                    format!("assistant({})", reply.text_blocks().collect::<String>())
                } else {
                    format!("assistant(calls {calls:?})")
                }
            }
            Message::ToolResults { results, .. } => format!("tool_results({})", results.len()),
            Message::SystemNotice(notice) => match notice.persisted_background_job_id() {
                Some(job_id) => format!("job_record({job_id})"),
                None => format!("notice({:?})", notice.kind),
            },
        })
        .collect()
}

/// The texts of the assistant messages that request no tool, in order.
fn replies(messages: &[Message]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::BlockAssistant(reply) if !reply.has_tool_calls() => {
                Some(reply.text_blocks().collect::<String>())
            }
            _ => None,
        })
        .collect()
}

/// Where the durable completion record of `job_id` sits in `messages`.
fn record_at(messages: &[Message], job_id: &str) -> Option<usize> {
    messages.iter().position(|message| {
        matches!(message, Message::SystemNotice(notice)
            if notice.persisted_background_job_id() == Some(job_id))
    })
}

/// The fork job record of a helper forked with `prefix` messages, without a
/// turn delivery identity: the record whose result is read from the
/// transcript.
fn helper_job(owner: &SessionId, prefix: usize) -> ForkJobRecord {
    ForkJobRecord {
        job_id: "helper-job".to_string(),
        owner_session_id: owner.clone(),
        started_at_ms: 0,
        max_run_ms: None,
        prefix_message_count: prefix,
        result_label: "fork_off_result".to_string(),
        max_text_bytes: 4096,
        turn_delivery: None,
        retained_work: None,
    }
}

/// The helper's result as the cut reads it from `session`.
fn helper_result(job: &ForkJobRecord, session: &meerkat::Session) -> Option<String> {
    job.durable_terminal_result(session)
        .expect("the reply fits its bounds")
        .map(|result| result.text().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_helper_replies_and_its_own_shell_job_ends_later_the_result_is_its_reply() {
    let host = Host::open("H1").await;
    let row = host.row;
    let helper = host.member(TAG_A, "helper").await;
    // What the helper was forked with: its transcript up to here.
    assert_eq!(helper.prompt("the forker's context").await, "completed");
    let prefix = host
        .durable_transcript(&helper.session_id)
        .await
        .messages()
        .len();
    let job = helper_job(&helper.session_id, prefix);

    // The helper's job turn: it starts a background job with its own shell
    // call and replies. The job still runs.
    let release = host.temp.path().join("RELEASE");
    let job_id = helper
        .start_job("h1_start", &held_job(&release, "h1-result-token"))
        .await;
    let replied = host.durable_transcript(&helper.session_id).await;
    let reply = replies(&replied.messages()[prefix..]).last().cloned();
    let result_before_the_end = helper_result(&job, &replied);
    println!(
        "OBS {row} the fork prefix holds {prefix} messages; the helper's own exchange after its reply: {:?}; its reply {reply:?}; the cut reads {result_before_the_end:?}",
        shape(&replied.messages()[prefix..])
    );

    // The job ends later: the helper is woken into a turn of its own.
    let requests_idle = host.stand_in.calls();
    let released_at = host.now();
    std::fs::write(&release, b"go").expect("release the job");
    let woke = host.request_after(requests_idle, JOB_END_BOUND).await;
    tokio::time::sleep(QUIET_WINDOW).await;
    let after = host.durable_transcript(&helper.session_id).await;
    let own = &after.messages()[prefix..];
    let record = record_at(own, &job_id);
    let reply_at = own.iter().position(|message| {
        matches!(message, Message::BlockAssistant(answer)
            if Some(answer.text_blocks().collect::<String>()) == reply)
    });
    let woken_reply = replies(own).last().cloned();
    let result_after_the_end = helper_result(&job, &after);
    let runs = helper.events_named("run_started", released_at);
    println!(
        "OBS {row} after the release (+{released_at} ms): woke={woke}; runs started {runs}; the helper's own exchange: {:?}",
        shape(own)
    );
    println!(
        "OBS {row} the reply sits at {reply_at:?}, the job's durable record at {record:?}; the woken turn's reply {woken_reply:?}; the cut reads {result_after_the_end:?}"
    );

    assert!(reply.is_some(), "the helper's job turn left no reply");
    assert_eq!(
        result_before_the_end, reply,
        "before the job's end the cut did not read the helper's reply"
    );
    assert!(woke, "the helper's job end started no model request");
    assert_eq!(runs, 1, "the end did not start exactly one run");
    assert!(
        matches!((reply_at, record), (Some(reply_at), Some(record)) if record > reply_at),
        "the job's durable record does not follow the helper's reply in its transcript: the row shows nothing"
    );
    assert_ne!(
        woken_reply, reply,
        "the woken turn left no reply of its own: the row shows nothing"
    );
    assert_eq!(
        result_after_the_end, reply,
        "the helper's result moved when its own job ended: the woken turn is a later turn"
    );
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_helpers_own_shell_job_ends_before_it_replies_the_reply_after_it_is_the_result() {
    let host = Host::open("H2").await;
    let row = host.row;
    let helper = host.member(TAG_A, "helper").await;
    assert_eq!(helper.prompt("the forker's context").await, "completed");
    let prefix = host
        .durable_transcript(&helper.session_id)
        .await
        .messages()
        .len();
    let job = helper_job(&helper.session_id, prefix);

    // The helper's job turn: it starts a short background job, then runs a
    // foreground command that outlasts it, so the job ends while the helper
    // still works, and then it replies.
    host.stand_in.push(
        TAG_A,
        "h2_start",
        "shell",
        serde_json::json!({ "command": "printf h2-result-token", "background": true }),
    );
    host.stand_in.push(
        TAG_A,
        "h2_busy",
        "shell",
        serde_json::json!({ "command": "sleep 2" }),
    );
    let from = host.now();
    let first_request = host.stand_in.calls();
    let outcome = helper
        .prompt("start the job, keep working, then answer")
        .await;
    let job_id = host
        .stand_in
        .answer("h2_start")
        .as_deref()
        .and_then(job_id_in)
        .expect("the start call's answer names no job id");
    let requests_after_turn = host.stand_in.calls();
    tokio::time::sleep(QUIET_WINDOW).await;
    let unasked = host.stand_in.calls() - requests_after_turn;
    // The requests of the job turn whose new part named the job.
    let told: Vec<(usize, Vec<JobBlock>)> = (first_request..requests_after_turn)
        .filter_map(|index| {
            let messages = host.stand_in.request(index)?;
            let blocks: Vec<JobBlock> = job_blocks(new_part(&messages))
                .into_iter()
                .filter(|block| block.job_id == job_id)
                .collect();
            (!blocks.is_empty()).then_some((index, blocks))
        })
        .collect();
    let after = host.durable_transcript(&helper.session_id).await;
    let own = &after.messages()[prefix..];
    let reply = replies(own).last().cloned();
    let record = record_at(own, &job_id);
    let result = helper_result(&job, &after);
    let runs = helper.events_named("run_started", from);
    println!(
        "OBS {row} the job turn {outcome}; job {job_id}: {}; requests of the turn ({first_request}..{requests_after_turn}) whose new part named the job: {told:?}; runs started {runs}; model requests after the turn {unasked}",
        host.durable(&job_id).await
    );
    println!(
        "OBS {row} the helper's own exchange: {:?}; the job's durable record at {record:?}; its reply {reply:?}; the cut reads {result:?}",
        shape(own)
    );

    assert_eq!(outcome, "completed");
    assert_eq!(
        told.len(),
        1,
        "the job's end was not told once within the helper's job turn: the row shows nothing"
    );
    assert_eq!(runs, 1, "the job's end started a second run");
    assert_eq!(unasked, 0, "the job's end asked the model after the turn");
    assert!(reply.is_some(), "the helper's job turn left no reply");
    assert_eq!(
        result, reply,
        "the helper's result is not the reply it gave after its own job ended"
    );
    host.shutdown().await;
}

/// The cut over a durable record with the shape of a shell job's (its
/// display name is the operation's, not `fork_off`), at each place it can
/// stand in a helper's own exchange.
#[test]
fn a_shell_job_record_is_context_before_the_helpers_reply_and_a_later_turn_after_it() {
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, StopReason, SystemNoticeMessage, ToolResult,
        UserMessage,
    };

    let text = |text: &str| {
        Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::Text {
                text: text.to_string(),
                meta: None,
            }],
            StopReason::EndTurn,
        ))
    };
    let call = |id: &str, name: &str| {
        Message::BlockAssistant(BlockAssistantMessage::new(
            vec![AssistantBlock::ToolUse {
                id: id.to_string(),
                name: name.to_string(),
                args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
                meta: None,
            }],
            StopReason::ToolUse,
        ))
    };
    let answer = |id: &str| {
        Message::tool_results(vec![ToolResult::new(
            id.to_string(),
            "answered".to_string(),
            false,
        )])
    };
    let shell_record = || {
        Message::SystemNotice(SystemNoticeMessage::persisted_background_job(
            "shell background job job_1",
            "job_1",
            JobEndStatus::Completed,
            "the job's output".to_string(),
        ))
    };
    let prefix = [
        Message::User(UserMessage::text("forker context")),
        text("forker reply"),
    ];
    let job = helper_job(&SessionId::new(), prefix.len());
    let result_of = |own_exchange: Vec<Message>| {
        let mut session = meerkat::Session::new();
        for message in prefix.iter().cloned().chain(own_exchange) {
            session.push(message);
        }
        helper_result(&job, &session)
    };
    let task = || Message::User(UserMessage::text("the job"));
    let start = || vec![call("start", "shell"), answer("start")];

    // The helper replied, and its own job ended later: the record, with or
    // without the woken turn that reacted to it, is not part of the result.
    let mut replied_then_ended = vec![task()];
    replied_then_ended.extend(start());
    replied_then_ended.extend([text("R1"), shell_record()]);
    assert_eq!(result_of(replied_then_ended.clone()).as_deref(), Some("R1"));
    replied_then_ended.extend([
        call("status", "shell_job_status"),
        answer("status"),
        text("R2"),
    ]);
    assert_eq!(result_of(replied_then_ended).as_deref(), Some("R1"));

    // The helper's own job ended before it replied (the record stands
    // between its tool calls): the record is context, and the reply after it
    // is the result; with no reply yet there is no result.
    let mut ended_then_replied = vec![task()];
    ended_then_replied.extend(start());
    ended_then_replied.push(shell_record());
    assert_eq!(result_of(ended_then_replied.clone()), None);
    ended_then_replied.push(text("R1"));
    assert_eq!(result_of(ended_then_replied).as_deref(), Some("R1"));
}
