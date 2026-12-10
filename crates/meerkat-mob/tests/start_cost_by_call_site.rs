//! Start-cost measurement harness (a measuring tool, not a gate).
//!
//! It performs the start paths of a host in separate processes so that a
//! driver can time each one and count its sync calls by call site: opening a
//! realm (the first open creates it), creating a mob, seating a member,
//! seeding a member's transcript to a chosen size, and restoring the mob with
//! the first turns after the restore.
//!
//! The one test here does nothing unless `MEERKAT_START_COST_ROOT` names a
//! state root; `MEERKAT_START_COST_PHASE` names the phase (`realm-open`,
//! `realm-open-loop`, `service`, `mob-create`, `seat`, `seed`, `restore`).
//! Every phase prints
//! `MARK <phase> <name> <epoch-microseconds> <microseconds-since-phase-begin>`
//! lines on stderr at its window boundaries, so that a recording of the same
//! process (its sync calls, its CPU samples) can be cut into the same
//! windows, and before each a `COUNTERS` line with the session layer's own
//! cost counters (digest bytes by site, encode bytes, whole-document
//! decodes).
//!
//! Knobs: `MEERKAT_START_COST_TURNS` (seed turns),
//! `MEERKAT_START_COST_SEED_MARK_EVERY` (a mark every so many seed turns),
//! `MEERKAT_START_COST_TOOL_ROUNDS`, `MEERKAT_START_COST_FILLER_BYTES` (text
//! carried by every scripted assistant block), `MEERKAT_START_COST_SEATS`
//! (members seated by the seat phase), `MEERKAT_START_COST_RESTORE_POLICY`
//! (`eager`, the default here, `on-demand` or `on-demand-verified`),
//! `MEERKAT_START_COST_LOOPS` (opens of the loop phase) and
//! `MEERKAT_START_COST_KEEP_OPEN=1` (the harness holds one connection per
//! database file open for the phase, to measure what a kept connection
//! changes).
//!
//! A state root that was copied is not the same files: the event log's
//! durable head binds to the log's file identity, so the first restore of a
//! copy reads the log one more time than a restart does. Restore in place to
//! measure a restart.

#![cfg(any(target_os = "linux", target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use meerkat::{AgentFactory, Config, FactoryAgentBuilder, PersistentSessionService};
use meerkat_core::types::HandlingMode;
use meerkat_mob::{
    AgentIdentity, MemberRestorePolicy, MemberTurnOptions, MobBuilder, MobDefinition, MobHandle,
    MobId, MobMemberStatus, MobRuntimeMode, MobStorage, Profile, ProfileBinding, ProfileName,
    SpawnMemberSpec, ToolConfig,
};

const ROOT_ENV: &str = "MEERKAT_START_COST_ROOT";
const PHASE_ENV: &str = "MEERKAT_START_COST_PHASE";
const REALM: &str = "start-cost";

/// Far above every fixture: the measured transcripts are append-only.
const NO_COMPACTION_THRESHOLD: u64 = 500_000_000;

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// Window boundaries of one phase, printed as they are passed.
struct Marks {
    phase: String,
    begin: Instant,
}

impl Marks {
    fn begin(phase: &str) -> Self {
        let marks = Self {
            phase: phase.to_string(),
            begin: Instant::now(),
        };
        marks.mark("phase-begin");
        marks
    }

    fn mark(&self, name: &str) {
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after the epoch")
            .as_micros();
        // The process-wide cost counters of the session layer, so that the
        // digest, encode and decode work of a window can be read off two
        // consecutive lines.
        let sites = meerkat_core::digest_site_bytes();
        let by_site = meerkat_core::DIGEST_SITE_LABELS
            .iter()
            .zip(sites.iter())
            .map(|(label, bytes)| format!("{label}={bytes}"))
            .collect::<Vec<_>>()
            .join(",");
        eprintln!(
            "COUNTERS {} {name} digest_bytes={} encode_bytes={} whole_blob_decodes={} whole_blob_decode_bytes={} graph_validations={} sites:{by_site}",
            self.phase,
            meerkat_core::global_session_content_digest_bytes(),
            meerkat_core::global_session_encode_bytes(),
            meerkat_core::global_whole_blob_decodes(),
            meerkat_core::global_whole_blob_decode_bytes(),
            meerkat_core::global_transcript_graph_validations(),
        );
        eprintln!(
            "MARK {} {name} {epoch} {}",
            self.phase,
            self.begin.elapsed().as_micros()
        );
    }
}

/// Scripted provider: every turn performs `tool_rounds` rounds of one `peers`
/// call with a text block of `filler_bytes`, then ends with a text of the
/// same size. The text holds quotes and line ends, as stored transcripts do.
#[derive(Clone)]
struct ScriptedClient {
    requests: Arc<AtomicUsize>,
    tool_rounds: Arc<AtomicUsize>,
    filler_bytes: usize,
}

impl ScriptedClient {
    fn new(tool_rounds: usize, filler_bytes: usize) -> Self {
        Self {
            requests: Arc::new(AtomicUsize::new(0)),
            tool_rounds: Arc::new(AtomicUsize::new(tool_rounds)),
            filler_bytes,
        }
    }

    /// Later turns answer directly, so a measured turn appends two messages.
    fn stop_tool_rounds(&self) {
        self.tool_rounds.store(0, Ordering::SeqCst);
    }
}

fn tool_rounds_in_current_turn(messages: &[meerkat_core::Message]) -> usize {
    messages
        .iter()
        .rev()
        .take_while(|message| !matches!(message, meerkat_core::Message::User(_)))
        .filter(|message| matches!(message, meerkat_core::Message::ToolResults { .. }))
        .count()
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for ScriptedClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        let request_index = self.requests.fetch_add(1, Ordering::SeqCst);
        let round = tool_rounds_in_current_turn(&request.messages);
        let filler = format!("round {round} of request {request_index} said \"noted\";\n")
            .repeat(self.filler_bytes / 32 + 1)
            .chars()
            .take(self.filler_bytes)
            .collect::<String>();
        let mut events = vec![meerkat_client::LlmEvent::TextDelta {
            delta: filler,
            meta: None,
        }];
        let stop_reason =
            if round < self.tool_rounds.load(Ordering::SeqCst) && !request.tools.is_empty() {
                events.push(meerkat_client::LlmEvent::ToolCallComplete {
                    id: format!("call-{request_index}"),
                    name: "peers".to_string(),
                    args: serde_json::json!({}),
                    meta: None,
                });
                meerkat_core::StopReason::ToolUse
            } else {
                meerkat_core::StopReason::EndTurn
            };
        events.push(meerkat_client::LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::OpenAI,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        });
        events.push(meerkat_client::LlmEvent::Done {
            outcome: meerkat_client::LlmDoneOutcome::success(stop_reason),
        });
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

fn mob_definition(mob_id: &str) -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        ProfileName::from("worker"),
        ProfileBinding::Inline(Box::new(Profile {
            model_fallback: None,
            model: "gpt-5.5".to_string(),
            provider: None,
            self_hosted_server_id: None,
            auth_binding: None,
            image_generation_provider: None,
            auto_compact_threshold: None,
            resume_overrides: Vec::new(),
            skills: vec![],
            tools: ToolConfig {
                comms: true,
                ..Default::default()
            },
            peer_description: "Start-cost worker".to_string(),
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

/// The realm as a host opens it; the first open of a root creates it.
async fn open_realm(root: &Path) -> meerkat::PersistenceBundle {
    let (_manifest, persistence) = meerkat::open_realm_persistence_in(
        root,
        REALM,
        Some(meerkat_store::RealmBackend::Sqlite),
        Some(meerkat_store::RealmOrigin::Explicit),
    )
    .await
    .expect("open realm persistence");
    persistence
}

/// With `MEERKAT_START_COST_KEEP_OPEN=1`: one connection per database file
/// that has read once and stays open for the phase. It measures what a
/// connection kept across operations changes; it is not how a host runs
/// today. Without the knob: no connection.
fn open_keepers(root: &Path) -> Vec<rusqlite::Connection> {
    if std::env::var("MEERKAT_START_COST_KEEP_OPEN").as_deref() != Ok("1") {
        return Vec::new();
    }
    let realm = root.join(REALM);
    let mut keepers = Vec::new();
    for path in [
        realm.join("sessions.sqlite3"),
        realm.join("jobs.sqlite3"),
        realm.join("workgraph.sqlite3"),
        root.join("mob.db"),
    ] {
        if !path.exists() {
            continue;
        }
        let keeper = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .expect("open a kept connection");
        let _tables: i64 = keeper
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
            .expect("the kept connection reads once");
        keepers.push(keeper);
    }
    eprintln!("KEEPERS {}", keepers.len());
    keepers
}

fn build_service(
    root: &Path,
    persistence: meerkat::PersistenceBundle,
    client: &ScriptedClient,
) -> Arc<PersistentSessionService<FactoryAgentBuilder>> {
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("project dir");
    let factory = AgentFactory::new(root.join("sessions"))
        .runtime_root(root.join("realm"))
        .project_root(&project)
        .builtins(true)
        .comms(true);
    let mut config = Config::default();
    config.compaction.auto_compact_threshold = NO_COMPACTION_THRESHOLD;
    let mut builder = FactoryAgentBuilder::new(factory, config);
    builder.default_llm_client = Some(Arc::new(client.clone()));
    let (service, _adapter) =
        meerkat::surface::build_runtime_backed_service(builder, 32, persistence)
            .expect("compose the runtime-backed service");
    Arc::new(service)
}

async fn wait_all_active(handle: &MobHandle, expected: usize, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_mins(10);
    let mut changes = handle.machine_state_changes();
    loop {
        let members = handle.list_members().await;
        let active = members
            .iter()
            .filter(|entry| entry.status == MobMemberStatus::Active)
            .count();
        if active >= expected {
            return;
        }
        tokio::select! {
            changed = changes.changed() => changed.unwrap_or_else(|_| {
                panic!("the mob actor stopped before {expected} members were active {what}")
            }),
            () = tokio::time::sleep_until(deadline) => {
                panic!("timed out waiting for {expected} active members {what}; roster: {members:?}")
            }
        }
    }
}

async fn run_turn(handle: &MobHandle, member: &AgentIdentity, prompt: String) {
    handle
        .member(member)
        .await
        .expect("member handle")
        .start_turn(
            prompt,
            HandlingMode::Queue,
            MemberTurnOptions::default(),
            None,
        )
        .await
        .expect("turn admission")
        .wait()
        .await
        .expect("turn committed completion");
}

async fn resume_mob(
    root: &Path,
    service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
    client: &ScriptedClient,
    policy: MemberRestorePolicy,
) -> MobHandle {
    let storage = MobStorage::persistent(root.join("mob.db")).expect("reopen mob storage");
    MobBuilder::for_resume(storage)
        .with_session_service(Arc::clone(service) as Arc<dyn meerkat_mob::MobSessionService>)
        .with_default_llm_client(Arc::new(client.clone()))
        .notify_orchestrator_on_resume(false)
        .with_member_restore_policy(policy)
        .resume()
        .await
        .expect("mob resume")
}

async fn member_ids(handle: &MobHandle) -> Vec<AgentIdentity> {
    let mut ids: Vec<AgentIdentity> = handle
        .list_members()
        .await
        .into_iter()
        .map(|entry| entry.agent_identity)
        .collect();
    ids.sort();
    ids
}

async fn report_transcripts(
    handle: &MobHandle,
    service: &Arc<PersistentSessionService<FactoryAgentBuilder>>,
    phase: &str,
) {
    for member in member_ids(handle).await {
        let session_id = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("member session id");
        let session = service
            .load_authoritative_session(&session_id)
            .await
            .expect("load member session")
            .expect("member session exists");
        let bytes = serde_json::to_vec(session.messages())
            .expect("serialize transcript")
            .len();
        eprintln!(
            "TRANSCRIPT {phase} {member} {} messages {bytes} bytes",
            session.messages().len()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measuring tool: a driver sets MEERKAT_START_COST_ROOT and MEERKAT_START_COST_PHASE"]
async fn start_cost_phase() {
    let Some(root) = std::env::var_os(ROOT_ENV).map(PathBuf::from) else {
        return;
    };
    let phase = std::env::var(PHASE_ENV).expect("the phase is named");
    let tool_rounds = env_usize("MEERKAT_START_COST_TOOL_ROUNDS", 4);
    let filler_bytes = env_usize("MEERKAT_START_COST_FILLER_BYTES", 10_240);
    let client = ScriptedClient::new(tool_rounds, filler_bytes);
    let policy = match std::env::var("MEERKAT_START_COST_RESTORE_POLICY").as_deref() {
        Ok("on-demand") => MemberRestorePolicy::OnDemand,
        Ok("on-demand-verified") => MemberRestorePolicy::OnDemandVerified,
        _ => MemberRestorePolicy::Eager,
    };
    let marks = Marks::begin(&phase);

    match phase.as_str() {
        // The realm alone: every store a host's open creates or opens.
        "realm-open" => {
            let persistence = open_realm(&root).await;
            marks.mark("realm-opened");
            drop(persistence);
        }
        // The realm opened and dropped many times in one process, for a CPU
        // profile of one open with enough samples.
        "realm-open-loop" => {
            let loops = env_usize("MEERKAT_START_COST_LOOPS", 50);
            let _keepers = open_keepers(&root);
            for _ in 0..loops {
                drop(open_realm(&root).await);
            }
            marks.mark("realm-opened-loop");
        }
        // The realm and the service composed over it.
        "service" => {
            let persistence = open_realm(&root).await;
            marks.mark("realm-opened");
            let service = build_service(&root, persistence, &client);
            marks.mark("service-built");
            drop(service);
        }
        // A new mob with no member.
        "mob-create" => {
            let persistence = open_realm(&root).await;
            marks.mark("realm-opened");
            let service = build_service(&root, persistence, &client);
            marks.mark("service-built");
            let mob_id = format!("start-cost-{}", meerkat_core::time_compat::new_uuid_v7());
            std::fs::write(root.join("mob-id"), &mob_id).expect("mob id");
            let storage =
                MobStorage::persistent(root.join("mob.db")).expect("persistent mob storage");
            marks.mark("mob-storage-opened");
            let handle = MobBuilder::new(mob_definition(&mob_id), storage)
                .with_session_service(
                    Arc::clone(&service) as Arc<dyn meerkat_mob::MobSessionService>
                )
                .with_default_llm_client(Arc::new(client.clone()))
                .create()
                .await
                .expect("create persistent mob");
            marks.mark("mob-created");
            handle.shutdown().await.expect("shutdown");
            marks.mark("mob-shut-down");
        }
        // The stored mob resumed, then new members seated.
        "seat" => {
            let seats = env_usize("MEERKAT_START_COST_SEATS", 1);
            let persistence = open_realm(&root).await;
            marks.mark("realm-opened");
            let _keepers = open_keepers(&root);
            let service = build_service(&root, persistence, &client);
            marks.mark("service-built");
            let handle = resume_mob(&root, &service, &client, policy).await;
            marks.mark("mob-resumed");
            let existing = handle.list_members().await.len();
            wait_all_active(&handle, existing, "before seating").await;
            marks.mark("members-active");
            for index in 0..seats {
                let member = AgentIdentity::from(format!("w-{}", existing + index + 1));
                handle
                    .spawn_spec(SpawnMemberSpec::new("worker", member))
                    .await
                    .expect("seat a member");
            }
            wait_all_active(&handle, existing + seats, "after seating").await;
            marks.mark("seated");
            handle.shutdown().await.expect("shutdown");
            marks.mark("mob-shut-down");
        }
        // Grow every member's transcript; not a measured window.
        "seed" => {
            let turns = env_usize("MEERKAT_START_COST_TURNS", 150);
            let mark_every = env_usize("MEERKAT_START_COST_SEED_MARK_EVERY", 50);
            let persistence = open_realm(&root).await;
            let _keepers = open_keepers(&root);
            let service = build_service(&root, persistence, &client);
            let handle = resume_mob(&root, &service, &client, MemberRestorePolicy::Eager).await;
            let members = member_ids(&handle).await;
            wait_all_active(&handle, members.len(), "before seeding").await;
            marks.mark("seeding");
            for member in &members {
                for turn in 0..turns {
                    run_turn(&handle, member, format!("seed turn {turn} for {member}")).await;
                    if mark_every > 0 && (turn + 1) % mark_every == 0 {
                        marks.mark(&format!("seeded-{}", turn + 1));
                    }
                }
            }
            marks.mark("seeded");
            report_transcripts(&handle, &service, &phase).await;
            handle.shutdown().await.expect("shutdown");
        }
        // The start a host makes over stored members, then the first turns.
        "restore" => {
            let persistence = open_realm(&root).await;
            marks.mark("realm-opened");
            let _keepers = open_keepers(&root);
            let service = build_service(&root, persistence, &client);
            marks.mark("service-built");
            let handle = resume_mob(&root, &service, &client, policy).await;
            marks.mark("mob-resumed");
            let members = member_ids(&handle).await;
            wait_all_active(&handle, members.len(), "after resume").await;
            marks.mark("members-active");
            client.stop_tool_rounds();
            let first = members.first().expect("a stored member");
            run_turn(&handle, first, "first turn after the restore".to_string()).await;
            marks.mark("first-turn-committed");
            run_turn(&handle, first, "second turn after the restore".to_string()).await;
            marks.mark("second-turn-committed");
            report_transcripts(&handle, &service, &phase).await;
            marks.mark("transcripts-read");
            handle.shutdown().await.expect("shutdown");
            marks.mark("mob-shut-down");
        }
        other => panic!("unknown phase {other}"),
    }
    marks.mark("phase-end");
}
