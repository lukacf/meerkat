#![cfg(feature = "mob")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::large_futures,
    clippy::disallowed_methods
)]

//! The RPC host composes the WorkGraph pursuit for its mobs.
//!
//! The observable is the RPC host's own composition: a `SessionRuntime`
//! served over a real TCP connection, whose router composes the mob set
//! (`compose_rpc_mob_state`). The mob and its member are made over the wire
//! in a first launch; a second launch over the same stores restores the
//! mob, and that load is the host start for it. The host's pursuit asks the
//! WorkGraph's one start entry once about the member's pursue-mode binding.
//!
//! The first row's host did not opt in to starting attention turns, so the
//! lifecycle machine answers "opted out": nothing is handed over, the
//! WorkGraph file gets no weighing ledger and the member takes no turn. The
//! provider is scripted and counts its calls; the router, the connections,
//! the mob set, the mob, its member and the WorkGraph file are real.
//!
//! The other rows are of a host that opted in, over a SQLite realm on
//! disk, composed as `rkat-rpc` composes itself: its own start makes the
//! ledger before any mob exists (read over the wire, in the host's realm),
//! a goal the host makes for a member starts the member's owed turn once,
//! and the next launch's pass is answered from the ledger. A host that
//! cannot hold the witness it names (the directory is not there, another
//! handle holds it) does not start: its start step answers the step's
//! error, no mob set is composed, and a host served all the same finds
//! its mob set refusing every create. The last row is a kill: the host's
//! process is killed with the member's turn in flight, and the next
//! process asks nothing again for that turn; its start ends incomplete.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use meerkat::{
    AgentFactory, AttentionStartPass, AttentionStartPassDecision, AttentionTurnStarts,
    AttentionWeighingView, GoalCreateResult, GoalStatusRequest, SqliteWorkGraphStore,
};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::{BlobStore, Config, ConfigRuntime, ConfigStore, MemoryConfigStore, StopReason};
use meerkat_mob::{AgentIdentity, MobId, WorkGraphPursuitPass};
use meerkat_rpc::server::{ServerError, serve_tcp_connection};
use meerkat_rpc::session_runtime::SessionRuntime;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const LIMIT: Duration = Duration::from_mins(1);
const MEMBER: &str = "pursuer";

/// A mob id of the row's own, made from the line that asks for it, so two
/// rows cannot hold the same one. A mob's supervisor registers
/// `<mob_id>/__mob_supervisor__` in the process-global in-process comms
/// registry, and a name with a live route is refused: two rows that seat
/// one id while both run in one process collide with
/// `ParticipantNameOccupied`. `cargo test` runs this file's rows as threads
/// of one process. A row asks once, into a constant, and every launch,
/// phase and assertion of the row reads that constant; a row whose launches
/// are processes of their own runs the same line in each, so they share
/// the row's id.
macro_rules! row_mob {
    () => {
        concat!("rpc_pursuit_host_start_mob_", line!())
    };
}

/// Ends every turn at once, and counts the turns it was asked for. A held
/// one answers no call: a turn that asked it stays in flight.
#[derive(Default)]
struct CountingProvider {
    calls: AtomicUsize,
    held: bool,
}

#[async_trait]
impl LlmClient for CountingProvider {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.held {
            return Box::pin(futures::stream::pending());
        }
        Box::pin(futures::stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: "a turn nobody asked for".into(),
                meta: None,
            }),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::Anthropic,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(StopReason::EndTurn),
            }),
        ]))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// One JSON-RPC client over a real TCP connection.
struct Connection {
    writer: OwnedWriteHalf,
    frames: mpsc::UnboundedReceiver<Value>,
    reader_task: JoinHandle<()>,
    next_id: u64,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

impl Connection {
    /// The successful result of `method`.
    async fn request(&mut self, method: &str, params: Value) -> Value {
        let response = self.call(method, params).await;
        assert!(response["error"].is_null(), "{method} failed: {response}");
        response["result"].clone()
    }

    /// The whole response frame of `method`, an error included.
    async fn call(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let frame = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.writer
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .unwrap();
        self.writer.flush().await.unwrap();
        tokio::time::timeout(LIMIT, async {
            loop {
                let frame = self.frames.recv().await.expect("connection open");
                if frame["id"] == json!(id) {
                    return frame;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("bounded wait for the {method} response"))
    }
}

/// The stores a relaunched host reopens.
#[derive(Clone)]
struct Stores {
    sessions: Arc<dyn meerkat::SessionStore>,
    runtime: Arc<dyn meerkat_runtime::RuntimeStore>,
    blobs: Arc<dyn BlobStore>,
    schedules: Arc<dyn meerkat::ScheduleStore>,
    /// The WorkGraph file on disk.
    workgraph: Arc<SqliteWorkGraphStore>,
}

struct Host {
    temp: tempfile::TempDir,
    runtime: Arc<SessionRuntime>,
    config: Arc<dyn ConfigStore>,
    provider: Arc<CountingProvider>,
    servers: Vec<JoinHandle<Result<(), ServerError>>>,
    stores: Stores,
}

impl Host {
    /// A host whose mob set persists its mobs under the host's root, so a
    /// relaunch restores them.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let config: Arc<dyn ConfigStore> = Arc::new(meerkat_core::TaggedConfigStore::new(
            Arc::new(MemoryConfigStore::new(
                Config::default(),
                meerkat_models::canonical(),
            )),
            meerkat_core::ConfigStoreMetadata {
                realm_id: None,
                instance_id: None,
                backend: None,
                resolved_paths: Some(meerkat_core::ConfigResolvedPaths {
                    root: root.display().to_string(),
                    manifest_path: root.join("realm.toml").display().to_string(),
                    config_path: root.join("config.toml").display().to_string(),
                    sessions_sqlite_path: None,
                    sessions_jsonl_dir: root.join("sessions").display().to_string(),
                }),
            },
        ));
        let stores = Stores {
            sessions: Arc::new(meerkat::MemoryStore::new()),
            runtime: Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            blobs: Arc::new(meerkat_store::MemoryBlobStore::new()),
            schedules: Arc::new(meerkat::MemoryScheduleStore::default()),
            workgraph: Arc::new(
                SqliteWorkGraphStore::open(root.join("workgraph.sqlite"))
                    .expect("open the WorkGraph file"),
            ),
        };
        let provider = Arc::new(CountingProvider::default());
        let runtime = Self::start_runtime(root, &stores, &config, &provider);
        Self {
            temp,
            runtime,
            config,
            provider,
            servers: Vec::new(),
            stores,
        }
    }

    fn start_runtime(
        root: &std::path::Path,
        stores: &Stores,
        config: &Arc<dyn ConfigStore>,
        provider: &Arc<CountingProvider>,
    ) -> Arc<SessionRuntime> {
        let runtime = SessionRuntime::new(
            AgentFactory::new(root.join("sessions")),
            Config::default(),
            10,
            meerkat::PersistenceBundle::new_with_subsystem_stores(
                Arc::clone(&stores.sessions),
                Arc::clone(&stores.runtime),
                Arc::clone(&stores.blobs),
                Arc::clone(&stores.schedules),
                stores.workgraph.clone(),
            )
            .expect("construct runtime authority"),
            meerkat_rpc::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime");
        runtime.set_default_llm_client(Some(provider.clone()));
        runtime.set_config_runtime(Arc::new(ConfigRuntime::new(
            config.clone(),
            root.join("config_state.json"),
        )));
        Arc::new(runtime)
    }

    /// A new client connection on the host, initialized. Serving it makes
    /// the router, which composes the host's mob set.
    async fn connect(&mut self) -> Connection {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (accepted, _) = listener.accept().await.unwrap();
        self.servers.push(tokio::spawn(serve_tcp_connection(
            accepted,
            self.runtime.clone(),
            self.config.clone(),
            None,
        )));
        let (reader, writer) = stream.into_split();
        let (tx, frames) = mpsc::unbounded_channel();
        let reader_task = tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut connection = Connection {
            writer,
            frames,
            reader_task,
            next_id: 0,
        };
        connection.request("initialize", json!({})).await;
        connection
    }

    /// The mob set the host's router composed.
    fn mob_set(&self) -> Arc<meerkat_mob_mcp::MobMcpState> {
        self.runtime
            .mob_state()
            .expect("serving a connection composed the host's mob set")
    }

    /// Stop every connection and the runtime, as the end of a process does.
    async fn stop(&mut self) {
        for server in self.servers.drain(..) {
            server.abort();
            let _ = server.await;
        }
        // The old host's mobs release their process-wide routes, as the old
        // process's exit would. Their durable state is untouched.
        if let Some(mob_set) = self.runtime.mob_state() {
            for (mob_id, _) in mob_set.mob_list().await.expect("the host's mobs") {
                let handle = mob_set.handle_for(&mob_id).await.expect("the host's mob");
                tokio::time::timeout(LIMIT, handle.shutdown())
                    .await
                    .expect("bounded mob shutdown")
                    .expect("the host's mob shuts down");
            }
        }
        tokio::time::timeout(LIMIT, self.runtime.try_shutdown())
            .await
            .expect("bounded runtime shutdown")
            .unwrap();
    }

    /// Stop the host and start a new one over the same stores and config.
    async fn relaunch(&mut self) {
        self.stop().await;
        self.runtime =
            Self::start_runtime(self.temp.path(), &self.stores, &self.config, &self.provider);
    }

    fn model_calls(&self) -> usize {
        self.provider.calls.load(Ordering::SeqCst)
    }
}

/// The mob `mob`'s realm of the mob set's WorkGraph service.
fn mob_workgraph(mob_set: &meerkat_mob_mcp::MobMcpState, mob: &str) -> meerkat::WorkGraphService {
    mob_set
        .workgraph_service_for_mob(&MobId::from(mob))
        .expect("the mob's realm")
        .expect("the RPC host's mob set has a WorkGraph service")
}

/// A pursue-mode goal bound to the member, in the realm of the mob `mob`.
async fn bind_goal(mob_set: &meerkat_mob_mcp::MobMcpState, mob: &str) -> GoalCreateResult {
    let target = meerkat_mob::lower_agent_identity_attention_target(
        &MobId::from(mob),
        &AgentIdentity::from(MEMBER),
    )
    .expect("the member's attention target");
    let request = serde_json::from_value(json!({
        "title": "a goal the member pursues",
        "target": target,
    }))
    .expect("a goal create request");
    mob_workgraph(mob_set, mob)
        .create_goal(request)
        .await
        .expect("create the goal")
}

/// The newest start-time pass of the mob `mob` in this host, once it is
/// complete.
async fn completed_pass(mob_set: &meerkat_mob_mcp::MobMcpState, mob: &str) -> WorkGraphPursuitPass {
    let mob_id = MobId::from(mob);
    let pursuit = mob_set
        .workgraph_pursuit()
        .expect("the RPC host's mob set holds the host's WorkGraph pursuit");
    tokio::time::timeout(LIMIT, async {
        loop {
            if let Some(pass) = pursuit.host_start_pass(&mob_id)
                && pass.complete
            {
                return pass;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "no complete start-time pass for the mob: {:?}",
            pursuit.host_start_pass(&mob_id)
        )
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rpc_host_asks_once_at_a_host_start_and_is_answered_opted_out() {
    const MOB: &str = row_mob!();
    let mut host = Host::new();

    // The first launch: the mob and its member, made over the wire.
    let mut first = host.connect().await;
    first
        .request(
            "mob/create",
            json!({"definition":{"id":MOB,"profiles":{"worker":{"model":"claude-sonnet-4-6","tools":{"comms":true}}}}}),
        )
        .await;
    first
        .request(
            "mob/spawn",
            json!({"mob_id":MOB,"profile":"worker","agent_identity":MEMBER,"runtime_mode":"turn_driven"}),
        )
        .await;
    let goal = bind_goal(&host.mob_set(), MOB).await;
    drop(first);

    // The second launch restores the mob from its store: its host start.
    host.relaunch().await;
    let mut second = host.connect().await;
    let listed = second.request("mob/list", json!({})).await;
    assert!(
        listed.to_string().contains(MOB),
        "the relaunched host serves the mob: {listed}"
    );
    let mob_set = host.mob_set();

    let pass = completed_pass(&mob_set, MOB).await;
    assert!(!pass.turn_starts_enabled, "this host did not opt in");
    assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(pass.bindings[0].member, AgentIdentity::from(MEMBER));
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::OptedOut,
        "the machine's answer for a host that did not opt in"
    );

    // The read of the mob's realm shows the pass and its answer, and that
    // nothing was written.
    let status = mob_workgraph(&mob_set, MOB)
        .goal_attention_status(GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read");
    match status.attention_start_pass {
        Some(AttentionStartPass::Complete {
            ref pass_id,
            decision: AttentionStartPassDecision::OptedOut,
            ..
        }) => assert_eq!(pass_id, &pass.pass_id),
        other => panic!("the read shows the host start's pass: {other:?}"),
    }
    assert_eq!(
        status.attention_weighing,
        Some(AttentionWeighingView::NoLedger),
        "an opted-out host start creates no weighing ledger"
    );
    assert_eq!(
        status.attention_turn_starts,
        Some(AttentionTurnStarts::OptedOut)
    );
    // Nothing was started: the member took no turn in either launch.
    assert_eq!(host.model_calls(), 0, "no member took a turn");

    drop(second);
    host.stop().await;
}

// ---------------------------------------------------------------------
// A host that opted in.
// ---------------------------------------------------------------------

const REALM: &str = "rpc-pursuit-opted-in";

/// A host over a SQLite realm on disk, composed as `rkat-rpc` composes
/// itself: a runtime made from its configuration and config store, its
/// realm set, and the attention ledger's step of its start run before a
/// connection is served. A relaunch is a new runtime over the same realm
/// persistence, as a process that starts again over the same store handle.
struct RealmHost {
    /// The row's own directory, when the host made it.
    _temp: Option<tempfile::TempDir>,
    state_root: std::path::PathBuf,
    persistence: meerkat::PersistenceBundle,
    host_config: Config,
    /// What the host's documents state about the attention ledger: the two
    /// keys go beside the typed configuration, which does not carry them.
    attention: meerkat_core::WorkGraphAttentionHostKeys,
    runtime: Arc<SessionRuntime>,
    config: Arc<dyn ConfigStore>,
    provider: Arc<CountingProvider>,
    servers: Vec<JoinHandle<Result<(), ServerError>>>,
    /// What the attention ledger's step of the newest start answered:
    /// `rkat-rpc` fails its start on an `Err`.
    start: Result<(), String>,
}

impl RealmHost {
    /// A host that opts in to the attention ledger and names `witness` as
    /// the directory of its continuity witness.
    async fn opted_in(witness: &std::path::Path) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let state_root = temp.path().to_path_buf();
        Self {
            _temp: Some(temp),
            ..Self::opted_in_at(&state_root, witness, Arc::new(CountingProvider::default())).await
        }
        .started()
    }

    /// [`Self::opted_in`] over the realm under `state_root`, which a launch
    /// in an earlier process may have written, with `provider` as every
    /// member's model.
    async fn opted_in_at(
        state_root: &std::path::Path,
        witness: &std::path::Path,
        provider: Arc<CountingProvider>,
    ) -> Self {
        let (_manifest, persistence) = meerkat::open_realm_persistence_in(
            state_root,
            REALM,
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("open the realm");
        let host_config = Config::default();
        let attention = meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(&format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = {:?}\n",
            witness.display().to_string()
        ))
        .expect("the host configuration");
        let realm_root = Self::realm_root(state_root);
        let config: Arc<dyn ConfigStore> = Arc::new(meerkat_core::TaggedConfigStore::new(
            Arc::new(MemoryConfigStore::new(
                host_config.clone(),
                meerkat_models::canonical(),
            )),
            meerkat_core::ConfigStoreMetadata {
                realm_id: None,
                instance_id: None,
                backend: None,
                resolved_paths: Some(meerkat_core::ConfigResolvedPaths {
                    root: realm_root.display().to_string(),
                    manifest_path: realm_root.join("realm.toml").display().to_string(),
                    config_path: realm_root.join("config.toml").display().to_string(),
                    sessions_sqlite_path: None,
                    sessions_jsonl_dir: realm_root.join("sessions").display().to_string(),
                }),
            },
        ));
        let (runtime, start) = Self::start_runtime(
            state_root,
            &persistence,
            &host_config,
            &attention,
            &config,
            &provider,
        )
        .await;
        Self {
            _temp: None,
            state_root: state_root.to_path_buf(),
            persistence,
            host_config,
            attention,
            runtime,
            config,
            provider,
            servers: Vec::new(),
            start,
        }
    }

    /// This host, whose start step finished.
    fn started(self) -> Self {
        if let Err(error) = &self.start {
            panic!("the host start step: {error}");
        }
        self
    }

    fn realm_root(state_root: &std::path::Path) -> std::path::PathBuf {
        meerkat_store::realm_paths_in(state_root, REALM).root
    }

    async fn start_runtime(
        state_root: &std::path::Path,
        persistence: &meerkat::PersistenceBundle,
        host_config: &Config,
        attention: &meerkat_core::WorkGraphAttentionHostKeys,
        config: &Arc<dyn ConfigStore>,
        provider: &Arc<CountingProvider>,
    ) -> (Arc<SessionRuntime>, Result<(), String>) {
        let realm_root = Self::realm_root(state_root);
        let runtime = SessionRuntime::new_with_config_store_and_workgraph_attention(
            AgentFactory::new(realm_root.join("sessions")),
            host_config.clone(),
            config.clone(),
            attention,
            10,
            persistence.clone(),
            meerkat_rpc::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime");
        runtime.set_default_llm_client(Some(provider.clone()));
        runtime.set_realm_context(
            Some(meerkat_core::connection::RealmId::parse(REALM).expect("the realm id")),
            None,
            Some("sqlite".to_string()),
        );
        runtime.set_config_runtime(Arc::new(ConfigRuntime::new(
            config.clone(),
            realm_root.join("config_state.json"),
        )));
        let runtime = Arc::new(runtime);
        // The attention ledger's step of the host's start, where `rkat-rpc`
        // runs it: before its mob set is composed or a connection served.
        let start = runtime
            .run_workgraph_host_start()
            .await
            .map_err(|error| error.to_string());
        (runtime, start)
    }

    async fn connect(&mut self) -> Connection {
        let (connection, server) = serve_connection(&self.runtime, &self.config).await;
        self.servers.push(server);
        connection
    }

    fn mob_set(&self) -> Arc<meerkat_mob_mcp::MobMcpState> {
        self.runtime
            .mob_state()
            .expect("serving a connection composed the host's mob set")
    }

    async fn stop(&mut self) {
        stop_host(&self.runtime, &mut self.servers).await;
    }

    async fn relaunch(&mut self) {
        self.stop().await;
        let (runtime, start) = Self::start_runtime(
            &self.state_root,
            &self.persistence,
            &self.host_config,
            &self.attention,
            &self.config,
            &self.provider,
        )
        .await;
        self.runtime = runtime;
        self.start = start;
        if let Err(error) = &self.start {
            panic!("the host start step: {error}");
        }
    }

    fn model_calls(&self) -> usize {
        self.provider.calls.load(Ordering::SeqCst)
    }
}

/// A new client connection on `runtime`, initialized, and the task that
/// serves it.
async fn serve_connection(
    runtime: &Arc<SessionRuntime>,
    config: &Arc<dyn ConfigStore>,
) -> (Connection, JoinHandle<Result<(), ServerError>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (accepted, _) = listener.accept().await.unwrap();
    let server = tokio::spawn(serve_tcp_connection(
        accepted,
        runtime.clone(),
        config.clone(),
        None,
    ));
    let (reader, writer) = stream.into_split();
    let (tx, frames) = mpsc::unbounded_channel();
    let reader_task = tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.send(serde_json::from_str(&line).unwrap()).is_err() {
                break;
            }
        }
    });
    let mut connection = Connection {
        writer,
        frames,
        reader_task,
        next_id: 0,
    };
    connection.request("initialize", json!({})).await;
    (connection, server)
}

/// Stop every connection and the runtime, as the end of a process does.
async fn stop_host(
    runtime: &Arc<SessionRuntime>,
    servers: &mut Vec<JoinHandle<Result<(), ServerError>>>,
) {
    for server in servers.drain(..) {
        server.abort();
        let _ = server.await;
    }
    if let Some(mob_set) = runtime.mob_state() {
        for (mob_id, _) in mob_set.mob_list().await.expect("the host's mobs") {
            let handle = mob_set.handle_for(&mob_id).await.expect("the host's mob");
            tokio::time::timeout(LIMIT, handle.shutdown())
                .await
                .expect("bounded mob shutdown")
                .expect("the host's mob shuts down");
        }
    }
    tokio::time::timeout(LIMIT, runtime.try_shutdown())
        .await
        .expect("bounded runtime shutdown")
        .unwrap();
}

/// Make the mob `mob` and seat its member, over the wire.
async fn seat_member_over_the_wire(connection: &mut Connection, mob: &str) {
    connection
        .request(
            "mob/create",
            json!({"definition":{"id":mob,"profiles":{"worker":{"model":"claude-sonnet-4-6","tools":{"comms":true}}}}}),
        )
        .await;
    connection
        .request(
            "mob/spawn",
            json!({"mob_id":mob,"profile":"worker","agent_identity":MEMBER,"runtime_mode":"turn_driven"}),
        )
        .await;
}

/// The member's goal status, read in the realm of the mob `mob`.
async fn member_goal_status(
    mob_set: &meerkat_mob_mcp::MobMcpState,
    mob: &str,
    goal: &GoalCreateResult,
) -> meerkat::GoalAttentionStatus {
    mob_workgraph(mob_set, mob)
        .goal_attention_status(GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
}

/// The RPC host that opted in, with its witness directory. Its own start
/// makes the ledger, with the witness enrolled and held, before any mob
/// exists: a goal the host makes for a session has a first record (never
/// weighed: another made it), and the read over the wire says the witness
/// carries the ledger. A goal the host makes for a mob member owes the
/// member its first turn, which starts once; the ledger records its end,
/// and at the next launch the pass answers `up_to_date` and no second turn
/// starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_rpc_host_keeps_a_witnessed_ledger_and_starts_the_owed_turn() {
    const MOB: &str = row_mob!();
    let witness = tempfile::tempdir().unwrap();
    let mut host = RealmHost::opted_in(witness.path()).await;
    let mut first = host.connect().await;

    // Before any mob, in the host's realm: the goal is made through the
    // runtime's own WorkGraph service, the value its wire handlers use (no
    // Core wire method creates a goal), and read over the wire.
    let created = host
        .runtime
        .workgraph_service()
        .expect("the host's WorkGraph service")
        .create_goal(
            serde_json::from_value(json!({
                "title": "a goal the host makes for a session",
                "target": {"kind": "session", "session_id": meerkat_core::SessionId::new()},
            }))
            .expect("a goal create request"),
        )
        .await
        .expect("create the goal");
    let status = first
        .request(
            "workgraph/goal/status",
            json!({"binding_id": created.attention.binding_id}),
        )
        .await;
    assert_eq!(
        status["attention_turn_starts"],
        json!("opted_in"),
        "{status}"
    );
    assert_eq!(
        status["attention_weighing"]["ledger"],
        json!("row"),
        "{status}"
    );
    assert_eq!(
        status["attention_weighing"]["record"],
        json!("never_weighed"),
        "the host's goal for a session has a first record: {status}"
    );
    let continuity = &status["attention_continuity"];
    assert_eq!(continuity["continuity"], json!("read"), "{status}");
    assert_eq!(continuity["enrolled"], json!(true), "{status}");
    assert_eq!(continuity["witness"]["witness"], json!("held"), "{status}");
    assert_eq!(
        continuity["witness"]["names_ledger"],
        json!(true),
        "{status}"
    );
    assert_eq!(continuity["verdict"], json!("carried"), "{status}");

    seat_member_over_the_wire(&mut first, MOB).await;
    let goal = bind_goal(&host.mob_set(), MOB).await;
    // The row waits for the turn's end as the ledger records it.
    let mob_set = host.mob_set();
    let status = tokio::time::timeout(LIMIT, async {
        loop {
            let status = member_goal_status(&mob_set, MOB, &goal).await;
            if matches!(
                status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: meerkat::AttentionWeighingRecordValue::Weighed,
                    ..
                })
            ) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the ledger records the end of the started turn");
    assert!(
        matches!(
            status.attention_weighing,
            Some(AttentionWeighingView::Row { starts: 1, .. })
        ),
        "one start: {:?}",
        status.attention_weighing
    );
    assert_eq!(host.model_calls(), 1, "the owed turn ran once");
    drop(mob_set);
    drop(first);

    host.relaunch().await;
    let mut second = host.connect().await;
    let listed = second.request("mob/list", json!({})).await;
    assert!(
        listed.to_string().contains(MOB),
        "the relaunched host serves the mob: {listed}"
    );
    let mob_set = host.mob_set();
    let pass = completed_pass(&mob_set, MOB).await;
    assert!(pass.turn_starts_enabled, "this host opted in");
    assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::UpToDate,
        "the ledger answers the pass: the owed turn was taken"
    );
    assert_eq!(
        host.model_calls(),
        1,
        "the next launch starts no second turn"
    );

    drop(mob_set);
    drop(second);
    host.stop().await;
}

/// The RPC host that opted in and cannot hold the witness it names: its
/// start step answers the step's own error, and `rkat-rpc` fails its start
/// on it, before its mob set is composed and before a connection is
/// served. The runtime holds no mob set and no model was asked. A host
/// that served all the same finds its mob set refusing every create: the
/// set runs the step itself, which fails the same way. `mob` is the id the
/// row asks the refused create for.
async fn the_start_of_an_rpc_host_fails(
    state_root: &std::path::Path,
    witness: &std::path::Path,
    reason: &str,
    mob: &str,
) {
    let mut host =
        RealmHost::opted_in_at(state_root, witness, Arc::new(CountingProvider::default())).await;
    let failed = host
        .start
        .clone()
        .expect_err("the opted-in start fails without its witness");
    assert!(
        failed.contains("a host that opted in does not start without the witness it named")
            && failed.contains(reason),
        "{failed}"
    );
    assert!(
        host.runtime.mob_state().is_none(),
        "no mob set was composed"
    );

    // Served all the same: the set's own step fails, and nothing is made.
    let mut connection = host.connect().await;
    let refused = connection
        .call(
            "mob/create",
            json!({"definition":{"id":mob,"profiles":{"worker":{"model":"claude-sonnet-4-6","tools":{"comms":true}}}}}),
        )
        .await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(
                |message| message.contains("host start step failed") && message.contains(reason)
            ),
        "the set refuses the create with the step's word: {refused}"
    );
    let listed = connection.request("mob/list", json!({})).await;
    assert!(
        !listed.to_string().contains(mob),
        "nothing of the mob exists: {listed}"
    );
    assert_eq!(host.model_calls(), 0, "no model was asked");
    drop(connection);
    host.stop().await;
}

/// A witness directory that is not there fails the opted-in start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_rpc_host_without_its_witness_directory_does_not_start() {
    const MOB: &str = row_mob!();
    let temp = tempfile::tempdir().unwrap();
    the_start_of_an_rpc_host_fails(
        &temp.path().join("host"),
        &temp.path().join("not-there"),
        "the witness directory cannot be resolved",
        MOB,
    )
    .await;
}

/// A witness that another handle holds fails the opted-in start: one
/// holder has a realm's witness.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_rpc_host_beside_a_witness_holder_does_not_start() {
    const MOB: &str = row_mob!();
    let temp = tempfile::tempdir().unwrap();
    let witness = temp.path().join("witness");
    std::fs::create_dir_all(&witness).unwrap();
    let elsewhere = temp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let holder = SqliteWorkGraphStore::open(elsewhere.join("holder.sqlite")).unwrap();
    meerkat::AttentionWitnessPlace::in_directory(&witness, &elsewhere, REALM)
        .hold_on(&holder)
        .expect("the other handle holds the realm's witness");
    the_start_of_an_rpc_host_fails(&temp.path().join("host"), &witness, "another holder", MOB)
        .await;
    drop(holder);
}

// ---------------------------------------------------------------------
// After a kill.
//
// Each launch of this row is a process of its own: the test's process
// starts each phase by running this test again by name with the phase in
// its environment, and kills the one that is to die. The launch after the
// kill opens the realm on a store handle of its own, which holds no
// witness until the host's start gives it one.
// ---------------------------------------------------------------------

const PHASE: &str = "MEERKAT_ROW_PHASE";
const PHASE_DIR: &str = "MEERKAT_ROW_DIR";

/// The phase this process was started as, and the row's directory.
fn phase() -> Option<(String, std::path::PathBuf)> {
    Some((
        std::env::var(PHASE).ok()?,
        std::path::PathBuf::from(std::env::var(PHASE_DIR).ok()?),
    ))
}

/// This test again, as the phase `name` over `dir`, in a process of its own.
fn phase_process(test: &str, name: &str, dir: &std::path::Path) -> std::process::Command {
    let mut command =
        std::process::Command::new(std::env::current_exe().expect("this test binary"));
    command
        .args(["--exact", test, "--nocapture"])
        .env(PHASE, name)
        .env(PHASE_DIR, dir);
    command
}

/// Run the phase `name` to its end: its process ends as a host's does.
fn run_phase(test: &str, name: &str, dir: &std::path::Path) {
    let status = phase_process(test, name, dir)
        .status()
        .expect("start the phase");
    assert!(status.success(), "the phase `{name}` of {test} failed");
}

/// Start the phase `name`, wait until it wrote `marker` into `dir`, and
/// kill its process there (SIGKILL): nothing of it runs after that.
fn kill_phase_at(test: &str, name: &str, dir: &std::path::Path, marker: &str) {
    let mut child = phase_process(test, name, dir)
        .spawn()
        .expect("start the phase");
    let started = std::time::Instant::now();
    while !dir.join(marker).exists() {
        if let Some(status) = child.try_wait().expect("the phase's state") {
            panic!("the phase `{name}` ended before `{marker}`: {status}");
        }
        assert!(
            started.elapsed() < LIMIT * 3,
            "the phase `{name}` never wrote `{marker}`"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().expect("kill the phase");
    child.wait().expect("the killed phase");
}

/// The member's goal status once its record reads `record`.
async fn member_goal_status_at(
    mob_set: &meerkat_mob_mcp::MobMcpState,
    mob: &str,
    binding_id: &meerkat::WorkAttentionBindingId,
    record: meerkat::AttentionWeighingRecordValue,
) -> meerkat::GoalAttentionStatus {
    tokio::time::timeout(LIMIT, async {
        loop {
            let status = mob_workgraph(mob_set, mob)
                .goal_attention_status(GoalStatusRequest {
                    binding_id: binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the goal status read");
            if matches!(
                &status.attention_weighing,
                Some(AttentionWeighingView::Row { record: read, .. }) if *read == record
            ) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the record never read {record:?}"))
}

/// The member's goal status once the start that was in flight has ended
/// incomplete and the witness has counted that end: the record reads
/// `ended_incomplete` and the continuity read equals `carried`. A read
/// taken between the ledger's count and the witness's is not settled, and
/// is read again.
async fn member_goal_status_once_ended_incomplete(
    mob_set: &meerkat_mob_mcp::MobMcpState,
    mob: &str,
    binding_id: &meerkat::WorkAttentionBindingId,
    carried: &meerkat::AttentionContinuityView,
) -> meerkat::GoalAttentionStatus {
    let mut last = None;
    let settled = tokio::time::timeout(LIMIT, async {
        loop {
            let status = mob_workgraph(mob_set, mob)
                .goal_attention_status(GoalStatusRequest {
                    binding_id: binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the goal status read");
            if matches!(
                &status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: meerkat::AttentionWeighingRecordValue::EndedIncomplete,
                    ..
                })
            ) && status.attention_continuity.as_ref() == Some(carried)
            {
                return status;
            }
            last = Some(status);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    settled.unwrap_or_else(|_| {
        panic!(
            "the start never read ended incomplete with its end counted by the witness: {last:?}"
        )
    })
}

/// After a kill, nothing of the turn that was in flight is asked again. An
/// opted-in host starts a member's owed turn, and its process is killed
/// (SIGKILL) while that turn waits for its model. The next launch, a new
/// process, starts: it holds the witness, which carries the ledger. Its
/// pass answers `already_started` for the one start and hands nothing
/// over. The turn that start was made for never ended, so the launch ends
/// the start incomplete, once (`ended_incomplete`, one start, one
/// incomplete end), and the witness counts that end; no model is asked in
/// that launch, and no second start is made.
///
/// What the row does not show: that the witness was held before the
/// member was revived. A revived run is no longer continued and asks the
/// ledger nothing, so that order leaves no trace here; the rows of a
/// failed start show it (a failed step refuses the load, so nothing is
/// revived). Nor does it show what starts the binding again: the row reads
/// at the moment the record ends incomplete and watches nothing after it.
/// By the machine's rule nothing starts for the binding until a write by a
/// named writer other than the binding's own target is marked past the
/// start, or an operator reconciles it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_kill_the_rpc_host_asks_nothing_again_for_the_turn_in_flight() {
    const TEST: &str = "after_a_kill_the_rpc_host_asks_nothing_again_for_the_turn_in_flight";
    // Both launches run this line, each in its own process: one id.
    const MOB: &str = row_mob!();
    let Some((phase, dir)) = phase() else {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("witness")).unwrap();
        kill_phase_at(TEST, "killed in flight", temp.path(), "in-flight");
        run_phase(TEST, "after the kill", temp.path());
        return;
    };
    let state_root = dir.join("host");
    let witness = dir.join("witness");
    match phase.as_str() {
        "killed in flight" => {
            let provider = Arc::new(CountingProvider {
                held: true,
                ..CountingProvider::default()
            });
            let mut host = RealmHost::opted_in_at(&state_root, &witness, provider)
                .await
                .started();
            let mut connection = host.connect().await;
            seat_member_over_the_wire(&mut connection, MOB).await;
            let goal = bind_goal(&host.mob_set(), MOB).await;
            // The start is committed and the turn waits for its model.
            let status = member_goal_status_at(
                &host.mob_set(),
                MOB,
                &goal.attention.binding_id,
                meerkat::AttentionWeighingRecordValue::Started,
            )
            .await;
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row { starts: 1, .. })
                ),
                "one start: {:?}",
                status.attention_weighing
            );
            tokio::time::timeout(LIMIT, async {
                while host.model_calls() < 1 {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the turn asked its model");
            std::fs::write(
                dir.join("binding"),
                serde_json::to_string(&goal.attention.binding_id).expect("the binding id"),
            )
            .expect("keep the binding id");
            std::fs::write(dir.join("in-flight"), b"").expect("say the turn is in flight");
            // Killed here by the row's own process.
            std::future::pending::<()>().await;
        }
        "after the kill" => {
            let binding_id: meerkat::WorkAttentionBindingId = serde_json::from_str(
                &std::fs::read_to_string(dir.join("binding")).expect("the binding id"),
            )
            .expect("the binding id");
            let mut host = RealmHost::opted_in_at(
                &state_root,
                &witness,
                Arc::new(CountingProvider::default()),
            )
            .await
            .started();
            let mut connection = host.connect().await;
            let listed = connection.request("mob/list", json!({})).await;
            assert!(
                listed.to_string().contains(MOB),
                "the relaunched host serves the mob: {listed}"
            );
            let mob_set = host.mob_set();
            let pass = completed_pass(&mob_set, MOB).await;
            assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
            assert_eq!(pass.bindings[0].binding_id, binding_id);
            assert_eq!(
                pass.bindings[0].decision,
                AttentionStartPassDecision::AlreadyStarted { starts: Some(1) },
                "the one start is outstanding: nothing is handed over"
            );
            // The relaunch meets the start that was outstanding: the turn it
            // was made for never ended, so the ledger ends it incomplete,
            // once, and the witness counts that end. Read by waiting for
            // the record, not for a time.
            let carried = meerkat::AttentionContinuityView::Read {
                ledger_epoch: 1,
                ledger_starts: 1,
                ledger_resolutions: 1,
                enrolled: true,
                witness: meerkat::AttentionWitnessView::Held {
                    names_ledger: true,
                    epoch: 1,
                    starts: 1,
                    resolutions: 1,
                },
                verdict: meerkat::AttentionContinuityVerdict::Carried,
            };
            let status =
                member_goal_status_once_ended_incomplete(&mob_set, MOB, &binding_id, &carried)
                    .await;
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: meerkat::AttentionWeighingRecordValue::EndedIncomplete,
                        starts: 1,
                        incomplete_end_starts: 1,
                        ..
                    })
                ),
                "the one start ended incomplete, and no second one was made: {:?}",
                status.attention_weighing
            );
            assert_eq!(
                status.attention_continuity,
                Some(carried),
                "the launch after the kill holds the witness, and it carries the ledger with \
                 that end counted"
            );
            assert_eq!(
                host.model_calls(),
                0,
                "no model was asked for the turn that was in flight"
            );
            drop(mob_set);
            drop(connection);
            host.stop().await;
        }
        other => panic!("no phase `{other}`"),
    }
}

/// The RPC configuration door and the two keys of the attention ledger,
/// which are read from the realm's document and are not members of the
/// typed configuration. `config/patch` writes them into the document;
/// `config/get` and every answer of the door show neither; `config/set`, a
/// full replace of the typed configuration, keeps what the document states
/// when its payload names neither key, and refuses a payload that names
/// one, on or off: the keys are set by patch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rpc_config_door_writes_keeps_and_does_not_show_the_attention_keys() {
    let temp = tempfile::tempdir().unwrap();
    let state_root = temp.path();
    let (_manifest, persistence) = meerkat::open_realm_persistence_in(
        state_root,
        REALM,
        Some(meerkat_store::RealmBackend::Sqlite),
        None,
    )
    .await
    .expect("open the realm");
    let document = RealmHost::realm_root(state_root).join("config.toml");
    let config: Arc<dyn ConfigStore> = Arc::new(meerkat_core::FileConfigStore::new(
        document.clone(),
        meerkat_models::canonical(),
    ));
    let provider = Arc::new(CountingProvider::default());
    let (runtime, start) = RealmHost::start_runtime(
        state_root,
        &persistence,
        &Config::default(),
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
        &config,
        &provider,
    )
    .await;
    start.expect("the start step of a host that did not opt in");
    let (mut connection, server) = serve_connection(&runtime, &config).await;
    let stated = || {
        meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(
            &std::fs::read_to_string(&document).unwrap_or_default(),
        )
        .expect("the document's keys")
    };
    let shows = |answer: &Value| answer.to_string().contains("workgraph_attention");

    let patched = connection
        .request(
            "config/patch",
            json!({"patch": {"tools": {
                "workgraph_attention_ledger_enabled": true,
                "workgraph_attention_continuity_witness_dir": "/var/lib/witness",
            }}}),
        )
        .await;
    let after_patch = stated();
    assert!(after_patch.ledger_enabled, "the patch wrote the opt-in");
    assert_eq!(
        after_patch.continuity_witness_dir,
        Some(std::path::PathBuf::from("/var/lib/witness"))
    );
    assert!(!shows(&patched), "the patch's answer: {patched}");

    let read = connection.request("config/get", json!({})).await;
    assert!(!shows(&read), "config/get: {read}");

    // A full replace of what was read, with another key changed.
    let mut whole = read["config"].clone();
    whole["max_tokens"] = json!(2048);
    let replaced = connection
        .request("config/set", json!({"config": whole}))
        .await;
    assert!(!shows(&replaced), "the replace's answer: {replaced}");
    assert_eq!(stated(), after_patch, "a full replace keeps both keys");
    let read = connection.request("config/get", json!({})).await;
    assert_eq!(read["config"]["max_tokens"], json!(2048));

    // A full replace that names a key is refused, on and off, wrapped and
    // direct: the typed configuration has no such member and would drop the
    // statement without a word. The refusal names the key and the way to
    // set it, and nothing is written.
    let generation = read["generation"].clone();
    for (key, value) in [
        ("workgraph_attention_ledger_enabled", json!(false)),
        ("workgraph_attention_ledger_enabled", json!(true)),
        (
            "workgraph_attention_continuity_witness_dir",
            json!("/other/witness"),
        ),
    ] {
        let mut naming = read["config"].clone();
        naming["max_tokens"] = json!(4096);
        naming["tools"][key] = value.clone();
        for params in [json!({"config": naming.clone()}), naming.clone()] {
            let refused = connection.call("config/set", params).await;
            assert_eq!(
                refused["error"]["code"],
                json!(-32602),
                "{key} = {value}: invalid params: {refused}"
            );
            let said = refused["error"]["message"].as_str().unwrap_or_default();
            assert!(
                said.contains(key) && said.contains("by patch"),
                "{key} = {value}: the refusal names the key and the patch: {refused}"
            );
        }
    }
    assert_eq!(stated(), after_patch, "a refused replace writes no key");
    let read = connection.request("config/get", json!({})).await;
    assert_eq!(
        (&read["config"]["max_tokens"], &read["generation"]),
        (&json!(2048), &generation),
        "a refused replace writes nothing"
    );

    // A patch with a null removes a key.
    connection
        .request(
            "config/patch",
            json!({"patch": {"tools": {"workgraph_attention_ledger_enabled": null}}}),
        )
        .await;
    assert!(!stated().ledger_enabled);
    assert_eq!(
        stated().continuity_witness_dir,
        after_patch.continuity_witness_dir
    );

    drop(connection);
    stop_host(&runtime, &mut vec![server]).await;
}
