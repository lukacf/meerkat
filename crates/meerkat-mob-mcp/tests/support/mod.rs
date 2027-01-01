//! Real-component fixtures for the temporary-council lane (issue #159).
//!
//! Everything here composes production types: a real
//! `PersistentSessionService` over a real `AgentFactory`, a real `MobMcpState`
//! with explicitly rooted durable custody, real mobs, real members, and real
//! source-owned forked-participant capabilities. The only substitution is the
//! LLM itself, which is a deterministic scripted client — the council's own
//! machinery is never stubbed.

#![allow(dead_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::manual_assert
)]

pub mod commit_gate;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, LlmError, LlmEvent, LlmRequest};
use meerkat_mob::temporary_council::TemporaryCouncilId;
use meerkat_mob::{
    AgentIdentity, MobBackendKind, MobControlPrincipal, MobDefinition, MobId, ProfileBinding,
    ProfileName,
};
use meerkat_mob_mcp::MobMcpState;

// ===========================================================================
// Deterministic scripted LLM
// ===========================================================================

/// What the scripted client should do for one turn.
pub enum ScriptedTurn {
    /// Request one call of tool `name` with `args`: the turn continues with
    /// the tool's result and a further provider call.
    ToolCall {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    /// Request several calls in one batch, in this order: the turn continues
    /// with all their results and a further provider call.
    ToolCalls(Vec<(String, String, serde_json::Value)>),
    /// Emit this exact assistant text.
    Text(String),
    /// Fail the provider call, so the member turn fails terminally.
    Fail(String),
    /// Block until the gate opens, then emit this text.
    ///
    /// This is how a test observes a council WHILE it is mid-flight: real
    /// member turns are genuinely in progress, so the temporary mob, its
    /// wiring, and its capability attachments are all live and readable.
    Gated(Arc<TurnGate>, String),
    /// Block until the gate opens, then fail the provider call: a turn that
    /// was running when observed and then ends with no reply.
    GatedFail(Arc<TurnGate>, String),
}

/// A release gate a scripted turn blocks on.
pub struct TurnGate {
    open: std::sync::Mutex<Option<tokio::sync::watch::Sender<bool>>>,
    /// Turns that have reached the gate; a watch, so waiters wake on entry.
    entered: tokio::sync::watch::Sender<usize>,
}

impl TurnGate {
    pub fn new() -> Arc<Self> {
        let (tx, _rx) = tokio::sync::watch::channel(false);
        Arc::new(Self {
            open: std::sync::Mutex::new(Some(tx)),
            entered: tokio::sync::watch::Sender::new(0),
        })
    }

    fn receiver(&self) -> tokio::sync::watch::Receiver<bool> {
        self.open
            .lock()
            .unwrap()
            .as_ref()
            .expect("gate sender retained")
            .subscribe()
    }

    /// Release every blocked turn, now and in the future.
    pub fn open(&self) {
        let guard = self.open.lock().unwrap();
        if let Some(tx) = guard.as_ref() {
            // `send` drops the value when no turn has subscribed yet;
            // `send_replace` stores it for turns that subscribe later.
            tx.send_replace(true);
        }
    }

    /// How many turns have reached the gate.
    pub fn entered(&self) -> usize {
        *self.entered.borrow()
    }

    /// Wait until at least `count` turns have reached the gate. Woken by each
    /// entry; the bound is a hang guard only.
    pub async fn wait_entered(&self, count: usize) {
        let mut entered = self.entered.subscribe();
        let reached = tokio::time::timeout(
            std::time::Duration::from_mins(2),
            entered.wait_for(|entered| *entered >= count),
        )
        .await;
        assert!(
            matches!(reached, Ok(Ok(_))),
            "only {} turn(s) reached the gate, expected {count}",
            self.entered()
        );
    }

    /// Record a turn reaching the gate, waking [`Self::wait_entered`].
    fn note_entered(&self) {
        self.entered
            .send_modify(|entered| *entered = entered.saturating_add(1));
    }

    /// Block the current task until [`Self::open`] is called.
    pub async fn wait(&self) {
        let mut rx = self.receiver();
        self.note_entered();
        while !*rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }
}

type Script = Arc<dyn Fn(&LlmRequest) -> ScriptedTurn + Send + Sync>;

/// A deterministic LLM whose reply is a pure function of the request.
///
/// Councils need distinguishable, request-dependent participant voices, which
/// `TestClient`'s fixed "ok" cannot provide. Every reply here is derived from
/// the request text, so a replay that takes no turns is observable as an
/// unchanged call count.
pub struct ScriptedCouncilClient {
    script: Script,
    calls: Arc<AtomicUsize>,
}

impl ScriptedCouncilClient {
    pub fn new(script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static) -> Self {
        Self {
            script: Arc::new(script),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Shared counter of provider calls actually issued.
    pub fn calls(&self) -> Arc<AtomicUsize> {
        self.calls.clone()
    }
}

#[async_trait::async_trait]
impl LlmClient for ScriptedCouncilClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let events = match (self.script)(request) {
            ScriptedTurn::ToolCall { id, name, args } => vec![
                LlmEvent::ToolCallComplete {
                    id,
                    name,
                    args,
                    meta: None,
                },
                LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        meerkat_core::Provider::Anthropic,
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                },
                LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::ToolUse,
                    ),
                },
            ],
            ScriptedTurn::ToolCalls(calls) => calls
                .into_iter()
                .map(|(id, name, args)| LlmEvent::ToolCallComplete {
                    id,
                    name,
                    args,
                    meta: None,
                })
                .chain([
                    LlmEvent::UsageUpdate {
                        usage: meerkat_core::TurnUsage::host_declared(
                            meerkat_core::Provider::Anthropic,
                            &request.model,
                            meerkat_core::Usage::default(),
                        ),
                    },
                    LlmEvent::Done {
                        outcome: meerkat_client::LlmDoneOutcome::success(
                            meerkat_core::StopReason::ToolUse,
                        ),
                    },
                ])
                .collect(),
            ScriptedTurn::Text(text) => vec![
                LlmEvent::TextDelta {
                    delta: text,
                    meta: None,
                },
                LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        meerkat_core::Provider::Anthropic,
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                },
                LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::EndTurn,
                    ),
                },
            ],
            ScriptedTurn::Fail(reason) => {
                return Box::pin(futures::stream::iter(vec![Err(LlmError::InvalidRequest {
                    message: reason,
                })]));
            }
            ScriptedTurn::Gated(gate, text) => {
                let model = request.model.clone();
                let released = async move {
                    // Subscribe before announcing entry, so an `open` woken
                    // by the announcement is always seen.
                    let mut rx = gate.receiver();
                    gate.note_entered();
                    while !*rx.borrow_and_update() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                    vec![
                        LlmEvent::TextDelta {
                            delta: text,
                            meta: None,
                        },
                        LlmEvent::UsageUpdate {
                            usage: meerkat_core::TurnUsage::host_declared(
                                meerkat_core::Provider::Anthropic,
                                &model,
                                meerkat_core::Usage::default(),
                            ),
                        },
                        LlmEvent::Done {
                            outcome: meerkat_client::LlmDoneOutcome::success(
                                meerkat_core::StopReason::EndTurn,
                            ),
                        },
                    ]
                };
                return Box::pin(futures::StreamExt::flat_map(
                    futures::stream::once(released),
                    |events| futures::stream::iter(events.into_iter().map(Ok)),
                ));
            }
            ScriptedTurn::GatedFail(gate, reason) => {
                let released = async move {
                    // Subscribe before announcing entry, so an `open` woken
                    // by the announcement is always seen.
                    let mut rx = gate.receiver();
                    gate.note_entered();
                    while !*rx.borrow_and_update() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                    Err(LlmError::InvalidRequest { message: reason })
                };
                return Box::pin(futures::stream::once(released));
            }
        };
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// Concatenated user-channel text of a request.
pub fn user_text(request: &LlmRequest) -> String {
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            meerkat_core::Message::User(user) => Some(user.text_content()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Text of the last user-channel message in a request.
pub fn last_user_text(request: &LlmRequest) -> String {
    request
        .messages
        .iter()
        .rev()
        .find_map(|message| match message {
            meerkat_core::Message::User(user) => Some(user.text_content()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The council role named by a round prompt ("You are '<role>'").
pub fn role_in_request(request: &LlmRequest) -> Option<String> {
    let haystack = user_text(request);
    let marker = "You are '";
    let start = haystack.rfind(marker)? + marker.len();
    let rest = &haystack[start..];
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

// ===========================================================================
// Real session service + MobMcpState
// ===========================================================================

/// How a fixture's mob state gets its runtime adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixtureRuntime {
    /// Whatever `MobMcpState::new` derives from the session service.
    DerivedFromService,
    /// The runtime-backed composition product surfaces use.
    RuntimeBacked,
    /// [`Self::RuntimeBacked`], with every member build waiting for its MCP
    /// servers to finish connecting before its first turn.
    RuntimeBackedWaitingForMcp,
    /// [`Self::RuntimeBacked`], with a delivery owner that also retries
    /// blocked rows on the continuation bindings' source hint.
    RuntimeBackedWithSourceHints,
    /// No explicitly supplied adapter; the session service supplies its owner.
    ImplicitOnly,
}

pub struct CouncilFixture {
    /// Per-fixture identity scope.
    ///
    /// Every mob id, council id, and therefore every derived comms peer name
    /// is scoped by this, so two tests running CONCURRENTLY in one process can
    /// never collide on a process-global inproc route. The suite is parallel
    /// safe by construction, not by a serializing lock.
    pub scope: String,
    pub state: Arc<MobMcpState>,
    pub service: Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
    pub runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    /// Present for runtime-backed fixtures ([`CouncilFixture::new_runtime_backed`]).
    pub runtime_adapter: Option<Arc<meerkat_runtime::MeerkatMachine>>,
    /// The continuation owner of fixtures with a runtime, bound to `state`
    /// (and to every [`CouncilFixture::restart_state`]).
    pub continuations: Option<FixtureContinuations>,
    pub calls: Arc<AtomicUsize>,
    pub root: std::path::PathBuf,
    // A cross-process fixture borrows its directory from the parent test.
    _owned_temp: Option<tempfile::TempDir>,
}

/// The factory builder and durable session store every fixture service
/// composes over (scripted provider, JSONL session store).
fn fixture_builder(
    root: &std::path::Path,
    client: Arc<dyn LlmClient>,
) -> (
    meerkat::FactoryAgentBuilder,
    Arc<meerkat_store::JsonlStore>,
    std::path::PathBuf,
) {
    fixture_builder_with_config(root, client, meerkat::Config::default())
}

/// [`fixture_builder`] whose builds read `config` as the realm's config.
fn fixture_builder_with_config(
    root: &std::path::Path,
    client: Arc<dyn LlmClient>,
    config: meerkat::Config,
) -> (
    meerkat::FactoryAgentBuilder,
    Arc<meerkat_store::JsonlStore>,
    std::path::PathBuf,
) {
    fixture_builder_with_optional_client(root, Some(client), config)
}

/// [`fixture_builder_with_config`] with no client override when `client` is
/// `None`: every build, and every in-place identity switch, then builds its
/// LLM client from `config` (its realm bindings and self-hosted servers), as
/// production does.
fn fixture_builder_with_optional_client(
    root: &std::path::Path,
    client: Option<Arc<dyn LlmClient>>,
    config: meerkat::Config,
) -> (
    meerkat::FactoryAgentBuilder,
    Arc<meerkat_store::JsonlStore>,
    std::path::PathBuf,
) {
    let project_root = root.join("project-root");
    let context_root = root.join("context-root");
    for dir in [&project_root, &context_root] {
        std::fs::create_dir_all(dir).expect("create project/context root");
        std::fs::write(
            dir.join("AGENTS.md"),
            "# Temporary council fixture\n\nDeterministic scripted harness.\n",
        )
        .expect("write AGENTS.md");
    }
    let factory = meerkat::AgentFactory::new(root.join("factory-store"))
        .user_config_root(root.join("user-config"))
        .runtime_root(root.join("runtime-root"))
        .project_root(project_root.clone())
        .context_root(context_root)
        .builtins(false)
        .comms(true);
    let mut builder = meerkat::FactoryAgentBuilder::new(factory, config);
    builder.default_llm_client = client;
    let store = Arc::new(meerkat_store::JsonlStore::new(root.join("sessions-jsonl")));
    builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(store.clone())));
    (builder, store, project_root)
}

fn event_projection(
    service: meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>,
    project_root: &std::path::Path,
) -> meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder> {
    service.with_event_projection(
        Arc::new(meerkat_session::event_store::FileEventStore::new(
            project_root.join(".rkat").join("events"),
        )),
        Arc::new(meerkat_session::projector::SessionProjector::new(
            project_root.join(".rkat"),
        )),
    )
}

fn persistent_service(
    root: &std::path::Path,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    client: Arc<dyn LlmClient>,
) -> Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>> {
    persistent_service_with_mob_tools_slot(root, runtime_store, client).0
}

/// The service's slot for the default mob tools factory, which a surface
/// fills once its mob state exists (as `wire_mob_tools` does).
type MobToolsSlot = Arc<std::sync::RwLock<Option<Arc<dyn meerkat_core::service::MobToolsFactory>>>>;

/// [`persistent_service`] with its mob-tools slot.
fn persistent_service_with_mob_tools_slot(
    root: &std::path::Path,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    client: Arc<dyn LlmClient>,
) -> (
    Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
    MobToolsSlot,
) {
    let (builder, store, project_root) = fixture_builder(root, client);
    let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let store_dyn: Arc<dyn meerkat::SessionStore> = store;
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::default());
    let service = Arc::new(event_projection(
        meerkat_session::PersistentSessionService::new(
            builder,
            32,
            store_dyn,
            runtime_store,
            blob_store,
        ),
        &project_root,
    ));
    (service, mob_tools_slot)
}

/// Where a host submits detached completions: a runtime delivery inbox over
/// the fixture's runtime store, drained by a delivery owner armed the way the
/// product surfaces arm theirs, and the continuation services it resolves
/// through.
#[derive(Clone)]
pub struct FixtureContinuations {
    pub inbox: meerkat_runtime::RuntimeDeliveryInbox,
    pub bindings: Arc<meerkat::ContinuationHostBindings>,
    /// The armed delivery owner's pass reports.
    pub passes: tokio::sync::watch::Receiver<meerkat::RuntimeDeliveryPass>,
    /// The generation of the state that holds the bindings now: a restarted
    /// state takes them over from it, as a host that rebuilds its mob state
    /// does.
    holder: Arc<std::sync::Mutex<Option<meerkat::ContinuationBindingGeneration>>>,
}

impl FixtureContinuations {
    /// Arm a delivery owner for `service` and `runtime` over `runtime_store`.
    fn arm(
        service: &Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
        runtime: &Arc<meerkat_runtime::MeerkatMachine>,
        runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
        source_hints: bool,
    ) -> Self {
        Self::arm_over(
            service,
            runtime,
            meerkat_runtime::RuntimeDeliveryInbox::new(runtime_store),
            source_hints,
        )
    }

    /// Arm a delivery owner for any session `service` and its `runtime` over
    /// `inbox`, the way the product surfaces arm theirs. With `source_hints`
    /// it also retries blocked rows when the bindings announce a source
    /// change ([`meerkat::ContinuationHostBindings::source_custody_changed`]),
    /// as the RPC host's owner does.
    pub fn arm_over<S>(
        service: &Arc<S>,
        runtime: &Arc<meerkat_runtime::MeerkatMachine>,
        inbox: meerkat_runtime::RuntimeDeliveryInbox,
        source_hints: bool,
    ) -> Self
    where
        S: meerkat_core::service::SessionServiceControlExt + Send + Sync + 'static,
    {
        let bindings = Arc::new(meerkat::ContinuationHostBindings::default());
        if source_hints {
            // A product host gets this install from its persistence bundle,
            // which makes it for the runtime it builds: the runtime then
            // tells these bindings each time it, or a host of its sessions,
            // changes a fact a blocked delivery waits on without a run.
            bindings.announce_runless_input_terminals_of(runtime);
        }
        let job_store: Arc<dyn meerkat::DetachedJobStore> =
            Arc::new(meerkat::MemoryDetachedJobStore::new());
        let host = Arc::new(
            meerkat::surface::SessionServiceDeliveryHost::new(
                service,
                runtime,
                meerkat::DetachedJobService::new(Arc::clone(&job_store)),
                None,
            )
            .with_continuation_bindings(Arc::clone(&bindings)),
        );
        let mut owner = meerkat::RuntimeDeliveryOwner::new(job_store, inbox.clone())
            .with_attachment_commits(runtime.subscribe_attachment_commits())
            .with_run_settlements(runtime.subscribe_run_settlements());
        if source_hints {
            owner = owner.with_source_changes(bindings.subscribe_source_changes());
        }
        let owner = owner.arm(host).expect("arm the fixture's delivery owner");
        let passes = owner.subscribe_passes();
        owner.detach();
        Self {
            inbox,
            bindings,
            passes,
            holder: Arc::default(),
        }
    }

    /// Bind `state` as the host's continuation owner, taking the bindings
    /// over from the state that holds them (a state without a runtime binds
    /// nothing).
    pub fn bind(&self, state: &Arc<MobMcpState>) {
        let mut holder = self.holder.lock().expect("binding holder");
        let bound = match *holder {
            None => state.bind_continuations(self.inbox.clone(), &self.bindings),
            Some(replaced) => {
                state.rebind_continuations(replaced, self.inbox.clone(), &self.bindings)
            }
        };
        match bound {
            Ok(()) => *holder = state.continuation_binding_generation(),
            Err(meerkat_mob_mcp::BindContinuationsError::NoRuntime) => {}
            Err(error) => panic!("bind the fixture's continuations: {error}"),
        }
    }
}

/// The first pass report of a delivery owner that satisfies `predicate`
/// (the current one included), within a bound; it panics with the last
/// report when none does.
pub async fn wait_for_pass(
    passes: &mut tokio::sync::watch::Receiver<meerkat::RuntimeDeliveryPass>,
    what: &str,
    predicate: impl FnMut(&meerkat::RuntimeDeliveryPass) -> bool,
) -> meerkat::RuntimeDeliveryPass {
    let reached = tokio::time::timeout(
        std::time::Duration::from_mins(1),
        passes.wait_for(predicate),
    )
    .await
    .map(|pass| pass.map(|pass| pass.clone()));
    match reached {
        Ok(Ok(pass)) => pass,
        Ok(Err(_)) => panic!("the owner's pass channel closed before: {what}"),
        Err(_) => {
            let last = passes.borrow().clone();
            panic!("the delivery owner never reached: {what}; last pass {last:?}")
        }
    }
}

/// The runtime-backed composition product surfaces use: members run through
/// a `MeerkatMachine`, which is also what admits detached completions.
fn runtime_backed_service(
    root: &std::path::Path,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    client: Arc<dyn LlmClient>,
    wait_for_mcp: bool,
) -> (
    Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
    Arc<meerkat_runtime::MeerkatMachine>,
) {
    let (mut builder, store, project_root) = fixture_builder(root, client);
    builder.wait_for_mcp = wait_for_mcp;
    let store_dyn: Arc<dyn meerkat::SessionStore> = store;
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::default());
    let (service, runtime) = meerkat::surface::build_runtime_backed_service(
        builder,
        32,
        meerkat::PersistenceBundle::new(store_dyn, runtime_store, blob_store)
            .expect("construct runtime authority"),
    )
    .expect("compose the runtime-backed service");
    (Arc::new(event_projection(service, &project_root)), runtime)
}

/// The production runtime-backed composition with the agent mob tools wired
/// the way `wire_mob_tools` wires them, after `configure` has shaped the mob
/// state: every member mounting the `mob` family gets the real agent mob
/// tools with its own parent tool scope, so a member's model turn can
/// `delegate` or `mob_spawn_member` exactly as in production.
pub fn agent_mob_tools_state(
    root: &std::path::Path,
    client: Arc<dyn LlmClient>,
    configure: impl FnOnce(MobMcpState) -> MobMcpState,
) -> Arc<MobMcpState> {
    let (builder, store, _project_root) = fixture_builder(root, client);
    agent_mob_tools_state_over(builder, store, configure)
}

/// [`agent_mob_tools_state`] whose builds read `config` as the realm's
/// config (its `[models.<id>]` entries, for one).
pub fn agent_mob_tools_state_with_config(
    root: &std::path::Path,
    client: Arc<dyn LlmClient>,
    config: meerkat::Config,
    configure: impl FnOnce(MobMcpState) -> MobMcpState,
) -> Arc<MobMcpState> {
    let (builder, store, _project_root) = fixture_builder_with_config(root, client, config);
    agent_mob_tools_state_over(builder, store, configure)
}

/// [`agent_mob_tools_state`] with no LLM client override: builds and
/// in-place identity switches build their clients from `config`, so a test
/// observes the provider requests on the endpoints `config` names. The
/// mob state carries an in-memory WorkGraph service, so a helper whose build
/// resolves WorkGraph on (a `minimal` delegate does) gets its namespace grant.
pub fn agent_mob_tools_state_on_configured_providers(
    root: &std::path::Path,
    config: meerkat::Config,
) -> Arc<MobMcpState> {
    let (builder, store, _project_root) = fixture_builder_with_optional_client(root, None, config);
    let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let store_dyn: Arc<dyn meerkat::SessionStore> = store;
    // In-place identity switches need the session-LLM reconfigure host,
    // which this composition installs as every product surface does.
    let (service, runtime) =
        meerkat::surface::build_runtime_backed_service_with_default_reconfigure_host(
            builder,
            32,
            meerkat::PersistenceBundle::new(
                store_dyn,
                Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                Arc::new(meerkat_store::MemoryBlobStore::default()),
            )
            .expect("persistence bundle"),
            root.join("reconfigure-config-state.json"),
        )
        .expect("compose the runtime-backed service");
    let state = Arc::new(
        MobMcpState::new_with_runtime_adapter(service, Some(runtime), MobControlPrincipal::Owner)
            .expect("mob state")
            .with_workgraph_service(Some(meerkat::WorkGraphService::new(Arc::new(
                meerkat::MemoryWorkGraphStore::new(),
            )))),
    );
    *mob_tools_slot
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(
        meerkat_mob_mcp::AgentMobToolSurfaceFactory::new(Arc::clone(&state)),
    ));
    state
}

/// The runtime-backed composition of [`agent_mob_tools_state`] over `builder`.
fn agent_mob_tools_state_over(
    builder: meerkat::FactoryAgentBuilder,
    store: Arc<meerkat_store::JsonlStore>,
    configure: impl FnOnce(MobMcpState) -> MobMcpState,
) -> Arc<MobMcpState> {
    let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let store_dyn: Arc<dyn meerkat::SessionStore> = store;
    let (service, runtime) = meerkat::surface::build_runtime_backed_service(
        builder,
        32,
        meerkat::PersistenceBundle::new(
            store_dyn,
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            Arc::new(meerkat_store::MemoryBlobStore::default()),
        )
        .expect("persistence bundle"),
    )
    .expect("compose the runtime-backed service");
    let state = Arc::new(configure(
        MobMcpState::new_with_runtime_adapter(
            Arc::new(service),
            Some(runtime),
            MobControlPrincipal::Owner,
        )
        .expect("mob state"),
    ));
    *mob_tools_slot
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(
        meerkat_mob_mcp::AgentMobToolSurfaceFactory::new(Arc::clone(&state)),
    ));
    state
}

/// [`agent_mob_tools_state`] over the in-memory (ephemeral) session service
/// instead of the persistent one, with the service's own runtime machine.
pub fn agent_mob_tools_state_ephemeral(
    root: &std::path::Path,
    client: Arc<dyn LlmClient>,
    configure: impl FnOnce(MobMcpState) -> MobMcpState,
) -> Arc<MobMcpState> {
    let (builder, _store, _project_root) = fixture_builder(root, client);
    let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let service = Arc::new(meerkat::surface::build_embedded_service_from_builder(
        builder, 32,
    ));
    let runtime = meerkat_mob::MobSessionService::acquire_runtime_adapter(service.as_ref(), None)
        .expect("acquire the ephemeral service's runtime machine");
    let state = Arc::new(configure(
        MobMcpState::new_with_runtime_adapter(service, runtime, MobControlPrincipal::Owner)
            .expect("mob state"),
    ));
    *mob_tools_slot
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(
        meerkat_mob_mcp::AgentMobToolSurfaceFactory::new(Arc::clone(&state)),
    ));
    state
}

impl CouncilFixture {
    /// Build a fixture with an explicitly rooted durable realm custody.
    pub fn new(script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static) -> Self {
        Self::new_with(script, |state, _root| state)
    }

    /// [`Self::new`] with a chance to inject custom durable stores BEFORE the
    /// persistent root is installed (a caller-supplied store is never replaced
    /// by the root's default upgrade).
    pub fn new_with(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) -> Self {
        Self::build(script, customize, FixtureRuntime::DerivedFromService, None)
    }

    /// A fixture over the runtime-backed composition product surfaces use
    /// (RPC, REST, keep-alive CLI): members run through a `MeerkatMachine`,
    /// which is what admits detached `fork_off` / `council` completions.
    pub fn new_runtime_backed(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            script,
            |state, _root| state,
            FixtureRuntime::RuntimeBacked,
            None,
        )
    }

    /// [`Self::new_runtime_backed`], with every member build waiting for its
    /// MCP servers to finish connecting before its first turn, so a member's
    /// first model request already carries its MCP tools.
    pub fn new_runtime_backed_waiting_for_mcp(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            script,
            |state, _root| state,
            FixtureRuntime::RuntimeBackedWaitingForMcp,
            None,
        )
    }

    /// [`Self::new_runtime_backed`] with [`Self::new_with`]'s customization.
    pub fn new_runtime_backed_with(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) -> Self {
        Self::build(script, customize, FixtureRuntime::RuntimeBacked, None)
    }

    /// A fixture that passes no explicit runtime adapter to the mob state.
    /// The persistent session service supplies its actual execution owner.
    pub fn new_with_implicit_runtime_adapter(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            script,
            |state, _root| state,
            FixtureRuntime::ImplicitOnly,
            None,
        )
    }

    /// [`Self::new`] over a caller-supplied runtime store (for example one
    /// that can hold a session's durable boundary commit).
    pub fn new_with_runtime_store(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    ) -> Self {
        Self::build(
            script,
            |state, _root| state,
            FixtureRuntime::DerivedFromService,
            Some(runtime_store),
        )
    }

    /// [`Self::new_runtime_backed`] over a caller-supplied runtime store.
    pub fn new_runtime_backed_with_runtime_store(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    ) -> Self {
        Self::build(
            script,
            |state, _root| state,
            FixtureRuntime::RuntimeBacked,
            Some(runtime_store),
        )
    }

    /// [`Self::new_runtime_backed_with_runtime_store`] whose delivery owner
    /// also retries blocked rows when the continuation bindings announce a
    /// source change, as the RPC host's owner does.
    pub fn new_runtime_backed_with_source_hints(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    ) -> Self {
        Self::build(
            script,
            |state, _root| state,
            FixtureRuntime::RuntimeBackedWithSourceHints,
            Some(runtime_store),
        )
    }

    fn build(
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
        runtime: FixtureRuntime,
        runtime_store: Option<Arc<dyn meerkat_runtime::RuntimeStore>>,
    ) -> Self {
        let temp = tempfile::tempdir().expect("council temp dir");
        Self::build_at(
            temp.path().to_path_buf(),
            Some(temp),
            script,
            customize,
            runtime,
            runtime_store.unwrap_or_else(|| Arc::new(meerkat_runtime::InMemoryRuntimeStore::new())),
        )
    }

    /// Both process lifetimes use the same JSONL content store, WholeBlob
    /// SQLite runtime authority and council custody. The parent owns `root`.
    pub(super) fn open_on_disk(
        root: &std::path::Path,
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
    ) -> Self {
        let store =
            meerkat_runtime::SqliteRuntimeStore::new_whole_blob(root.join("runtime.sqlite3"))
                .expect("open the council fixture's runtime store");
        Self::build_at(
            root.to_owned(),
            None,
            script,
            |state, _root| state,
            FixtureRuntime::RuntimeBacked,
            Arc::new(store),
        )
    }

    fn build_at(
        root: std::path::PathBuf,
        owned_temp: Option<tempfile::TempDir>,
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
        runtime: FixtureRuntime,
        runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    ) -> Self {
        let scope = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        let client = Arc::new(ScriptedCouncilClient::new(script));
        let calls = client.calls();
        let (service, runtime_adapter) = if matches!(
            runtime,
            FixtureRuntime::RuntimeBacked
                | FixtureRuntime::RuntimeBackedWaitingForMcp
                | FixtureRuntime::RuntimeBackedWithSourceHints
        ) {
            let (service, runtime) = runtime_backed_service(
                &root,
                runtime_store.clone(),
                client,
                runtime == FixtureRuntime::RuntimeBackedWaitingForMcp,
            );
            (service, Some(runtime))
        } else {
            (
                persistent_service(&root, runtime_store.clone(), client),
                None,
            )
        };
        let state_root = root.join("state");
        let state = if runtime == FixtureRuntime::ImplicitOnly {
            MobMcpState::new_with_runtime_adapter(service.clone(), None, MobControlPrincipal::Owner)
                .expect("construct runtime authority")
        } else {
            Self::state_over(&service, runtime_adapter.as_ref())
        };
        let state = customize(state, &state_root);
        let state = state
            .try_with_persistent_storage_root(Some(state_root))
            .expect("open rooted council + capability custody")
            .into_shared();
        // Every fixture whose mob state has a runtime gets a delivery owner,
        // as the product surfaces arm one, so detached completions apply.
        let delivery_runtime = runtime_adapter.clone().or_else(|| {
            state
                .session_service()
                .acquire_runtime_adapter(None)
                .ok()
                .flatten()
        });
        let source_hints = runtime == FixtureRuntime::RuntimeBackedWithSourceHints;
        let continuations = delivery_runtime.map(|machine| {
            FixtureContinuations::arm(&service, &machine, runtime_store.clone(), source_hints)
        });
        if let Some(continuations) = &continuations {
            continuations.bind(&state);
        }
        Self {
            scope,
            state,
            service,
            runtime_store,
            runtime_adapter,
            continuations,
            calls,
            root,
            _owned_temp: owned_temp,
        }
    }

    /// The mob state over `service`: the explicit runtime adapter of a
    /// runtime-backed fixture, or whatever `MobMcpState::new` derives from
    /// the service otherwise.
    fn state_over(
        service: &Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
        runtime_adapter: Option<&Arc<meerkat_runtime::MeerkatMachine>>,
    ) -> MobMcpState {
        match runtime_adapter {
            Some(runtime) => MobMcpState::new_with_runtime_adapter(
                service.clone(),
                Some(Arc::clone(runtime)),
                MobControlPrincipal::Owner,
            )
            .expect("construct runtime authority"),
            None => MobMcpState::new(service.clone(), MobControlPrincipal::Owner)
                .expect("construct runtime authority"),
        }
    }

    /// This fixture's unique source mob id.
    pub fn source_mob_id(&self) -> MobId {
        MobId::from(format!("council-source-{}", self.scope))
    }

    /// A council id scoped to this fixture.
    pub fn council_id(&self, label: &str) -> TemporaryCouncilId {
        TemporaryCouncilId::new(format!("{label}-{}", self.scope)).expect("canonical council id")
    }

    /// Create this fixture's source mob and seat `members` as real local,
    /// turn-driven members.
    pub async fn seed_source_mob(&self, members: &[&str]) {
        self.seed_source_mob_with_description(members, "council participant")
            .await;
    }

    /// [`Self::seed_source_mob`] with an explicit peer description, which lands
    /// in the source member's own system prompt and is therefore inherited by
    /// every fork taken from it.
    pub async fn seed_source_mob_with_description(&self, members: &[&str], description: &str) {
        let mob_id = self.source_mob_id();
        self.seed_source_mob_from(
            council_definition_with_description(mob_id.as_str(), description),
            members,
        )
        .await;
    }

    /// [`Self::seed_source_mob`] from an explicit definition.
    pub async fn seed_source_mob_from(&self, definition: MobDefinition, members: &[&str]) {
        let mob_id = self.source_mob_id();
        self.state
            .mob_create_definition(definition)
            .await
            .expect("create source mob");
        for member in members {
            self.state
                .mob_spawn(
                    &mob_id,
                    ProfileName::from("participant"),
                    identity(member),
                    // Turn-driven: an autonomous kickoff turn would make
                    // provider-call counts non-deterministic.
                    Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                    Some(MobBackendKind::Session),
                    None,
                )
                .await
                .unwrap_or_else(|error| panic!("spawn source member {member}: {error}"));
        }
    }

    /// Destroy every mob this fixture still owns.
    ///
    /// Called explicitly at the end of each test rather than left to process
    /// teardown: a live mob keeps its inproc comms routes registered, and the
    /// suite must not depend on the process exiting to release them.
    pub async fn teardown(&self) {
        let handles = self.state.mob_handles_snapshot().await.unwrap_or_default();
        for (mob_id, handle) in handles {
            if self.state.mob_destroy(&mob_id).await.is_err() {
                let _ = handle.shutdown().await;
            }
        }
    }

    /// Path of the explicitly rooted realm custody database this fixture uses.
    pub fn realm_custody_path(&self) -> std::path::PathBuf {
        MobMcpState::persistent_forked_participant_store_path(&self.root.join("state"))
    }

    /// Shut the fixture state's mobs down without destroying them, as a
    /// process that dies leaves them: their durable stores stay, and a
    /// restarted state restores them without meeting a live predecessor.
    pub async fn shut_down_predecessor(&self) {
        for (_, handle) in self.state.mob_handles_snapshot().await.unwrap_or_default() {
            handle
                .shutdown()
                .await
                .expect("shut the predecessor's mob down");
        }
    }

    /// Bind `state` (one a test built over this fixture's stores) as the
    /// host's continuation owner.
    pub fn bind_continuations(&self, state: &Arc<MobMcpState>) {
        if let Some(continuations) = &self.continuations {
            continuations.bind(state);
        }
    }

    /// Rebuild the state over the SAME durable stores, the way a restarted
    /// process would. The session service and runtime store are retained
    /// because replacing them would model data loss, not a cold restart.
    pub fn restart_state(&self) -> Arc<MobMcpState> {
        let state = Self::state_over(&self.service, self.runtime_adapter.as_ref())
            .try_with_persistent_storage_root(Some(self.root.join("state")))
            .expect("reopen rooted council + capability custody")
            .into_shared();
        if let Some(continuations) = &self.continuations {
            continuations.bind(&state);
        }
        state
    }

    /// [`Self::restart_state`] for a host that restores its mobs on demand:
    /// the restart takes a census of the mob stores and loads none of them
    /// until something addresses its mob.
    pub fn restart_state_on_demand(&self) -> Arc<MobMcpState> {
        self.restart_state_with(|state, _root| {
            state.with_mob_restore_policy(meerkat_mob_mcp::MobRestorePolicy::OnDemand)
        })
    }

    /// [`Self::restart_state`] with [`Self::new_with`]'s customization, for
    /// a host that composes its restarted state as it composed the first
    /// one (its default mob, its restore policy).
    #[allow(dead_code)]
    pub fn restart_state_with(
        &self,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) -> Arc<MobMcpState> {
        let state_root = self.root.join("state");
        let state = customize(
            Self::state_over(&self.service, self.runtime_adapter.as_ref()),
            &state_root,
        )
        .try_with_persistent_storage_root(Some(state_root))
        .expect("reopen rooted council + capability custody")
        .into_shared();
        if let Some(continuations) = &self.continuations {
            continuations.bind(&state);
        }
        state
    }

    /// Restart over the SAME durable stores with a FRESH session service, the
    /// way a restarted process comes back: the previous lifetime's mobs and
    /// sessions are shut down and no live actor survives, so a member returns
    /// only through the factory's resume path. `script` drives the new
    /// service's model and `customize` composes the new state (its policy
    /// registry, child policy and host tools), which may differ from the
    /// previous lifetime's. Not for runtime-backed fixtures.
    pub async fn restart_cold_with(
        &mut self,
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) {
        assert!(
            self.runtime_adapter.is_none(),
            "a cold restart of a runtime-backed fixture is not modelled here"
        );
        for (_, handle) in self.state.mob_handles_snapshot().await.unwrap_or_default() {
            handle
                .shutdown()
                .await
                .expect("shut the previous lifetime's mob down");
        }
        self.service
            .try_shutdown()
            .await
            .expect("shut the previous lifetime's sessions down");
        let client = Arc::new(ScriptedCouncilClient::new(script));
        self.calls = client.calls();
        self.service = persistent_service(&self.root, self.runtime_store.clone(), client);
        let state_root = self.root.join("state");
        self.state = customize(Self::state_over(&self.service, None), &state_root)
            .try_with_persistent_storage_root(Some(state_root))
            .expect("reopen rooted council + capability custody")
            .into_shared();
    }

    /// [`Self::restart_cold_with`] for a host one of whose mobs may have
    /// stopped on its own (its actor fail-stopped): what the shutdown of
    /// each mob answered is returned, not asserted.
    pub async fn restart_cold_reading_shutdowns_with(
        &mut self,
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) -> Vec<(MobId, Result<(), meerkat_mob::MobError>)> {
        assert!(
            self.runtime_adapter.is_none(),
            "a cold restart of a runtime-backed fixture is not modelled here"
        );
        let mut shutdowns = Vec::new();
        for (mob_id, handle) in self.state.mob_handles_snapshot().await.unwrap_or_default() {
            shutdowns.push((mob_id, handle.shutdown().await));
        }
        self.service
            .try_shutdown()
            .await
            .expect("shut the previous lifetime's sessions down");
        let client = Arc::new(ScriptedCouncilClient::new(script));
        self.calls = client.calls();
        self.service = persistent_service(&self.root, self.runtime_store.clone(), client);
        let state_root = self.root.join("state");
        self.state = customize(Self::state_over(&self.service, None), &state_root)
            .try_with_persistent_storage_root(Some(state_root))
            .expect("reopen rooted council + capability custody")
            .into_shared();
        shutdowns
    }

    /// [`Self::restart_cold_reading_shutdowns_with`] after a host that was
    /// ended by force: each mob of the previous lifetime is stopped as a
    /// crash stops it (no graceful shutdown: its durable work is kept, not
    /// terminalized), its sessions are shut down, and a fresh service and
    /// state come back over the same durable stores. What the forced stop
    /// of each mob answered is returned, not asserted: a mob whose actor
    /// had already stopped on its own answers an error.
    #[allow(dead_code)]
    pub async fn restart_cold_after_crash_reading_stops_with(
        &mut self,
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) -> Vec<(MobId, Result<(), meerkat_mob::MobError>)> {
        assert!(
            self.runtime_adapter.is_none(),
            "a cold restart of a runtime-backed fixture is not modelled here"
        );
        let mobs = self
            .state
            .mob_handles_snapshot()
            .await
            .expect("list the previous lifetime's mobs");
        let mut stops = Vec::new();
        for (mob_id, handle) in mobs {
            stops.push((
                mob_id,
                handle.crash_stop_preserving_durable_work_for_test().await,
            ));
        }
        self.service
            .try_shutdown()
            .await
            .expect("shut the previous lifetime's sessions down");
        let client = Arc::new(ScriptedCouncilClient::new(script));
        self.calls = client.calls();
        self.service = persistent_service(&self.root, self.runtime_store.clone(), client);
        let state_root = self.root.join("state");
        self.state = customize(Self::state_over(&self.service, None), &state_root)
            .try_with_persistent_storage_root(Some(state_root))
            .expect("reopen rooted council + capability custody")
            .into_shared();
        stops
    }

    /// [`Self::restart_cold_with`], with the new service's members mounting
    /// the real agent mob tools: its default mob-tools slot holds the
    /// generated `AgentMobToolSurfaceFactory` over the restarted state, as
    /// `wire_mob_tools` wires a product surface. A restored member that mounts
    /// the `mob` family builds its tools through that factory during restore.
    pub async fn restart_cold_with_agent_mob_tools(
        &mut self,
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) {
        assert!(
            self.runtime_adapter.is_none(),
            "a cold restart of a runtime-backed fixture is not modelled here"
        );
        for (_, handle) in self.state.mob_handles_snapshot().await.unwrap_or_default() {
            handle
                .shutdown()
                .await
                .expect("shut the previous lifetime's mob down");
        }
        self.service
            .try_shutdown()
            .await
            .expect("shut the previous lifetime's sessions down");
        let client = Arc::new(ScriptedCouncilClient::new(script));
        self.calls = client.calls();
        let (service, mob_tools_slot) =
            persistent_service_with_mob_tools_slot(&self.root, self.runtime_store.clone(), client);
        self.service = service;
        let state_root = self.root.join("state");
        self.state = customize(Self::state_over(&self.service, None), &state_root)
            .try_with_persistent_storage_root(Some(state_root))
            .expect("reopen rooted council + capability custody")
            .into_shared();
        *mob_tools_slot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(
            meerkat_mob_mcp::AgentMobToolSurfaceFactory::new(Arc::clone(&self.state)),
        ));
    }

    /// [`Self::restart_cold_with_agent_mob_tools`] after a host that died
    /// mid-run: the previous lifetime's mobs are stopped as a crash stops
    /// them (their durable active work is kept, not terminalized as a
    /// graceful shutdown would), its sessions are shut down, and a fresh
    /// service and state come back over the same durable stores.
    pub async fn restart_cold_after_crash_with_agent_mob_tools(
        &mut self,
        script: impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static,
        customize: impl FnOnce(MobMcpState, &std::path::Path) -> MobMcpState,
    ) {
        assert!(
            self.runtime_adapter.is_none(),
            "a cold restart of a runtime-backed fixture is not modelled here"
        );
        for (_, handle) in self.state.mob_handles_snapshot().await.unwrap_or_default() {
            handle
                .crash_stop_preserving_durable_work_for_test()
                .await
                .expect("crash-stop the previous lifetime's mob");
        }
        self.service
            .try_shutdown()
            .await
            .expect("shut the previous lifetime's sessions down");
        let client = Arc::new(ScriptedCouncilClient::new(script));
        self.calls = client.calls();
        let (service, mob_tools_slot) =
            persistent_service_with_mob_tools_slot(&self.root, self.runtime_store.clone(), client);
        self.service = service;
        let state_root = self.root.join("state");
        self.state = customize(Self::state_over(&self.service, None), &state_root)
            .try_with_persistent_storage_root(Some(state_root))
            .expect("reopen rooted council + capability custody")
            .into_shared();
        *mob_tools_slot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(
            meerkat_mob_mcp::AgentMobToolSurfaceFactory::new(Arc::clone(&self.state)),
        ));
    }

    /// A second session service over the SAME durable stores, with no live
    /// sessions of its own. A read through it sees only what was persisted,
    /// which is how a test distinguishes durable state from a live actor's
    /// memory.
    pub fn reopen_session_service(
        &self,
    ) -> Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>> {
        persistent_service(
            &self.root,
            self.runtime_store.clone(),
            Arc::new(ScriptedCouncilClient::new(|_| {
                ScriptedTurn::Fail("a reopened read-only service never runs turns".to_string())
            })),
        )
    }

    /// Age the persisted coordinator lease of `council_id` past its deadline.
    ///
    /// This is the ONE thing a test cannot get for free from a restarted
    /// process: real wall-clock time passing while the dead coordinator holds
    /// a lease. It rewrites only the lease deadline, so the takeover still
    /// goes through the machine's ordinary observed-expiry path.
    pub async fn expire_claim_lease(
        &self,
        store: &Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
        council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
    ) {
        let mut record = store
            .load(council_id)
            .await
            .expect("load the council record")
            .expect("the council record exists");
        record.claim_lease_expires_at = chrono::Utc::now() - chrono::Duration::seconds(1);
        store
            .commit(&record)
            .await
            .expect("age the coordinator lease");
    }

    pub fn provider_calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

// ===========================================================================
// Definitions
// ===========================================================================

pub fn participant_profile(description: &str) -> meerkat_mob::Profile {
    meerkat_mob::Profile {
        model_fallback: None,
        model: "claude-haiku-4-5-20251001".to_string(),
        provider: None,
        self_hosted_server_id: None,
        auth_binding: None,
        image_generation_provider: None,
        auto_compact_threshold: None,
        resume_overrides: Vec::new(),
        skills: Vec::new(),
        tools: meerkat_mob::ToolConfig {
            comms: true,
            ..meerkat_mob::ToolConfig::default()
        },
        peer_description: description.to_string(),
        external_addressable: false,
        backend: Some(meerkat_mob::MobBackendKind::Session),
        runtime_mode: meerkat_mob::MobRuntimeMode::AutonomousHost,
        max_inline_peer_notifications: None,
        output_schema: None,
        provider_params: None,
        durable: false,
    }
}

/// An explicit mob definition with a single `participant` profile.
pub fn council_definition(mob_id: &str) -> MobDefinition {
    council_definition_with_description(mob_id, "council participant")
}

/// [`council_definition`] with an explicit participant peer description.
pub fn council_definition_with_description(mob_id: &str, description: &str) -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        ProfileName::from("participant"),
        ProfileBinding::Inline(Box::new(participant_profile(description))),
    );
    let mut definition = MobDefinition::explicit(MobId::from(mob_id));
    definition.profiles = profiles;
    definition
}

pub fn identity(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

// ===========================================================================
// Fault-injection wrappers over the injectable durable seams
// ===========================================================================

/// A council store with an unavailable admission read or a single failed write.
///
/// This injects a fault at the DURABLE SEAM, not inside the coordinator: the
/// coordinator's own logic is fully exercised, and the resulting record is
/// exactly the shape a process crash leaves behind.
pub struct OneShotFailingCouncilStore {
    inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
    fault: CouncilCommitFault,
    commits: AtomicUsize,
    fired: std::sync::atomic::AtomicBool,
}

#[derive(Clone, Copy, Debug)]
pub enum CouncilCommitFault {
    AdmissionReadUnavailable,
    LostInsertAck,
    OtherInsert,
    BeforeCommit(usize),
    BeforeHostRelease,
    LostHostReleaseAck,
    BeforeCleanup,
    LostCleanupAck,
    LostSealAck,
}

impl OneShotFailingCouncilStore {
    pub fn new(
        inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
        fail_at_commit: usize,
    ) -> Self {
        Self::with_fault(inner, CouncilCommitFault::BeforeCommit(fail_at_commit))
    }

    pub fn with_fault(
        inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
        fault: CouncilCommitFault,
    ) -> Self {
        Self {
            inner,
            fault,
            commits: AtomicUsize::new(0),
            fired: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn fired(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl meerkat_mob::store::TemporaryCouncilStore for OneShotFailingCouncilStore {
    fn durability(&self) -> meerkat_mob::temporary_council::TemporaryCouncilStoreDurability {
        self.inner.durability()
    }

    async fn insert_new(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        if matches!(self.fault, CouncilCommitFault::OtherInsert)
            && !self.fired.swap(true, Ordering::SeqCst)
        {
            // A different coordinator inserts the same request first, with
            // its own binding. Leave the initial execution claim open.
            let mut other = record.clone();
            let session = meerkat_core::SessionId::new();
            other.convener = Some(
                meerkat_mob::temporary_council::TemporaryCouncilConvener::new(session.clone()),
            );
            other.detached_job = Some(
                meerkat_mob::temporary_council::TemporaryCouncilJobBinding::new(
                    "other-coordinator-job".to_owned(),
                    session,
                ),
            );
            self.inner.insert_new(&other).await?;
        }
        let inserted = self.inner.insert_new(record).await?;
        if matches!(self.fault, CouncilCommitFault::LostInsertAck)
            && !self.fired.swap(true, Ordering::SeqCst)
        {
            return Err(meerkat_mob::store::MobStoreError::WriteFailed(
                "lost council insert acknowledgment".into(),
            ));
        }
        Ok(inserted)
    }

    async fn load(
        &self,
        council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
    ) -> Result<Option<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        if matches!(self.fault, CouncilCommitFault::AdmissionReadUnavailable) {
            self.fired.store(true, Ordering::SeqCst);
            return Err(meerkat_mob::store::MobStoreError::ReadFailed(
                "council admission read unavailable".into(),
            ));
        }
        self.inner.load(council_id).await
    }

    async fn commit(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        let index = self.commits.fetch_add(1, Ordering::SeqCst);
        let (inject, commit_first) = match self.fault {
            CouncilCommitFault::AdmissionReadUnavailable
            | CouncilCommitFault::OtherInsert
            | CouncilCommitFault::LostInsertAck => (false, false),
            CouncilCommitFault::BeforeCommit(at) => (index == at, false),
            CouncilCommitFault::BeforeHostRelease | CouncilCommitFault::LostHostReleaseAck => (
                record.participants.iter().any(|p| p.host_release.is_some()),
                matches!(self.fault, CouncilCommitFault::LostHostReleaseAck),
            ),
            CouncilCommitFault::BeforeCleanup => (record.cleanup.is_some(), false),
            CouncilCommitFault::LostCleanupAck => (record.cleanup.is_some(), true),
            CouncilCommitFault::LostSealAck => (record.result.is_some(), true),
        };
        if inject && !self.fired.swap(true, Ordering::SeqCst) {
            if commit_first {
                self.inner.commit(record).await?;
            }
            return Err(meerkat_mob::store::MobStoreError::WriteFailed(
                "injected council custody write fault".to_string(),
            ));
        }
        self.inner.commit(record).await
    }

    async fn list_all(
        &self,
    ) -> Result<Vec<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.list_all().await
    }
}

/// Persists an ambiguous capability custody record, then pauses before
/// panicking the coordinator task. This models a lost durable-store completion
/// followed by process death, while giving an integration test one deterministic
/// point to remove the source mob before supervised recovery begins.
pub struct AmbiguousThenPanicCouncilStore {
    inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
    fail_at_commit: usize,
    commits: AtomicUsize,
    gate: Arc<TurnGate>,
}

impl AmbiguousThenPanicCouncilStore {
    pub fn new(
        inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
        fail_at_commit: usize,
        gate: Arc<TurnGate>,
    ) -> Self {
        Self {
            inner,
            fail_at_commit,
            commits: AtomicUsize::new(0),
            gate,
        }
    }
}

#[async_trait::async_trait]
impl meerkat_mob::store::TemporaryCouncilStore for AmbiguousThenPanicCouncilStore {
    fn durability(&self) -> meerkat_mob::temporary_council::TemporaryCouncilStoreDurability {
        self.inner.durability()
    }

    async fn insert_new(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        self.inner.insert_new(record).await
    }

    async fn load(
        &self,
        council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
    ) -> Result<Option<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.load(council_id).await
    }

    async fn commit(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        let index = self.commits.fetch_add(1, Ordering::SeqCst);
        if index == self.fail_at_commit {
            let _ = self.inner.commit(record).await?;
            return Err(meerkat_mob::store::MobStoreError::WriteFailed(
                "injected council custody completion loss".to_string(),
            ));
        }
        if index == self.fail_at_commit + 1 {
            let mut ambiguous = record.clone();
            ambiguous.revision = self
                .inner
                .load(&record.council_id)
                .await?
                .ok_or_else(|| {
                    meerkat_mob::store::MobStoreError::ReadFailed(
                        "injected custody record disappeared before ambiguity repair".to_string(),
                    )
                })?
                .revision;
            self.inner.commit(&ambiguous).await?;
            self.gate.wait().await;
            panic!("injected coordinator crash after ambiguous capability custody");
        }
        self.inner.commit(record).await
    }

    async fn list_all(
        &self,
    ) -> Result<Vec<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.list_all().await
    }
}

/// Holds a council's first custody commit until a gate opens, then commits
/// it unchanged.
///
/// The first commit is the execution claim: the convener's admission of its
/// source mobs has happened, and no participant is seated yet. A test that
/// waits for the gate then has one deterministic point between the two.
pub struct GatedClaimCouncilStore {
    inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
    commits: AtomicUsize,
    gate: Arc<TurnGate>,
}

impl GatedClaimCouncilStore {
    pub fn new(
        inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
        gate: Arc<TurnGate>,
    ) -> Self {
        Self {
            inner,
            commits: AtomicUsize::new(0),
            gate,
        }
    }
}

#[async_trait::async_trait]
impl meerkat_mob::store::TemporaryCouncilStore for GatedClaimCouncilStore {
    fn durability(&self) -> meerkat_mob::temporary_council::TemporaryCouncilStoreDurability {
        self.inner.durability()
    }

    async fn insert_new(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        self.inner.insert_new(record).await
    }

    async fn load(
        &self,
        council_id: &meerkat_mob::temporary_council::TemporaryCouncilId,
    ) -> Result<Option<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.load(council_id).await
    }

    async fn commit(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        if self.commits.fetch_add(1, Ordering::SeqCst) == 0 {
            self.gate.wait().await;
        }
        self.inner.commit(record).await
    }

    async fn list_all(
        &self,
    ) -> Result<Vec<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.list_all().await
    }
}

/// A capability store with three independent, precisely-placed fault knobs.
///
/// * `request_id_failures` fails `load_by_request_id` for ACTIVATED records.
///   `usize::MAX` models the condition a HOST-owned capability creates: this
///   realm's custody simply never holds the owner's record.
/// * `capability_id_failures` fails `load_by_capability_id` for ACTIVATED
///   records belonging to `capability_id_fault_slot`, which is the exact
///   lookup an owner-side revocation performs. Gating on the slot keeps the
///   fault off the attach path, so the resulting cleanup debt is real and
///   lands where the test says it does.
/// * `reservation_failures` fails `insert_reserved`: the owner's create call
///   fails with an untyped store error before anything is reserved.
pub struct FlakyCapabilityStore {
    inner: Arc<dyn meerkat_mob::store::ForkedParticipantStore>,
    request_id_failures: AtomicUsize,
    capability_id_failures: AtomicUsize,
    capability_id_fault_slot: Option<String>,
    reservation_failures: AtomicUsize,
}

impl FlakyCapabilityStore {
    /// Fail `load_by_request_id` for activated records `failures` times.
    pub fn new(
        inner: Arc<dyn meerkat_mob::store::ForkedParticipantStore>,
        failures: usize,
    ) -> Self {
        Self {
            inner,
            request_id_failures: AtomicUsize::new(failures),
            capability_id_failures: AtomicUsize::new(0),
            capability_id_fault_slot: None,
            reservation_failures: AtomicUsize::new(0),
        }
    }

    /// Fail the owner-side revocation lookup for one participant slot suffix
    /// (for example `":p1"`) `failures` times.
    pub fn failing_revocation_lookup(
        inner: Arc<dyn meerkat_mob::store::ForkedParticipantStore>,
        slot_suffix: &str,
        failures: usize,
    ) -> Self {
        Self {
            inner,
            request_id_failures: AtomicUsize::new(0),
            capability_id_failures: AtomicUsize::new(failures),
            capability_id_fault_slot: Some(slot_suffix.to_string()),
            reservation_failures: AtomicUsize::new(0),
        }
    }

    /// Fail the owner's reservation write `failures` times, so a create call
    /// fails with an untyped store error.
    pub fn failing_reservation(
        inner: Arc<dyn meerkat_mob::store::ForkedParticipantStore>,
        failures: usize,
    ) -> Self {
        Self {
            inner,
            request_id_failures: AtomicUsize::new(0),
            capability_id_failures: AtomicUsize::new(0),
            capability_id_fault_slot: None,
            reservation_failures: AtomicUsize::new(failures),
        }
    }

    /// Inner store, for tests that need the exact bearer material.
    pub fn inner(&self) -> Arc<dyn meerkat_mob::store::ForkedParticipantStore> {
        self.inner.clone()
    }

    fn take(counter: &AtomicUsize) -> bool {
        counter
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                (remaining > 0).then(|| remaining.saturating_sub(1))
            })
            .is_ok()
    }
}

#[async_trait::async_trait]
impl meerkat_mob::store::ForkedParticipantStore for FlakyCapabilityStore {
    async fn insert_reserved(
        &self,
        record: &meerkat_mob::store::ForkedParticipantRecord,
    ) -> Result<meerkat_mob::store::ForkedParticipantRecord, meerkat_mob::store::MobStoreError>
    {
        if Self::take(&self.reservation_failures) {
            return Err(meerkat_mob::store::MobStoreError::WriteFailed(
                "injected capability reservation fault".to_string(),
            ));
        }
        self.inner.insert_reserved(record).await
    }

    async fn load_by_capability_id(
        &self,
        capability_id: &meerkat_mob::forked_participant::ForkedParticipantCapabilityId,
    ) -> Result<
        Option<meerkat_mob::store::ForkedParticipantRecord>,
        meerkat_mob::store::MobStoreError,
    > {
        let loaded = self.inner.load_by_capability_id(capability_id).await?;
        if let (Some(slot), Some(record)) =
            (self.capability_id_fault_slot.as_ref(), loaded.as_ref())
            && record.sidecar.capability_ref.is_some()
            && record.request_id.as_str().ends_with(slot.as_str())
            && Self::take(&self.capability_id_failures)
        {
            return Err(meerkat_mob::store::MobStoreError::ReadFailed(
                "injected owner-side revocation lookup fault".to_string(),
            ));
        }
        Ok(loaded)
    }

    async fn load_by_request_id(
        &self,
        request_id: &meerkat_mob::forked_participant::ForkedParticipantRequestId,
    ) -> Result<
        Option<meerkat_mob::store::ForkedParticipantRecord>,
        meerkat_mob::store::MobStoreError,
    > {
        let loaded = self.inner.load_by_request_id(request_id).await?;
        let activated = loaded
            .as_ref()
            .is_some_and(|record| record.sidecar.capability_ref.is_some());
        if activated && Self::take(&self.request_id_failures) {
            return Err(meerkat_mob::store::MobStoreError::ReadFailed(
                "injected capability custody read fault".to_string(),
            ));
        }
        Ok(loaded)
    }

    async fn load_by_fork_session_id(
        &self,
        fork_session_id: &meerkat_core::SessionId,
    ) -> Result<
        Option<meerkat_mob::store::ForkedParticipantRecord>,
        meerkat_mob::store::MobStoreError,
    > {
        self.inner.load_by_fork_session_id(fork_session_id).await
    }

    async fn load_exact(
        &self,
        capability: &meerkat_mob::forked_participant::ForkedParticipantRef,
    ) -> Result<meerkat_mob::store::ForkedParticipantRecord, meerkat_mob::store::MobStoreError>
    {
        self.inner.load_exact(capability).await
    }

    async fn commit(
        &self,
        record: &meerkat_mob::store::ForkedParticipantRecord,
    ) -> Result<meerkat_mob::store::ForkedParticipantRecord, meerkat_mob::store::MobStoreError>
    {
        self.inner.commit(record).await
    }

    async fn list_all(
        &self,
    ) -> Result<Vec<meerkat_mob::store::ForkedParticipantRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.list_all().await
    }
}

/// A council store that PANICS on one chosen commit.
///
/// Models an owned execution task that dies mid-flight without unwinding into
/// a typed error: the coordinator's watchers must still receive a typed
/// terminal, the single-flight registration must be released, and durable
/// recovery must still see the record.
pub struct PanicOnceCouncilStore {
    inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
    panic_at_commit: usize,
    commits: AtomicUsize,
    fired: std::sync::atomic::AtomicBool,
}

impl PanicOnceCouncilStore {
    pub fn new(
        inner: Arc<dyn meerkat_mob::store::TemporaryCouncilStore>,
        panic_at_commit: usize,
    ) -> Self {
        Self {
            inner,
            panic_at_commit,
            commits: AtomicUsize::new(0),
            fired: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn fired(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl meerkat_mob::store::TemporaryCouncilStore for PanicOnceCouncilStore {
    fn durability(&self) -> meerkat_mob::temporary_council::TemporaryCouncilStoreDurability {
        self.inner.durability()
    }

    async fn insert_new(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        self.inner.insert_new(record).await
    }

    async fn load(
        &self,
        council_id: &TemporaryCouncilId,
    ) -> Result<Option<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.load(council_id).await
    }

    async fn commit(
        &self,
        record: &meerkat_mob::store::TemporaryCouncilRecord,
    ) -> Result<meerkat_mob::store::TemporaryCouncilRecord, meerkat_mob::store::MobStoreError> {
        let index = self.commits.fetch_add(1, Ordering::SeqCst);
        if index == self.panic_at_commit && !self.fired.swap(true, Ordering::SeqCst) {
            panic!("injected council coordinator panic");
        }
        self.inner.commit(record).await
    }

    async fn list_all(
        &self,
    ) -> Result<Vec<meerkat_mob::store::TemporaryCouncilRecord>, meerkat_mob::store::MobStoreError>
    {
        self.inner.list_all().await
    }
}

/// Rendered provider requests, to count the turns that saw a completion
/// record.
#[derive(Clone, Default)]
pub struct SeenRequests(Arc<std::sync::Mutex<Vec<String>>>);

impl SeenRequests {
    pub fn record(&self, request: &LlmRequest) {
        self.0
            .lock()
            .unwrap()
            .push(format!("{:?}", request.messages));
    }

    /// Provider requests whose context held `marker`: with no later turn of
    /// the owner, the turns the completion record woke.
    pub fn turns_that_saw(&self, marker: &str) -> usize {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter(|rendered| rendered.contains(marker))
            .count()
    }
}

/// A host owner hook for these tests. A real host attaches the session's
/// executor the way its own next turn does (the RPC host uses
/// `SessionRuntime::ensure_runtime_executor`); this one stands in for that
/// by reviving the session through the mob that seats it, and counts the
/// calls.
pub struct MobBackedOwnerHost {
    handle: meerkat_mob::MobHandle,
    identity: AgentIdentity,
    calls: std::sync::atomic::AtomicUsize,
}

impl MobBackedOwnerHost {
    pub fn new(handle: meerkat_mob::MobHandle, identity: &str) -> Arc<Self> {
        Arc::new(Self {
            handle,
            identity: AgentIdentity::from(identity),
            calls: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    pub fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl meerkat_mob_mcp::DetachedOwnerHost for MobBackedOwnerHost {
    async fn ensure_owner_live(
        &self,
        _session_id: &meerkat_core::SessionId,
    ) -> Result<(), meerkat_mob_mcp::DetachedOwnerError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.handle
            .ensure_member_live(&self.identity)
            .await
            .map_err(|error| meerkat_mob_mcp::DetachedOwnerError::Failed {
                detail: error.to_string(),
            })
    }
}

/// Admit job `job_id`'s completion to `owner_session_id` the way a live
/// delivery admitted it before completions were continuations (and before a
/// crash or an upgrade): the `BackgroundJob` completion input under the
/// job's key (`{tool}:{job_id}`), straight into the runtime.
pub async fn admit_pre_upgrade_session_completion(
    runtime: &meerkat_runtime::MeerkatMachine,
    owner_session_id: &meerkat_core::SessionId,
    tool: &'static str,
    job_id: &str,
    status: meerkat_core::event::BackgroundJobTerminalStatus,
    outcome: serde_json::Value,
) -> Result<meerkat_mob_mcp::DetachedCompletionDelivered, String> {
    let notice = meerkat_mob_mcp::detached_completion_notice(tool, job_id, status, &outcome)
        .map_err(|error| error.to_string())?;
    let input = meerkat_runtime::Input::Prompt(
        meerkat_runtime::PromptInput::detached_job_completed(format!("{tool}:{job_id}"), notice),
    );
    match runtime
        .accept_input_with_completion(owner_session_id, input)
        .await
        .map_err(|error| error.to_string())?
    {
        (meerkat_runtime::AcceptOutcome::Accepted { .. }, _) => {
            Ok(meerkat_mob_mcp::DetachedCompletionDelivered::Delivered)
        }
        (meerkat_runtime::AcceptOutcome::Deduplicated { .. }, _) => {
            Ok(meerkat_mob_mcp::DetachedCompletionDelivered::AlreadyDelivered)
        }
        (outcome, _) => Err(format!("{outcome:?}")),
    }
}

/// [`admit_pre_upgrade_session_completion`] for an owner that is a member of
/// `owner`'s mob, revived through it when the runtime does not have it live.
#[allow(clippy::too_many_arguments)]
pub async fn admit_pre_upgrade_completion(
    runtime: &meerkat_runtime::MeerkatMachine,
    owner: &meerkat_mob::MobHandle,
    owner_identity: &AgentIdentity,
    owner_session_id: &meerkat_core::SessionId,
    tool: &'static str,
    job_id: &str,
    status: meerkat_core::event::BackgroundJobTerminalStatus,
    outcome: serde_json::Value,
) -> Result<meerkat_mob_mcp::DetachedCompletionDelivered, String> {
    if !runtime.contains_session(owner_session_id).await {
        owner
            .ensure_member_live(owner_identity)
            .await
            .map_err(|error| error.to_string())?;
    }
    admit_pre_upgrade_session_completion(runtime, owner_session_id, tool, job_id, status, outcome)
        .await
}
