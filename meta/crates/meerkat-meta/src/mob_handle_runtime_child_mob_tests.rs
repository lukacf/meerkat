//! Durable agent-created child mobs: the R1-R8 scenarios of the child-mob
//! persistence disposition that Meta owns.
//!
//! Two lifetimes in one process stand for a restart: the first runtime stands
//! its children down and is dropped, the second is composed over the same
//! state directory and must find the same child without recreating it.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use meerkat_client::{LlmDoneOutcome, LlmEvent};
use meerkat_core::types::{ContentInput, HandlingMode, ToolCallView, ToolDef, ToolResult};
use meerkat_core::{
    AgentToolDispatcher, ApplicationToolPolicyBinding, PolicyDigest, PolicyEvaluationProvenance,
    PolicyEvaluationSupervisorConfig, PolicyId, PolicyProviderGeneration, PolicyProviderId,
    PolicyRevision, StopReason, ToolConsequenceDenial, ToolConsequenceFailure,
    ToolConsequenceNarrowingPolicy, ToolConsequencePolicyRegistry, ToolConsequencePolicySnapshot,
    ToolConsequenceRequest, ToolConsequenceVerdict, ToolDispatchOutcome, ToolError,
};
use meerkat_mob::{AgentIdentity, BoundedResultSpec, MobId, MobRuntimeMode, WorkOrigin, WorkSpec};
use serde_json::json;

use super::*;
use crate::child_mob_storage::{ChildMobStorage, ChildMobStorageError, REALM_PROFILE_DATABASE};
use crate::storage_layout::MetaStorageLayout;

const DENIED: &str = "host_lookup";
const ALLOWED: &str = "host_echo";
const CHILD_WORKERS: [&str; 2] = ["worker-a", "worker-b"];
/// A member's native shutdown outcome while its unregister admission waits
/// on a held registration transaction (its settlement follows).
const ADMISSION_PENDING: &str =
    "UnregisterPending { stage: \"registration_transaction_admission\", ";
/// A member's native shutdown outcome while its admitted runtime unregister
/// is still running at the stand-down deadline (its settlement follows).
const UNREGISTER_PENDING: &str = "UnregisterPending { stage: \"shutdown_runtime_unregister\", ";

static NEXT_MOB: AtomicU64 = AtomicU64::new(0);

pub(super) fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", NEXT_MOB.fetch_add(1, Ordering::Relaxed))
}

// ---------------------------------------------------------------------------
// Host tools, host policy and a counting scripted model
// ---------------------------------------------------------------------------

/// Ordinary host tools offered to child mobs; records every call that reaches
/// the host.
struct HostTools(Arc<Mutex<Vec<String>>>);

#[async_trait]
impl AgentToolDispatcher for HostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        [DENIED, ALLOWED]
            .into_iter()
            .map(|name| {
                Arc::new(ToolDef::new(
                    name,
                    "Ordinary host tool.",
                    json!({"type": "object", "properties": {}}),
                ))
            })
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(call.name.to_string());
        Ok(ToolDispatchOutcome::sync_result(ToolResult::new(
            call.id.to_string(),
            "{}".to_string(),
            false,
        )))
    }

    fn capabilities(&self) -> meerkat_core::agent::DispatcherCapabilities {
        meerkat_core::agent::DispatcherCapabilities::default()
    }
}

/// A host policy that denies [`DENIED`] for every member it governs.
struct DenyOne;

impl ToolConsequencePolicySnapshot for DenyOne {
    fn provenance(&self) -> PolicyEvaluationProvenance {
        PolicyEvaluationProvenance {
            revision: PolicyRevision(1),
            digest: PolicyDigest::from_canonical_bytes(b"deny-one"),
        }
    }

    fn evaluate(&self, request: &ToolConsequenceRequest) -> ToolConsequenceVerdict {
        if request.tool_name.as_str() == DENIED {
            ToolConsequenceVerdict::Deny(ToolConsequenceDenial::new(
                "host_policy_denied",
                "the host policy denies this tool",
            ))
        } else {
            ToolConsequenceVerdict::Allow
        }
    }
}

struct HostProvider(PolicyProviderId);

impl ToolConsequenceNarrowingPolicy for HostProvider {
    fn provider_id(&self) -> &PolicyProviderId {
        &self.0
    }

    fn generation(&self) -> PolicyProviderGeneration {
        PolicyProviderGeneration(1)
    }

    fn snapshot(
        &self,
        _policy_id: &PolicyId,
    ) -> Result<Arc<dyn ToolConsequencePolicySnapshot>, ToolConsequenceFailure> {
        Ok(Arc::new(DenyOne))
    }
}

fn host_registry() -> Arc<ToolConsequencePolicyRegistry> {
    Arc::new(
        ToolConsequencePolicyRegistry::new(
            vec![Arc::new(HostProvider(
                PolicyProviderId::new("host").expect("provider id"),
            ))],
            PolicyEvaluationSupervisorConfig::default(),
            None,
        )
        .expect("host policy registry"),
    )
}

fn host_policy() -> ApplicationToolPolicyBinding {
    ApplicationToolPolicyBinding::Provider {
        provider_id: PolicyProviderId::new("host").expect("provider id"),
        policy_id: PolicyId::new("child-tools").expect("policy id"),
    }
}

/// Answers every turn with text, except an armed tool turn, which calls
/// [`DENIED`], then [`ALLOWED`], then answers. Counts every provider call, so
/// a restore that starts no turn is observable as an unchanged count.
#[derive(Default)]
struct ScriptedModel {
    calls: AtomicU64,
    tool_turn: AtomicBool,
    step: AtomicUsize,
    /// The newest message of every request, rendered, so a test can count the
    /// requests that carried one input.
    newest: Mutex<Vec<String>>,
}

impl ScriptedModel {
    fn arm_tool_turn(&self) {
        self.step.store(0, Ordering::SeqCst);
        self.tool_turn.store(true, Ordering::SeqCst);
    }

    fn calls(&self) -> u64 {
        self.calls.load(Ordering::SeqCst)
    }

    /// Requests whose newest message carries `marker`.
    fn requests_carrying(&self, marker: &str) -> usize {
        self.newest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|newest| newest.contains(marker))
            .count()
    }
}

#[async_trait]
impl LlmClient for ScriptedModel {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.newest
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(format!("{:?}", request.messages.last()));
        let tool_call = |id: &str, name: &str| LlmEvent::ToolCallComplete {
            id: id.to_string(),
            name: name.to_string(),
            args: json!({}),
            meta: None,
        };
        let text = |delta: &str| LlmEvent::TextDelta {
            delta: delta.to_string(),
            meta: None,
        };
        let (lead, stop_reason) = if self.tool_turn.load(Ordering::SeqCst) {
            match self.step.fetch_add(1, Ordering::SeqCst) {
                0 => (tool_call("call-denied", DENIED), StopReason::ToolUse),
                1 => (tool_call("call-allowed", ALLOWED), StopReason::ToolUse),
                _ => {
                    self.tool_turn.store(false, Ordering::SeqCst);
                    (text("done"), StopReason::EndTurn)
                }
            }
        } else {
            (text("ok"), StopReason::EndTurn)
        };
        let events = vec![
            Ok(lead),
            Ok(super::test_llm_usage::usage_event(
                request,
                Provider::OpenAI,
            )),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(stop_reason),
            }),
        ];
        Box::pin(futures::stream::iter(events))
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Runtime lifetimes over one durable state directory
// ---------------------------------------------------------------------------

/// What persists across lifetimes besides the state directory: the model and
/// the record of host tool calls.
pub(super) struct Host {
    model: Arc<ScriptedModel>,
    dispatched: Arc<Mutex<Vec<String>>>,
}

impl Host {
    pub(super) fn new() -> Self {
        Self {
            model: Arc::new(ScriptedModel::default()),
            dispatched: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

fn root_definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.coordinator]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\n[profiles.coordinator.tools]\ncomms = true\n"
    ))
    .expect("root definition")
}

fn child_definition(mob_id: &MobId) -> MobDefinition {
    serde_json::from_value(json!({
        "id": mob_id.to_string(),
        "profiles": { "worker": {
            "model": "gpt-5.5",
            "runtime_mode": "turn_driven",
            "tools": { "comms": true }
        } }
    }))
    .expect("child definition")
}

fn durable(dir: &Path) -> ChildMobStorage {
    ChildMobStorage::Durable(MetaStorageLayout::with_injected_roots(
        dir.to_path_buf(),
        None,
    ))
}

/// One runtime lifetime: the stock persistent composition over `dir`, with
/// persistent sessions, a persistent root mob, child-available host tools and
/// whatever `configure` selects.
pub(super) async fn lifetime(
    dir: &Path,
    mob_id: &str,
    host: &Host,
    configure: impl FnOnce(MobBootstrapSpec) -> MobBootstrapSpec,
) -> Result<MobRuntime, MobRuntimeError> {
    let spec = lifetime_spec(dir, mob_id, host, configure).await;
    Box::pin(MobRuntime::bootstrap(spec)).await
}

/// The spec of one runtime lifetime ([`lifetime`]), not bootstrapped yet.
async fn lifetime_spec(
    dir: &Path,
    mob_id: &str,
    host: &Host,
    configure: impl FnOnce(MobBootstrapSpec) -> MobBootstrapSpec,
) -> MobBootstrapSpec {
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("root mob storage");
    let tools: Arc<dyn meerkat_core::AgentToolDispatcher> =
        Arc::new(HostTools(Arc::clone(&host.dispatched)));
    let mut spec = MobBootstrapSpec::persistent(
        root_definition(mob_id),
        storage,
        provenance,
        dir.to_path_buf(),
        8,
    )
    .await
    .expect("persistent spec")
    .register_tool_bundle_with_availability(
        "host",
        tools,
        meerkat_mob_mcp::ChildToolBundleAvailability::ChildAvailable,
    );
    spec = configure(spec);
    let model: Arc<dyn LlmClient> = host.model.clone();
    spec.options.default_llm_client = Some(model);
    spec
}

async fn coordinator_session(runtime: &MobRuntime) -> meerkat_core::types::SessionId {
    let coordinator = AgentIdentity::from("coordinator");
    if runtime
        .handle()
        .resolve_bridge_session_id(&coordinator)
        .await
        .is_none()
    {
        Box::pin(runtime.handle().spawn_spec(SpawnMemberSpec::new(
            ProfileName::from("coordinator"),
            coordinator.clone(),
        )))
        .await
        .expect("spawn the coordinator");
    }
    runtime
        .handle()
        .resolve_bridge_session_id(&coordinator)
        .await
        .expect("coordinator bridge session")
}

/// Create an owner-bridge child mob, as agent `mob_create` does, and seat its
/// turn-driven workers.
async fn create_child(
    runtime: &MobRuntime,
    child_id: &MobId,
    owner: meerkat_core::types::SessionId,
) -> MobHandle {
    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    state
        .mob_create_definition_with_owner_bridge_session(
            child_definition(child_id),
            owner,
            true,
            false,
        )
        .await
        .expect("create the child mob");
    for worker in CHILD_WORKERS {
        state
            .mob_spawn(
                child_id,
                ProfileName::from("worker"),
                AgentIdentity::from(worker),
                Some(MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .expect("seat a child worker");
    }
    state.handle_for(child_id).await.expect("child handle")
}

async fn worker_sessions(child: &MobHandle) -> Vec<meerkat_core::types::SessionId> {
    let mut sessions = Vec::new();
    for worker in CHILD_WORKERS {
        sessions.push(
            child
                .resolve_bridge_session_id(&AgentIdentity::from(worker))
                .await
                .expect("child worker session"),
        );
    }
    sessions
}

/// Run one armed tool turn of `worker`; return the host tools it reached.
async fn run_tool_turn(host: &Host, child: &MobHandle, worker: &str) -> Vec<String> {
    host.dispatched
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    host.model.arm_tool_turn();
    let spec = BoundedResultSpec::new("turn", 4096).expect("bounded result spec");
    let work = child
        .start_work_for_identity_bounded(
            AgentIdentity::from(worker),
            WorkSpec::new(ContentInput::Text("go".to_string()), WorkOrigin::Internal),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("start a turn");
    tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec))
        .await
        .expect("turn completes within the failure bound")
        .expect("turn succeeds");
    host.dispatched
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

// ---------------------------------------------------------------------------
// Composition-level fixture (no restart): MobBootstrapSpec::new with the agent
// mob tools, as both gateway binaries compose it.
// ---------------------------------------------------------------------------

fn composed_spec(dir: &Path, storage: MobStorage) -> MobBootstrapSpec {
    composed_with(dir, |definition, service| {
        MobBootstrapSpec::new(definition, storage, service)
    })
}

/// [`composed_spec`] over the spec `over` makes of the root definition and
/// the session service: over an opened storage, or over a declared store.
fn composed_with(
    dir: &Path,
    over: impl FnOnce(MobDefinition, Arc<dyn MobSessionService>) -> MobBootstrapSpec,
) -> MobBootstrapSpec {
    let store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(Base64BlobStoreAdapter::new(Arc::new(
        ObjectStoreBlobStore::memory(),
    )));
    let machine = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(store.clone(), blobs.clone())
            .expect("construct the runtime machine"),
    );
    let jobs: Arc<dyn meerkat::DetachedJobStore> = Arc::new(meerkat::MemoryDetachedJobStore::new());
    let mut builder = FactoryAgentBuilder::new(
        AgentFactory::new(dir).builtins(false).comms(true),
        Config::default(),
    );
    builder.default_detached_job_store = Some(Arc::clone(&jobs));
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        builder,
        4,
        Arc::new(meerkat_store::MemoryStore::new()),
        store.clone(),
        blobs,
    ));
    over(root_definition(&unique("composed")), service)
        .with_session_runtime_adapter(machine)
        .expect("adopt the runtime owner")
        .with_runtime_delivery(MobRuntimeDelivery::new(store, jobs))
        .with_agent_mob_tools(Arc::new(std::sync::RwLock::new(None)))
        .expect("install the agent mob tools")
}

/// Root storage without participant custody: the state then keeps its own
/// default custody, which a durable child root upgrades.
fn custody_free_storage() -> MobStorage {
    MobStorage::in_memory().with_forked_participant_store(None)
}

fn child_storage_error(result: Result<(), MobRuntimeError>) -> ChildMobStorageError {
    match result {
        Err(MobRuntimeError::ChildMobStorage(error)) => error,
        other => panic!("expected a child mob storage error, got {other:?}"),
    }
}

fn inline_profile(name: &str, model: &str) -> Profile {
    let definition = MobDefinition::from_toml(&format!(
        "[mob]\nid = \"profile-source\"\n\n[profiles.{name}]\nmodel = \"{model}\"\n"
    ))
    .expect("profile source definition");
    definition
        .profiles
        .get(&ProfileName::from(name))
        .and_then(|binding| binding.as_inline())
        .cloned()
        .expect("inline profile")
}

// ---------------------------------------------------------------------------
// Lifetimes as processes
//
// A durable child root stays owned until its process exits (Meerkat cannot yet
// close its state-owned work in-process), so a restart is a real process
// boundary: each lifetime runs as the only test of a child process of this
// test binary, and the parent test only sequences them and inspects the
// state directory in between.
// ---------------------------------------------------------------------------

const LIFETIME_ENV: &str = "MEERKAT_META_CHILD_LIFETIME";
const LIFETIME_DIR_ENV: &str = "MEERKAT_META_CHILD_LIFETIME_DIR";
const ROOT_MOB: &str = "lifetime-root";
const CHILD_MOB: &str = "lifetime-child";
const RECORD_FILE: &str = "lifetime-record.json";

/// Run `lifetime` (`<scenario>:<phase>`) over `dir` as its own process.
fn run_lifetime(lifetime: &str, dir: &Path) {
    let module = module_path!()
        .split_once("::")
        .map_or("", |(_crate_name, module)| module);
    let test = format!("{module}::lifetime_driver");
    let binary = std::env::current_exe().expect("locate the test binary");
    let output = std::process::Command::new(binary)
        .args([test.as_str(), "--exact", "--test-threads=1", "--nocapture"])
        .env(LIFETIME_ENV, lifetime)
        .env(LIFETIME_DIR_ENV, dir)
        .output()
        .expect("spawn the lifetime process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // `1 passed` also proves the filter selected the driver.
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed"),
        "lifetime `{lifetime}` failed ({})\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
        output.status
    );
}

/// The body of one lifetime process; a no-op in an ordinary test run.
#[test]
fn lifetime_driver() {
    let Ok(lifetime) = std::env::var(LIFETIME_ENV) else {
        return;
    };
    // A lifetime is a process of its own: its warnings (a stand-down that did
    // not settle names the unsettled work) reach the parent's failure message.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("warn"))
        .with_writer(std::io::stderr)
        .try_init();
    let dir = PathBuf::from(std::env::var(LIFETIME_DIR_ENV).expect("lifetime state dir"));
    std::thread::Builder::new()
        .name("child-mob-lifetime".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(16 * 1024 * 1024)
                .enable_all()
                .build()
                .expect("lifetime runtime")
                .block_on(async {
                    tokio::time::timeout(
                        Duration::from_mins(2),
                        Box::pin(drive_lifetime(&lifetime, &dir)),
                    )
                    .await
                    .expect("the lifetime settles");
                });
        })
        .expect("spawn the lifetime thread")
        .join()
        .expect("the lifetime passes");
}

async fn drive_lifetime(lifetime: &str, dir: &Path) {
    let host = Host::new();
    let child_id = MobId::from(CHILD_MOB);
    match lifetime {
        // R1: create the child, record its sessions and profile.
        "cold:1" | "maint:1" => {
            // No selection: the stock persistent composition defaults to
            // durable child mobs, and cold:2 restores them explicitly.
            let runtime = self::lifetime(dir, ROOT_MOB, &host, |spec| spec)
                .await
                .expect("bootstrap the lifetime");
            let coordinator = coordinator_session(&runtime).await;
            let child = create_child(&runtime, &child_id, coordinator.clone()).await;
            let profile = child
                .effective_member_profile(&AgentIdentity::from(CHILD_WORKERS[0]))
                .await
                .expect("worker profile");
            write_record(
                dir,
                json!({
                    "coordinator": coordinator.to_string(),
                    "workers": worker_sessions(&child)
                        .await
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>(),
                    "profile": profile,
                }),
            );
            drop(child);
            stand_down_released(runtime, 1).await;
        }
        // R1: the same child, sessions and profile, without a model turn.
        "cold:2" => {
            let record = read_record(dir);
            let runtime = lifetime_with(dir, &host, durable(dir)).await;
            let child = runtime
                .agent_mob_mcp_state()
                .expect("agent mob state")
                .handle_for(&child_id)
                .await
                .expect("the same child is found without recreating it");
            assert_eq!(
                coordinator_session(&runtime).await.to_string(),
                record["coordinator"]
                    .as_str()
                    .expect("recorded coordinator")
            );
            assert_eq!(
                json!(
                    worker_sessions(&child)
                        .await
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                ),
                record["workers"],
                "a cold restore must reuse every saved session"
            );
            assert_eq!(
                json!(
                    child
                        .effective_member_profile(&AgentIdentity::from(CHILD_WORKERS[0]))
                        .await
                        .expect("restored worker profile")
                ),
                record["profile"]
            );
            assert_eq!(
                host.model.calls(),
                0,
                "restoring and observing the child must not start a model turn"
            );
            drop(child);
            stand_down_released(runtime, 1).await;
        }
        // R1 policy half: the first lifetime under `managed` or `unmanaged`.
        "policy-managed:1" | "policy-tightened:1" => {
            let (policy, reached) = if lifetime == "policy-managed:1" {
                (host_policy(), vec![ALLOWED.to_string()])
            } else {
                (
                    ApplicationToolPolicyBinding::Unmanaged,
                    vec![DENIED.to_string(), ALLOWED.to_string()],
                )
            };
            let runtime = lifetime_under_policy(dir, &host, policy).await;
            let coordinator = coordinator_session(&runtime).await;
            let child = create_child(&runtime, &child_id, coordinator).await;
            assert_eq!(
                run_tool_turn(&host, &child, CHILD_WORKERS[0]).await,
                reached
            );
            drop(child);
            stand_down_released(runtime, 1).await;
        }
        // R1 policy half: the restored member runs under the current managed
        // policy, unchanged or tightened.
        "policy-managed:2" | "policy-tightened:2" => {
            let runtime = lifetime_under_policy(dir, &host, host_policy()).await;
            let child = runtime
                .agent_mob_mcp_state()
                .expect("agent mob state")
                .handle_for(&child_id)
                .await
                .expect("restored child");
            assert_eq!(
                run_tool_turn(&host, &child, CHILD_WORKERS[1]).await,
                vec![ALLOWED.to_string()],
                "a restored member is denied the tool the current policy denies and keeps \
                 its permitted sibling"
            );
            drop(child);
            stand_down_released(runtime, 1).await;
        }
        // R2: process-bound children are never restored.
        "bound:1" => {
            let runtime = lifetime_with(dir, &host, ChildMobStorage::ProcessBound).await;
            let coordinator = coordinator_session(&runtime).await;
            drop(create_child(&runtime, &child_id, coordinator).await);
            stand_down_settled(runtime).await;
        }
        "bound:2" | "maint:3" => {
            let process_bound = lifetime == "bound:2";
            let storage = if process_bound {
                ChildMobStorage::ProcessBound
            } else {
                durable(dir)
            };
            let runtime = lifetime_with(dir, &host, storage).await;
            assert!(matches!(
                runtime
                    .agent_mob_mcp_state()
                    .expect("agent mob state")
                    .handle_for(&child_id)
                    .await,
                Err(MobError::MobNotFound(_))
            ));
            if process_bound {
                stand_down_settled(runtime).await;
            } else {
                stand_down_released(runtime, 0).await;
            }
        }
        // R3: destroy the restored child.
        "maint:2" => {
            let runtime = lifetime_with(dir, &host, durable(dir)).await;
            runtime
                .agent_mob_mcp_state()
                .expect("agent mob state")
                .mob_destroy(&child_id)
                .await
                .expect("destroy the child");
            stand_down_released(runtime, 0).await;
        }
        // A launch that declares its root store reads it before preparation
        // from its own open, then bootstraps: the child the mob set restores
        // runs its members on the launch's default client.
        "client:2" => {
            let store_file = dir.join("mob.sqlite3");
            let spec = lifetime_spec(dir, ROOT_MOB, &host, |spec| {
                spec.with_child_mob_storage(durable(dir))
            })
            .await;
            let mut spec = declaring(spec, &store_file);
            spec.read_launch_definition()
                .await
                .expect("the read before preparation");
            let runtime = Box::pin(MobRuntime::bootstrap(spec))
                .await
                .expect("bootstrap the lifetime");
            let child = runtime
                .agent_mob_mcp_state()
                .expect("agent mob state")
                .handle_for(&child_id)
                .await
                .expect("the stored child is restored");
            let before = host.model.calls();
            host.model.arm_tool_turn();
            let bounded = BoundedResultSpec::new("turn", 4096).expect("bounded result spec");
            let work = child
                .start_work_for_identity_bounded(
                    AgentIdentity::from(CHILD_WORKERS[0]),
                    WorkSpec::new(ContentInput::Text("go".to_string()), WorkOrigin::Internal),
                    HandlingMode::Queue,
                    bounded.clone(),
                )
                .await
                .expect("start a turn");
            // Whatever the turn answers: the row is about which client ran it.
            let _ = tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(bounded)).await;
            assert!(
                host.model.calls() > before,
                "a restored child's member runs its turn on the launch's default client"
            );
            drop(child);
            runtime
                .handle()
                .shutdown()
                .await
                .expect("root mob shutdown");
            let _ = runtime.stand_down_child_mobs(release_deadline()).await;
        }
        // A launch over the state directory `cold:1` left, with a stored
        // child mob, whose definition the recorded composition does not
        // permit: an operator changed it and declared no update. The launch
        // is refused by its resume judgement, and has run nothing: no mob
        // set declares the launch's mob, and the durable child root is left
        // unowned, so no stored child mob was restored and no pass of a mob
        // set runs over the root. `refused-console:2` declares its store and
        // hands no open of it, as the console gateway's launch does;
        // `refused-stdio:2` hands the launch's own open and reads nothing
        // before the bootstrap, as a stdio launch without a roster provider
        // does.
        "refused-console:2" | "refused-stdio:2" => {
            let store_file = dir.join("mob.sqlite3");
            let spec = lifetime_spec(dir, ROOT_MOB, &host, |spec| {
                spec.with_child_mob_storage(durable(dir))
            })
            .await;
            let mut spec = if lifetime == "refused-console:2" {
                declaring_with_no_open(spec, &store_file)
            } else {
                declaring(spec, &store_file)
            };
            spec.definition = MobDefinition::from_toml(&format!(
                "[mob]\nid = \"{ROOT_MOB}\"\n\n[profiles.coordinator]\nmodel = \"gpt-5.4\"\n\
                 runtime_mode = \"turn_driven\"\n[profiles.coordinator.tools]\ncomms = true\n"
            ))
            .expect("the root definition with another model");
            let owners = spec.private_owners.clone();
            let refused = Box::pin(MobRuntime::bootstrap(spec)).await;
            assert!(
                matches!(&refused, Err(MobRuntimeError::CompositionProvenance(_))),
                "the launch is refused by its resume judgement: {:?}",
                refused.as_ref().err()
            );
            if let Some(state) = owners.child_mob_state_for_tests() {
                assert!(
                    state.default_mob_id().is_none(),
                    "the refused launch built no mob set that declares its mob"
                );
            }
            let layout = MetaStorageLayout::with_injected_roots(dir.to_path_buf(), None);
            crate::child_mob_storage::ChildMobRootClaim::acquire(&layout.child_mob_root()).expect(
                "the refused launch left the durable child root unowned: no stored child mob \
                 was restored and no pass of a mob set runs over the root",
            );
            assert_eq!(
                host.model.calls(),
                0,
                "no member of a stored child mob ran a turn"
            );
        }
        other => panic!("unknown lifetime `{other}`"),
    }
}

/// `spec`, composed over the storage it opened at `store_file`, as the
/// launch that declares that store to its mob set and hands no open of it:
/// what a host that declares a file and opens nothing builds.
fn declaring_with_no_open(mut spec: MobBootstrapSpec, store_file: &Path) -> MobBootstrapSpec {
    let store = crate::mob_composition_manifest::declared_mob_store(store_file.to_path_buf());
    spec.mob_storage_provenance = store.provenance().clone();
    spec.declared_store = Some(store);
    spec.storage = MobStorage::in_memory();
    spec
}

/// `spec`, composed over the storage it opened at `store_file`, as the
/// launch that declares that store to its mob set instead and keeps its own
/// open only for what it reads before preparation.
fn declaring(mut spec: MobBootstrapSpec, store_file: &Path) -> MobBootstrapSpec {
    let store = crate::mob_composition_manifest::declared_mob_store(store_file.to_path_buf());
    spec.mob_storage_provenance = store.provenance().clone();
    spec.declared_store = Some(store);
    let opened = std::mem::replace(&mut spec.storage, MobStorage::in_memory());
    spec.with_declared_store_opened(opened)
}

async fn lifetime_with(dir: &Path, host: &Host, storage: ChildMobStorage) -> MobRuntime {
    lifetime(dir, ROOT_MOB, host, |spec| {
        spec.with_child_mob_storage(storage)
    })
    .await
    .expect("bootstrap the lifetime")
}

async fn lifetime_under_policy(
    dir: &Path,
    host: &Host,
    policy: ApplicationToolPolicyBinding,
) -> MobRuntime {
    let storage = durable(dir);
    lifetime(dir, ROOT_MOB, host, |spec| {
        spec.with_child_mob_storage(storage)
            .with_tool_consequence_policy_registry(host_registry())
            .with_child_application_tool_policy(policy)
    })
    .await
    .expect("bootstrap the lifetime")
}

/// The deadline of a stand-down a test expects to release the child root.
///
/// `stand_down_child_mobs` returns as soon as every child and the state's own
/// work settle; its deadline only caps the wait. These tests assert the
/// release after a proven stand-down, so the cap is a hang guard (inside a
/// lifetime's two-minute one) rather than a budget a loaded host can miss: on
/// a host at load ~50 the state's work took more than 15 s to settle, and the
/// stand-down reported `HeldUntilProcessExit`.
fn release_deadline() -> std::time::Instant {
    std::time::Instant::now() + Duration::from_secs(90)
}

/// Stand down a durable lifetime: every child and the state's own work
/// settle, and the child root is released.
async fn stand_down_released(runtime: MobRuntime, child_mobs: usize) {
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    assert_eq!(
        runtime.stand_down_child_mobs(release_deadline()).await,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs }
    );
}

/// Stand down a process-bound lifetime.
async fn stand_down_settled(runtime: MobRuntime) {
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    assert_eq!(
        runtime
            .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(15))
            .await,
        crate::child_mob_storage::ChildMobStandDownOutcome::NotConfigured
    );
}

fn write_record(dir: &Path, record: serde_json::Value) {
    std::fs::write(
        dir.join(RECORD_FILE),
        serde_json::to_vec(&record).expect("encode the lifetime record"),
    )
    .expect("write the lifetime record");
}

fn read_record(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join(RECORD_FILE)).expect("read the record"))
        .expect("decode the lifetime record")
}

// ---------------------------------------------------------------------------
// R1: the child, its members and their sessions survive a cold restart
// ---------------------------------------------------------------------------

#[test]
fn a_durable_child_mob_is_restored_with_its_sessions_and_no_new_turn() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("cold:1", dir.path());
    run_lifetime("cold:2", dir.path());
}

/// A launch that declares its root store and reads it before preparation
/// restores its durable child mobs in preparation, once the launch's default
/// client is set: a restored child's member runs its turn on that client.
#[test]
fn a_child_mob_restored_after_the_read_before_preparation_runs_on_the_launchs_default_client() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("cold:1", dir.path());
    run_lifetime("client:2", dir.path());
}

/// What a launch reads of its declared store before preparation runs
/// nothing of its mob set: no set that declares the mob is built, and the
/// durable child root is not claimed, so no stored child mob is restored
/// and no pass of the set runs over the root. A launch refused after that
/// read leaves the root to the next owner.
#[tokio::test]
async fn the_read_before_preparation_of_a_declared_store_leaves_the_child_root_unowned() {
    let dir = tempfile::tempdir().expect("state dir");
    let store_file = dir.path().join("mob.sqlite3");
    let layout = MetaStorageLayout::with_injected_roots(dir.path().to_path_buf(), None);
    let opened = MobStorage::persistent(&store_file).expect("the launch's own open of its store");
    let mut spec = composed_with(dir.path(), |definition, service| {
        MobBootstrapSpec::declared(
            definition,
            crate::mob_composition_manifest::declared_mob_store(store_file.clone()),
            service,
        )
    })
    .with_meta_storage_layout(layout.clone())
    .with_declared_store_opened(opened);
    spec.read_launch_definition()
        .await
        .expect("the read before preparation");
    assert!(
        spec.declared_mob_set().is_none(),
        "no mob set declares the launch's mob before preparation"
    );
    crate::child_mob_storage::ChildMobRootClaim::acquire(&layout.child_mob_root())
        .expect("the read before preparation leaves the durable child root unowned");
}

/// A launch that declares its store and hands no open of it (the console
/// gateway's persistent launch) and is refused by its resume judgement has
/// run nothing: the stored child mob is not restored and nothing of a mob
/// set runs over the child root.
#[test]
fn a_declared_launch_with_no_open_refused_by_its_resume_judgement_restores_no_child_mob() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("cold:1", dir.path());
    run_lifetime("refused-console:2", dir.path());
}

/// The same for a launch that hands its own open of the declared store and
/// reads nothing of it before the bootstrap (a stdio launch with no roster
/// provider).
#[test]
fn a_declared_launch_that_read_nothing_refused_by_its_resume_judgement_restores_no_child_mob() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("cold:1", dir.path());
    run_lifetime("refused-stdio:2", dir.path());
}

/// A spec declared over a file, handed no open of it, builds identity-first
/// through the runtime builder, on a fresh state directory and again over
/// what the first launch left: the builder reads the launch's definition
/// before it prepares the mob, and that read opens the declared file itself.
/// So does a spec made by the public constructor
/// ([`MobBootstrapSpec::declared`]), which carries only what its caller
/// composed on it.
#[tokio::test]
async fn a_spec_declared_over_a_file_builds_through_the_identity_first_builder() {
    let options = || MobBootstrapOptions {
        allow_ephemeral_sessions: false,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
    };
    let dir = tempfile::tempdir().expect("state dir");
    let mob_id = unique("declared-builder");
    let store_file = dir.path().join("mob.sqlite3");
    for launch in [
        "on a fresh state directory",
        "over what the first launch left",
    ] {
        let (storage, provenance) =
            crate::mob_composition_manifest::persistent_mob_storage(store_file.clone())
                .expect("root mob storage");
        let spec = MobBootstrapSpec::persistent(
            root_definition(&mob_id),
            storage,
            provenance,
            dir.path().to_path_buf(),
            8,
        )
        .await
        .expect("persistent spec")
        .with_child_mob_storage(ChildMobStorage::ProcessBound)
        .with_options(options());
        let spec = declaring_with_no_open(spec, &store_file);
        builds_through_the_identity_first_builder(spec, dir.path(), &mob_id, launch).await;
    }
    let dir = tempfile::tempdir().expect("state dir");
    let mob_id = unique("declared-constructor");
    let store_file = dir.path().join("mob.sqlite3");
    for launch in [
        "by the public constructor, on a fresh state directory",
        "by the public constructor, over what the first launch left",
    ] {
        let spec = composed_with(dir.path(), |_, service| {
            MobBootstrapSpec::declared(
                root_definition(&mob_id),
                crate::mob_composition_manifest::declared_mob_store(store_file.clone()),
                service,
            )
        })
        .with_child_mob_storage(ChildMobStorage::ProcessBound)
        .with_options(options());
        builds_through_the_identity_first_builder(spec, dir.path(), &mob_id, launch).await;
    }
}

/// Build `spec` identity-first through the runtime builder over the state
/// directory `dir`: the launch's mob runs, and the runtime shuts down clean.
async fn builds_through_the_identity_first_builder(
    spec: MobBootstrapSpec,
    dir: &Path,
    mob_id: &str,
    launch: &str,
) {
    let built = Box::pin(
        crate::UnifiedRuntimeBuilder::default()
            .mob_spec(spec)
            .persistent_state(dir)
            .module_config(crate::MetaConfig {
                modules: Vec::new(),
                discovery: crate::DiscoverySpec {
                    namespace: mob_id.to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            })
            .timeout(Duration::from_secs(2))
            .roster_provider(Arc::new(crate::identity_first::MutableRosterProvider::new(
                Vec::new(),
            )))
            .build(),
    )
    .await;
    let runtime = match built {
        Ok(runtime) => runtime,
        Err(error) => panic!(
            "a spec declared over a file builds through the identity-first builder \
             {launch}: {error:?}"
        ),
    };
    assert_eq!(
        runtime
            .mob_handle()
            .status()
            .await
            .expect("the launch's state"),
        meerkat_mob::MobState::Running,
        "{launch}"
    );
    let shutdown = runtime.shutdown().await;
    assert!(shutdown.cleanup_completed(), "{launch}: {shutdown:?}");
    drop(runtime);
}

/// R1, policy half: a restored child member runs under the CURRENT host child
/// policy, with a denied operation and a permitted sibling. Needs the Core
/// resume-policy handoff (`SpawnMemberSpec::application_tool_policy` as an
/// explicit choice on resume).
#[test]
fn a_restored_managed_child_member_keeps_the_current_policy() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("policy-managed:1", dir.path());
    run_lifetime("policy-managed:2", dir.path());
}

#[test]
fn a_restored_unmanaged_child_member_runs_under_a_tightened_policy() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("policy-tightened:1", dir.path());
    run_lifetime("policy-tightened:2", dir.path());
}

fn assert_root_owned(dir: &Path) {
    assert!(
        matches!(
            crate::child_mob_storage::ChildMobRootClaim::acquire(
                &crate::child_mob_storage::child_mob_root(dir)
            ),
            Err(ChildMobStorageError::AlreadyClaimed { .. })
        ),
        "the durable child root must stay owned"
    );
}

/// A durable child mob store that does not restore does not fail the boot:
/// Meerkat quarantines it (kept as found, no actor), the root mob runs, and
/// the quarantined child is hosted here (in the hosted set, among the mobs
/// that do not run) and listed for the gateway status with its class.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_store_that_does_not_restore_is_quarantined_and_the_boot_goes_on() {
    let dir = tempfile::tempdir().expect("state dir");
    let root = crate::child_mob_storage::child_mob_root(dir.path());
    std::fs::create_dir_all(&root).expect("child root");
    let broken = root.join("mob--broken-child.db");
    std::fs::write(&broken, b"not a sqlite database").expect("plant an undecodable child store");
    let host = Host::new();
    let mob_id = unique("quarantined-child");
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("a quarantined child mob does not fail the boot");

    let quarantined = runtime
        .quarantined_mobs()
        .await
        .expect("the quarantined child mobs read");
    assert_eq!(quarantined.len(), 1, "{quarantined:?}");
    assert_eq!(quarantined[0].mob_id.as_str(), "broken-child");
    assert_eq!(
        quarantined[0].class,
        meerkat_mob::MobQuarantineClass::StoreUnreadable
    );
    let status = quarantined_mobs_json(&quarantined);
    assert_eq!(status[0]["mob_id"], json!("broken-child"), "{status}");
    assert_eq!(status[0]["class"], json!("store_unreadable"), "{status}");
    assert_eq!(status[0]["retryable"], json!(false), "{status}");

    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    let hosted = crate::mob_announcements::native::hosted_set(&*state)
        .await
        .expect("the hosted set reads");
    assert!(hosted.contains("broken-child"), "{hosted:?}");
    let (idle, running) = crate::mob_announcements::native::hosted_handles(&*state)
        .await
        .expect("the hosted handles read");
    assert!(idle.contains("broken-child"), "{idle:?}");
    assert!(
        running.iter().all(|(id, _)| id.as_str() != "broken-child"),
        "a quarantined child does not run"
    );
    assert!(
        std::fs::metadata(&broken).is_ok(),
        "the quarantined store is kept as found"
    );
    stand_down_released(runtime, 0).await;
}

/// What agent memory's first start's step is handed for the mobs the agent
/// mob tools host (`crate::memory::set_aside::HostedMobLogs`): a durable
/// child mob that runs is handed with its event log, a durable child mob
/// store that did not restore is named as not restored and has no event
/// log there, and the root mob is not among them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_store_that_does_not_restore_is_handed_to_the_memory_step_as_not_restored() {
    let dir = tempfile::tempdir().expect("state dir");
    let root = crate::child_mob_storage::child_mob_root(dir.path());
    std::fs::create_dir_all(&root).expect("child root");
    std::fs::write(root.join("mob--broken-child.db"), b"not a sqlite database")
        .expect("plant an undecodable child store");
    let host = Host::new();
    let mob_id = unique("memory-step-children");
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("a quarantined child mob does not fail the boot");
    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    let running = MobId::from(unique("running-child").as_str());
    state
        .mob_create_definition(child_definition(&running))
        .await
        .expect("create a child mob that runs");

    let hosted = crate::memory::set_aside::HostedMobLogs::of(Some(&*state), &mob_id)
        .await
        .expect("the hosted mobs read");
    let mobs = hosted.mobs();

    assert_eq!(
        mobs.journals
            .iter()
            .map(|hosted| hosted.journal.mob())
            .collect::<Vec<_>>(),
        [running.to_string()],
        "the child that runs is handed with its event log; the root mob is not"
    );
    assert!(
        mobs.journals.iter().all(|hosted| hosted.creator.is_none()),
        "a mob the host created names no creating member"
    );
    assert_eq!(
        mobs.not_restored,
        ["broken-child"],
        "the child store that did not restore is named, and has no event log here"
    );

    drop(mobs);
    drop(hosted);
    drop(state);
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let _ = runtime.stand_down_child_mobs(release_deadline()).await;
}

/// The boot answer of a root mob whose stored state could not be restored:
/// a store fault or records that disagree become the typed quarantine (its
/// class from the typed failure, the failure as its cause); any other
/// failure, such as a definition that changed under the boot, stays as it
/// is.
#[test]
fn a_root_mob_store_fault_fails_the_boot_with_the_typed_quarantine() {
    let mob_id = MobId::from("root");
    let quarantine =
        |error: MobError| match root_mob_restore_failure(&mob_id, MobRuntimeError::Mob(error)) {
            MobRuntimeError::Mob(MobError::MobQuarantined {
                mob_id: quarantined,
                class,
                cause,
            }) => {
                assert_eq!(quarantined.as_str(), "root");
                Some((class, cause))
            }
            _ => None,
        };

    let unreadable = MobError::StorageError(Box::new(
        meerkat_mob::store::MobStoreError::Serialization("bad event".to_string()),
    ));
    let (class, cause) = quarantine(unreadable).expect("an unreadable store is quarantined");
    assert_eq!(class, meerkat_mob::MobQuarantineClass::StoreUnreadable);
    assert!(
        matches!(cause.as_ref(), MobError::StorageError(_)),
        "{cause:?}"
    );

    let unavailable = MobError::SessionError(meerkat_core::service::SessionError::Store(Box::new(
        meerkat_core::SessionStoreError::Internal("the store cannot serve now".to_string()),
    )));
    let (class, _) = quarantine(unavailable).expect("an unavailable store is quarantined");
    assert_eq!(class, meerkat_mob::MobQuarantineClass::StoreUnavailable);
    assert!(class.is_retryable());

    let disagreeing = MobError::IncarnationInconsistent {
        mob_id: mob_id.clone(),
        inconsistency: meerkat_mob::IncarnationInconsistency::RecordWithoutCreation,
    };
    let (class, _) = quarantine(disagreeing).expect("records that disagree are quarantined");
    assert_eq!(class, meerkat_mob::MobQuarantineClass::ResumeRefused);

    let changed = MobError::MobDefinitionAuthorityChanged {
        expected_epoch: 1,
        expected_event_cursor: 1,
        actual_epoch: Some(2),
        actual_event_cursor: Some(4),
    };
    assert!(
        matches!(
            root_mob_restore_failure(&mob_id, MobRuntimeError::Mob(changed)),
            MobRuntimeError::Mob(MobError::MobDefinitionAuthorityChanged { .. })
        ),
        "a definition that changed under the boot keeps its own refusal"
    );
}

/// A durable child root that holds the production predecessor's empty,
/// unversioned realm profile store boots: the composition adopts exactly
/// that shape under the root claim, and Meerkat initializes it as new.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_durable_child_root_with_the_predecessors_empty_realm_profiles_boots() {
    let dir = tempfile::tempdir().expect("state dir");
    let root = crate::child_mob_storage::child_mob_root(dir.path());
    std::fs::create_dir_all(&root).expect("child root");
    std::fs::write(
        root.join(REALM_PROFILE_DATABASE),
        include_bytes!("../tests/fixtures/legacy_empty_realm_profiles/realm_profiles.db"),
    )
    .expect("plant the predecessor's store");
    let host = Host::new();
    let mob_id = unique("legacy-realm-profiles");
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("the child root with the predecessor's empty store boots");
    assert_root_owned(dir.path());
    stand_down_released(runtime, 0).await;
}

/// A proven stand-down releases the durable child root in this process:
/// once every child and the agent mob-tool state's own work settled, a
/// successor over the same layout claims it, restores the child, and can
/// stand down and release it again. The test holds no claim of its own, so
/// the lock it observes is the runtime's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stood_down_child_root_is_released_for_a_successor_in_the_same_process() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let mob_id = unique("released-root");
    let child_id = MobId::from(unique("released-child").as_str());
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("first lifetime");
    let coordinator = coordinator_session(&runtime).await;
    let child = create_child(&runtime, &child_id, coordinator).await;
    let exported_state = runtime.agent_mob_mcp_state().expect("exported state clone");
    let runtime_clone = runtime.clone();

    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let released = runtime.stand_down_child_mobs(release_deadline()).await;
    assert_eq!(
        released,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 1 }
    );
    assert!(released.cleanup_complete());
    // A repeat call reports the release, through any clone.
    assert_eq!(
        runtime_clone
            .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(15))
            .await,
        released
    );
    // The stood-down state admits no new mob.
    assert!(
        exported_state
            .mob_create_definition(child_definition(&MobId::from("after-release")))
            .await
            .is_err()
    );

    // The old runtime and its clones are still alive: the release does not
    // wait for them to drop.
    let successor = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("a same-process successor claims the released root");
    assert_root_owned(dir.path());
    successor
        .agent_mob_mcp_state()
        .expect("successor state")
        .handle_for(&child_id)
        .await
        .expect("the successor restores the child");
    drop(child);
    drop(exported_state);
    drop(runtime_clone);
    drop(runtime);
    stand_down_released(successor, 1).await;
    assert!(
        crate::child_mob_storage::ChildMobRootClaim::acquire(
            &crate::child_mob_storage::child_mob_root(dir.path())
        )
        .is_ok(),
        "the successor released the root too"
    );
}

/// The release is published only after the last holder of the claim is
/// gone. While another holder outlives the release boundary, concurrent
/// stand-downs through two clones both report the root held, never
/// `Released`, and the exact root still refuses a successor. Once that
/// holder drops, a concurrent retry pair both report the release, and the
/// exact root is free at that point.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_is_reported_only_after_the_last_claim_holder_is_gone() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let mob_id = unique("release-boundary");
    let child_id = MobId::from(unique("release-boundary-child").as_str());
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("first lifetime");
    let coordinator = coordinator_session(&runtime).await;
    let child = create_child(&runtime, &child_id, coordinator).await;
    let runtime_clone = runtime.clone();
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");

    let holder = runtime
        .process
        .child_mob_root
        .claim_holder_for_test()
        .expect("the runtime owns the root");
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let (first, retry) = tokio::join!(
        runtime.stand_down_child_mobs(deadline),
        runtime_clone.stand_down_child_mobs(deadline),
    );
    let held =
        crate::child_mob_storage::ChildMobStandDownOutcome::HeldUntilProcessExit { child_mobs: 1 };
    assert_eq!(first, held);
    assert_eq!(
        retry, held,
        "a concurrent retry never reports Released early"
    );
    assert!(!first.cleanup_complete());
    assert!(runtime.owns_child_mob_root());
    assert_root_owned(dir.path());

    drop(holder);
    let deadline = release_deadline();
    let (first, retry) = tokio::join!(
        runtime.stand_down_child_mobs(deadline),
        runtime_clone.stand_down_child_mobs(deadline),
    );
    let released = crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 1 };
    assert_eq!(first, released);
    assert_eq!(retry, released);
    assert!(!runtime.owns_child_mob_root());
    let successor_claim = crate::child_mob_storage::ChildMobRootClaim::acquire(
        &crate::child_mob_storage::child_mob_root(dir.path()),
    );
    assert!(
        successor_claim.is_ok(),
        "the exact root is free once Released is reported: {:?}",
        successor_claim.err()
    );
    drop(child);
}

/// A child created while the stand-down drains is either admitted before
/// the state's admission closed, and then shut down and counted, or
/// refused; it never runs on after the root is released. Limit: nothing
/// forces an admitted create to cross the close, so this can pass with no
/// racing create admitted at all; it does not prove a late insertion by
/// retained state work is caught by the second snapshot.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_created_during_the_stand_down_is_counted_or_refused() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let mob_id = unique("drain-insert");
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        // The row makes its child by a host's create, in the place of an
        // agent's.
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("first lifetime");
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    // The same create succeeds while admission is open.
    let admitted_id = state
        .mob_create_definition(child_definition(&MobId::from(
            unique("drain-insert-before").as_str(),
        )))
        .await
        .expect("a create before the stand-down is admitted");
    let admitted = state
        .handle_for(&admitted_id)
        .await
        .expect("the admitted child");

    let creator = {
        let state = state.clone();
        tokio::spawn(async move {
            let mut created = Vec::new();
            for attempt in 0..10_000 {
                let child_id = MobId::from(unique(&format!("drain-insert-{attempt}")).as_str());
                match state
                    .mob_create_definition(child_definition(&child_id))
                    .await
                {
                    Ok(id) => created.push(
                        state
                            .handle_for(&id)
                            .await
                            .expect("a created child has a handle"),
                    ),
                    Err(_) => return created,
                }
                tokio::task::yield_now().await;
            }
            panic!("the state never refused a create during its stand-down");
        })
    };
    let outcome = runtime.stand_down_child_mobs(release_deadline()).await;
    let during = tokio::time::timeout(Duration::from_secs(15), creator)
        .await
        .expect("the creator stops once refused")
        .expect("creator task");
    assert_eq!(
        outcome,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released {
            child_mobs: 1 + during.len()
        },
        "every child admitted before the close is counted"
    );
    for handle in during.iter().chain(std::iter::once(&admitted)) {
        let status = handle.status_observation_snapshot();
        assert!(
            !matches!(
                status,
                meerkat_mob::MobState::Creating | meerkat_mob::MobState::Running
            ),
            "an admitted child is shut down before the release: {status:?}"
        );
    }
    assert!(
        crate::child_mob_storage::ChildMobRootClaim::acquire(
            &crate::child_mob_storage::child_mob_root(dir.path())
        )
        .is_ok()
    );
}

/// The wait for another clone's running stand-down is bounded by the
/// caller's deadline. While the test holds the real stand-down gate, a
/// short-deadline stand-down through a clone returns `InProgress` (cleanup
/// incomplete, children unobserved) instead of waiting, and the root stays
/// owned. A queued waiter that is cancelled leaves nothing behind: once the
/// gate is free, a stand-down releases the root as usual.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stand_down_waits_for_a_running_one_only_until_its_deadline() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let mob_id = unique("gate-deadline");
    let child_id = MobId::from(unique("gate-deadline-child").as_str());
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("first lifetime");
    let coordinator = coordinator_session(&runtime).await;
    let child = create_child(&runtime, &child_id, coordinator).await;
    let runtime_clone = runtime.clone();
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");

    // A running stand-down: the test owns the gate.
    let running = runtime
        .process
        .child_mob_root
        .begin_stand_down(std::time::Instant::now() + Duration::from_secs(5))
        .await
        .expect("the gate is free");

    // Blocked waiter with a short deadline: it answers by its deadline.
    let blocked = tokio::time::timeout(
        Duration::from_secs(10),
        runtime_clone.stand_down_child_mobs(std::time::Instant::now() + Duration::from_millis(200)),
    )
    .await
    .expect("the blocked stand-down returns by its own deadline");
    assert_eq!(
        blocked,
        crate::child_mob_storage::ChildMobStandDownOutcome::InProgress
    );
    assert!(!blocked.child_actors_settled());
    assert!(!blocked.cleanup_complete());
    assert!(runtime.owns_child_mob_root());
    assert_root_owned(dir.path());

    // Cancelled waiter: queued behind the gate, then dropped.
    let waiter = {
        let runtime = runtime_clone.clone();
        tokio::spawn(async move {
            runtime
                .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(15))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !waiter.is_finished(),
        "the waiter is queued behind the gate"
    );
    waiter.abort();
    assert!(
        waiter
            .await
            .expect_err("the waiter was cancelled")
            .is_cancelled(),
        "the queued waiter was cancelled, not completed"
    );
    assert_root_owned(dir.path());

    drop(running);
    let released = runtime.stand_down_child_mobs(release_deadline()).await;
    assert_eq!(
        released,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 1 }
    );
    assert!(
        crate::child_mob_storage::ChildMobRootClaim::acquire(
            &crate::child_mob_storage::child_mob_root(dir.path())
        )
        .is_ok(),
        "the exact root is free after the release"
    );
    drop(child);
}

/// With no child ever created, the durable child root is still claimed; a
/// stand-down releases it, and a same-process successor claims it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_root_with_no_children_is_released_for_a_successor() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let mob_id = unique("zero-children");
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("first lifetime");
    assert_root_owned(dir.path());
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let released = runtime.stand_down_child_mobs(release_deadline()).await;
    assert_eq!(
        released,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 0 }
    );
    assert!(released.cleanup_complete());
    let successor = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("a same-process successor claims the released root");
    assert_root_owned(dir.path());
    drop(runtime);
    stand_down_released(successor, 0).await;
}

/// Every entry under `root`, for a failure text: its path under `root`, its
/// kind and size, and when it was created and last written, in milliseconds
/// relative to `since` (`?` where the platform does not say). The first entry
/// is `root` itself.
fn state_dir_entries(root: &Path, since: std::time::SystemTime) -> String {
    fn offset_ms(
        at: std::io::Result<std::time::SystemTime>,
        since: std::time::SystemTime,
    ) -> String {
        match at {
            Ok(at) => match at.duration_since(since) {
                Ok(after) => format!("+{}", after.as_millis()),
                Err(before) => format!("-{}", before.duration().as_millis()),
            },
            Err(_) => String::from("?"),
        }
    }
    fn described(name: &str, metadata: &std::fs::Metadata, since: std::time::SystemTime) -> String {
        format!(
            "{name} ({}, {} bytes, created {} ms, written {} ms)",
            if metadata.is_dir() { "dir" } else { "file" },
            metadata.len(),
            offset_ms(metadata.created(), since),
            offset_ms(metadata.modified(), since),
        )
    }
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            found.push(format!("{} (unreadable)", directory.display()));
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            match entry.metadata() {
                Ok(metadata) => {
                    found.push(described(&name, &metadata, since));
                    if metadata.is_dir() {
                        pending.push(path);
                    }
                }
                Err(error) => found.push(format!("{name} (no metadata: {error})")),
            }
        }
    }
    found.sort();
    let itself = match std::fs::metadata(root) {
        Ok(metadata) => described(".", &metadata, since),
        Err(error) => format!(". (no metadata: {error})"),
    };
    found.insert(0, itself);
    found.join("; ")
}

/// A stand-down is terminal for the runtime's delivery owner as well: a
/// runtime torn down without `UnifiedRuntime` (the root mob shut down, then
/// the child stand-down) stops it, as `UnifiedRuntime`'s shutdown does. The
/// owner kept running after the root was released, held by the composition
/// the dropped runtime left behind, and an owner pass in flight when the
/// state directory was removed recreated it with an empty runtime store.
///
/// The last fact reads the removed directory, so it holds for everything the
/// stood-down runtime leaves behind, not for the owner alone: a council store
/// operation of the state's aborted recovery sweep made the directory again,
/// with an empty council store in it, while that store's operations still
/// opened it through a door that creates. A directory that comes back is
/// named entry by entry in the failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stand_down_stops_the_runtime_delivery_owner() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let mob_id = unique("delivery-stop");
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("first lifetime");
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let released = runtime.stand_down_child_mobs(release_deadline()).await;
    // Stopped, and joined: the owner's task ended before the stand-down
    // returned, so no pass of it can run past the release.
    let stopped = runtime
        .process
        .runtime_delivery
        .as_ref()
        .map(|delivery| (delivery.is_stopped(), delivery.owner_task_ended()));
    drop(runtime);
    let dropped_at = std::time::SystemTime::now();
    let before_removal = state_dir_entries(dir.path(), dropped_at);
    // Work the dropped runtime still finishes may close files in the
    // directory while it goes: remove it again until it is gone.
    let removal_deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut removal_refusals = Vec::new();
    loop {
        match std::fs::remove_dir_all(dir.path()) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => {
                assert!(
                    std::time::Instant::now() < removal_deadline,
                    "remove the state dir: {error}"
                );
                removal_refusals.push(error.to_string());
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let removed_at = std::time::SystemTime::now();
    // The delivery owner sweeps its store every 5 s by default.
    let deadline = std::time::Instant::now() + Duration::from_secs(7);
    while !dir.path().exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // What came back is named, at first sight and once more after its writer
    // had time to finish: the entry names say which store, claim or lock was
    // opened after the removal.
    let came_back = if dir.path().exists() {
        let first_sight = state_dir_entries(dir.path(), removed_at);
        tokio::time::sleep(Duration::from_millis(500)).await;
        format!(
            "the removed state directory came back; at first sight [{first_sight}]; 500 ms \
             later [{}]; before the removal, relative to the drop [{before_removal}]; removal \
             refusals {removal_refusals:?}",
            state_dir_entries(dir.path(), removed_at)
        )
    } else {
        String::new()
    };
    assert_eq!(
        (released, stopped, dir.path().exists()),
        (
            crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 0 },
            Some((true, true)),
            false
        ),
        "{came_back}"
    );
}

/// A child that shut down cleanly keeps that receipt for its incarnation: a
/// second pass of the child stand-down helper over the same, now stopped,
/// incarnation (the retry a stand-down makes after unsettled state work)
/// does not ask the actor again, so its closed channel never turns the
/// known clean shutdown into unknown debt. This drives the helper directly;
/// it does not force a first full stand-down to time out on state work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_keeps_the_clean_receipt_of_a_stopped_child() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let mob_id = unique("clean-receipt");
    let child_id = MobId::from(unique("clean-receipt-child").as_str());
    let runtime = lifetime(dir.path(), &mob_id, &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("first lifetime");
    let coordinator = coordinator_session(&runtime).await;
    let child = create_child(&runtime, &child_id, coordinator).await;
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let state = runtime.agent_mob_mcp_state().expect("agent mob-tool state");
    let deadline = release_deadline();
    // The first attempt shuts the child down cleanly.
    let (mut seen, mut child_mobs) = (std::collections::BTreeSet::new(), 0);
    runtime
        .stand_down_new_children(&state, deadline, &mut seen, &mut child_mobs)
        .await
        .expect("enumerate the children");
    assert_eq!(child_mobs, 1);
    // A retry enumerates the same, now stopped, incarnation again.
    let (mut seen, mut child_mobs) = (std::collections::BTreeSet::new(), 0);
    runtime
        .stand_down_new_children(&state, deadline, &mut seen, &mut child_mobs)
        .await
        .expect("enumerate the children again");
    assert_eq!(
        runtime.process.child_mob_root.outcome(child_mobs),
        crate::child_mob_storage::ChildMobStandDownOutcome::HeldUntilProcessExit { child_mobs: 1 },
        "the clean receipt holds; no unknown debt"
    );
    drop(child);
    assert_eq!(
        runtime.stand_down_child_mobs(release_deadline()).await,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 1 }
    );
}

/// A child destroyed through its own handle stays in the agent mob-tool
/// state's managed set, and the stand-down still asks it although handle
/// snapshots withhold a destroyed mob: the answer is accounted for the
/// child instead of the stand-down passing over it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_child_destroyed_through_its_own_handle_is_still_stood_down() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let runtime = lifetime(dir.path(), &unique("own-destroy-root"), &host, |spec| {
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("lifetime");
    let coordinator = coordinator_session(&runtime).await;
    let child_id = MobId::from(unique("own-destroy-child").as_str());
    let child = create_child(&runtime, &child_id, coordinator).await;
    child
        .destroy()
        .await
        .expect("destroy through the child's own handle");
    drop(child);
    let state = runtime.agent_mob_mcp_state().expect("agent mob-tool state");
    assert!(
        state
            .mob_handles_snapshot()
            .await
            .expect("snapshot")
            .iter()
            .all(|(mob_id, _)| mob_id != &child_id),
        "handle snapshots withhold the destroyed child"
    );
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let outcome = runtime
        .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(15))
        .await;
    let accounted = match &outcome {
        crate::child_mob_storage::ChildMobStandDownOutcome::Retained { unsettled } => unsettled
            .iter()
            .any(|entry| entry.mob_id == child_id.as_str()),
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs }
        | crate::child_mob_storage::ChildMobStandDownOutcome::HeldUntilProcessExit { child_mobs } => {
            *child_mobs == 1
        }
        _ => false,
    };
    assert!(
        accounted,
        "the stand-down asked the destroyed child: {outcome:?}"
    );
}

/// A child whose member's unregister admission was still held at the first
/// stand-down's deadline keeps the child root claimed. Once that exact
/// registration is free, a later stand-down in the same process settles the
/// pending unregister itself, without asking the exited child actor again
/// (its closed channel would read as unknown debt), and releases the root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_unregister_admission_releases_the_root_once_it_settles() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let adapter = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&adapter);
    let runtime = lifetime(dir.path(), &unique("debt-root"), &host, |spec| {
        // The actual runtime adapter the child members register on.
        *captured.lock().expect("adapter slot") = spec.runtime_adapter.clone();
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("lifetime");
    let adapter = adapter
        .lock()
        .expect("adapter slot")
        .clone()
        .expect("the persistent composition carries its runtime adapter");
    let coordinator = coordinator_session(&runtime).await;
    let child = create_child(
        &runtime,
        &MobId::from(unique("debt-child").as_str()),
        coordinator,
    )
    .await;
    let sessions = worker_sessions(&child).await;

    // Hold the first worker's registration transaction, so its unregister
    // cannot be admitted before the stand-down deadline; its sibling is free.
    let guard = adapter
        .hold_session_registration_transaction_for_test(&sessions[0])
        .await;
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let first = runtime
        .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(3))
        .await;
    let crate::child_mob_storage::ChildMobStandDownOutcome::Retained { unsettled } = &first else {
        panic!("a held member must leave the first stand-down unsettled: {first:?}");
    };
    // Exactly one child carries debt.
    let [debt] = unsettled.as_slice() else {
        panic!("one child with debt expected: {unsettled:?}");
    };
    // The entry comes from the native shutdown report, not from a closed
    // channel or a failed request, and a later stand-down can clear it.
    assert_eq!(
        debt.kind,
        crate::child_mob_storage::RetainedChildMobKind::PendingUnregister,
        "{debt:?}"
    );
    assert!(
        debt.detail.starts_with("members not settled: "),
        "the debt must come from the native shutdown report: {debt:?}"
    );
    // The held member is pending exactly at its registration admission. Its
    // free sibling's unregister usually settles first; when it is still
    // running at the deadline (a loaded host), the native report truthfully
    // names it pending at that runtime unregister, never at admission and
    // never otherwise. The control after this test holds that sibling's
    // unregister deliberately.
    assert!(
        member_debt(&debt.detail, CHILD_WORKERS[0])
            .is_some_and(|entry| entry.contains(ADMISSION_PENDING)),
        "the held member is pending exactly at its registration admission: {debt:?}"
    );
    if let Some(sibling) = member_debt(&debt.detail, CHILD_WORKERS[1]) {
        assert!(
            sibling.contains(UNREGISTER_PENDING) && !sibling.contains(ADMISSION_PENDING),
            "the free member may only be pending at its runtime unregister: {debt:?}"
        );
    }
    assert_root_owned(dir.path());

    // Release the hold. The child actor's dispatch ends once its retained
    // completions settle, so a native shutdown call would then see the
    // closed channel rather than a second report. (`status()` maps a closed
    // actor to its last terminal phase, so it cannot tell.)
    drop(guard);
    tokio::time::timeout(Duration::from_secs(30), async {
        while !matches!(
            child
                .shutdown_with_report(meerkat_mob::ShutdownOptions::default())
                .await,
            Err(MobError::ActorCommandChannelClosed | MobError::ActorReplyChannelClosed)
        ) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the child actor's dispatch ends after its shutdown");
    assert!(
        adapter
            .current_session_registration_witness(&sessions[0])
            .await
            .is_some(),
        "the held member's registration is still current: only the settlement unregisters it"
    );
    let second = runtime
        .clone()
        .stand_down_child_mobs(release_deadline())
        .await;
    assert_eq!(
        second,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 1 },
        "the settled pending unregister clears the debt"
    );
    assert!(
        adapter
            .current_session_registration_witness(&sessions[0])
            .await
            .is_none(),
        "the held member's registration is gone"
    );
    crate::child_mob_storage::ChildMobRootClaim::acquire(
        &crate::child_mob_storage::child_mob_root(dir.path()),
    )
    .expect("the released root is claimable in the same process");
}

/// A child member's admitted runtime unregister still running at the first
/// stand-down's deadline keeps the child root claimed. Once that exact
/// unregister settles, a later stand-down in the same process clears the
/// debt and releases the root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_runtime_unregister_releases_the_root_once_it_settles() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let adapter = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&adapter);
    let runtime = lifetime(dir.path(), &unique("settle-root"), &host, |spec| {
        *captured.lock().expect("adapter slot") = spec.runtime_adapter.clone();
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("lifetime");
    let adapter = adapter
        .lock()
        .expect("adapter slot")
        .clone()
        .expect("the persistent composition carries its runtime adapter");
    let coordinator = coordinator_session(&runtime).await;
    let child = create_child(
        &runtime,
        &MobId::from(unique("settle-child").as_str()),
        coordinator,
    )
    .await;
    let sessions = worker_sessions(&child).await;

    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    // Armed after the root shutdown: the first unregister saga the child
    // stand-down starts holds before it unregisters.
    let (entered, release) = adapter.test_hold_next_unregister_saga();
    let first = runtime
        .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(2))
        .await;
    let crate::child_mob_storage::ChildMobStandDownOutcome::Retained { unsettled } = &first else {
        panic!("a held unregister must leave the first stand-down unsettled: {first:?}");
    };
    let [debt] = unsettled.as_slice() else {
        panic!("one child with debt expected: {unsettled:?}");
    };
    assert_eq!(
        debt.kind,
        crate::child_mob_storage::RetainedChildMobKind::PendingUnregister,
        "{debt:?}"
    );
    assert!(
        debt.detail.contains(UNREGISTER_PENDING) && !debt.detail.contains(ADMISSION_PENDING),
        "the held member is pending at its runtime unregister: {debt:?}"
    );
    assert_root_owned(dir.path());
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .expect("the unregister saga reached the hold")
        .expect("the saga hold reports its entry");

    let _ = release.send(());
    let second = runtime.stand_down_child_mobs(release_deadline()).await;
    assert_eq!(
        second,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 1 },
        "the settled pending unregister clears the debt"
    );
    for session in &sessions {
        assert!(
            adapter
                .current_session_registration_witness(session)
                .await
                .is_none(),
            "every child member's registration is gone"
        );
    }
    crate::child_mob_storage::ChildMobRootClaim::acquire(
        &crate::child_mob_storage::child_mob_root(dir.path()),
    )
    .expect("the released root is claimable in the same process");
}

/// The native report's entry for `worker` within one child's debt detail
/// (`members not settled: [(<identity>, <outcome>), ...]`): from its name up
/// to the next worker's entry.
fn member_debt<'a>(debt: &'a str, worker: &str) -> Option<&'a str> {
    let start = debt.find(worker)?;
    let end = CHILD_WORKERS
        .iter()
        .filter_map(|other| debt.find(other))
        .filter(|position| *position > start)
        .min()
        .unwrap_or(debt.len());
    Some(&debt[start..end])
}

/// The free sibling's pending report is truthful, not a misreport and not a
/// coupling to the held member: with its own unregister saga held before the
/// stand-down reports, the report names it pending at its runtime unregister
/// while the held member stays pending at admission; released while that
/// member is still held, the sibling settles on its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_sibling_unregister_is_reported_pending_and_then_settles_independently() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let adapter = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&adapter);
    let runtime = lifetime(dir.path(), &unique("sibling-root"), &host, |spec| {
        *captured.lock().expect("adapter slot") = spec.runtime_adapter.clone();
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("lifetime");
    let adapter = adapter
        .lock()
        .expect("adapter slot")
        .clone()
        .expect("the persistent composition carries its runtime adapter");
    let coordinator = coordinator_session(&runtime).await;
    let child = create_child(
        &runtime,
        &MobId::from(unique("sibling-child").as_str()),
        coordinator,
    )
    .await;
    let sessions = worker_sessions(&child).await;

    let guard = adapter
        .hold_session_registration_transaction_for_test(&sessions[0])
        .await;
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    // Armed after the root shutdown and before the report: the only
    // unregister saga the child stand-down starts is the sibling's, since the
    // held member's unregister cannot be admitted.
    let (entered, release) = adapter.test_hold_next_unregister_saga();
    let first = runtime
        .stand_down_child_mobs(std::time::Instant::now() + Duration::from_secs(3))
        .await;
    let crate::child_mob_storage::ChildMobStandDownOutcome::Retained { unsettled } = &first else {
        panic!("held members must leave the stand-down unsettled: {first:?}");
    };
    let [debt] = unsettled.as_slice() else {
        panic!("one child with debt expected: {unsettled:?}");
    };
    assert_eq!(
        debt.kind,
        crate::child_mob_storage::RetainedChildMobKind::PendingUnregister,
        "{debt:?}"
    );
    assert!(
        member_debt(&debt.detail, CHILD_WORKERS[0])
            .is_some_and(|entry| entry.contains(ADMISSION_PENDING)),
        "the held member is pending exactly at its registration admission: {debt:?}"
    );
    assert!(
        member_debt(&debt.detail, CHILD_WORKERS[1])
            .is_some_and(|entry| entry.contains(UNREGISTER_PENDING)),
        "the sibling with a held saga is pending at its runtime unregister: {debt:?}"
    );
    tokio::time::timeout(Duration::from_secs(5), entered)
        .await
        .expect("the sibling's unregister saga reached the hold")
        .expect("the saga hold reports its entry");

    // Release only the sibling's saga; the held member stays held.
    let _ = release.send(());
    tokio::time::timeout(Duration::from_secs(30), async {
        while adapter
            .current_session_registration_witness(&sessions[1])
            .await
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the sibling settles while the other member stays held");
    assert!(
        adapter
            .current_session_registration_witness(&sessions[0])
            .await
            .is_some(),
        "the held member is still registered: the sibling settled on its own"
    );
    drop(guard);
}

/// A later owner of a child member's registration keeps it, and a later
/// incarnation of the child is asked at the next stand-down instead of being
/// skipped as clean.
///
/// The first incarnation's stand-down leaves a member's unregister waiting
/// for admission (its registration transaction is held) at the deadline: a
/// pending unregister owed by that incarnation. That stand-down asks the
/// children directly, as a retry does, so the agent mob-tool state's
/// admission stays open. The child is then created again under the same id
/// (a new incarnation the state manages in place of the stopped one), and,
/// once the transaction is free, a later owner reuses the held member's
/// registration in place. The next stand-down asks the new incarnation and
/// follows the old debt only after that: the earlier incarnation's
/// settlement finds the registration handed over, which settles its debt
/// without unregistering it, and the root is released. The control is
/// `a_pending_unregister_admission_releases_the_root_once_it_settles`: with
/// no later owner, the settlement unregisters the member itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_earlier_incarnations_pending_unregister_leaves_a_later_owners_registration() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let adapter = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&adapter);
    let runtime = lifetime(dir.path(), &unique("handover-root"), &host, |spec| {
        *captured.lock().expect("adapter slot") = spec.runtime_adapter.clone();
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("lifetime");
    let adapter = adapter
        .lock()
        .expect("adapter slot")
        .clone()
        .expect("the persistent composition carries its runtime adapter");
    let coordinator = coordinator_session(&runtime).await;
    let child_id = MobId::from(unique("handover-child").as_str());
    let first = create_child(&runtime, &child_id, coordinator).await;
    let sessions = worker_sessions(&first).await;
    let state = runtime.agent_mob_mcp_state().expect("agent mob-tool state");

    let guard = adapter
        .hold_session_registration_transaction_for_test(&sessions[0])
        .await;
    runtime
        .handle()
        .shutdown()
        .await
        .expect("root mob shutdown");
    let (mut seen, mut child_mobs) = (std::collections::BTreeSet::new(), 0);
    runtime
        .stand_down_new_children(
            &state,
            std::time::Instant::now() + Duration::from_secs(3),
            &mut seen,
            &mut child_mobs,
        )
        .await
        .expect("enumerate the children");
    let earlier = crate::child_mob_storage::ChildIncarnation::of(&first);
    assert!(
        runtime
            .process
            .child_mob_root
            .pending_in(child_id.as_str(), &earlier),
        "the first incarnation owes a pending unregister: {:?}",
        runtime.process.child_mob_root.outcome(child_mobs)
    );

    // The first incarnation's actor exits; its member's registration stays
    // current, since only its settlement would unregister it.
    drop(guard);
    tokio::time::timeout(Duration::from_secs(30), async {
        while !matches!(
            first
                .shutdown_with_report(meerkat_mob::ShutdownOptions::default())
                .await,
            Err(MobError::ActorCommandChannelClosed | MobError::ActorReplyChannelClosed)
        ) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the first incarnation's actor exits after its shutdown");
    let registration = adapter
        .current_session_registration_witness(&sessions[0])
        .await
        .expect("the held member's registration is still current");

    // The child again under the same id: a new incarnation, which the state
    // now manages in place of the stopped one.
    let model: Arc<dyn LlmClient> = host.model.clone();
    let later = MobBuilder::new(child_definition(&child_id), MobStorage::in_memory())
        .with_session_service(
            runtime
                .session_service()
                .expect("the runtime's session service")
                .clone(),
        )
        .with_default_llm_client(model)
        .create()
        .await
        .expect("the later incarnation");
    state
        .try_mob_insert_handle(child_id.clone(), later.clone())
        .await
        .expect("the state manages the later incarnation");
    // A later owner reuses the held member's registration in place.
    adapter
        .register_session(sessions[0].clone())
        .await
        .expect("a later owner reuses the registration");
    assert_eq!(
        adapter
            .current_session_registration_witness(&sessions[0])
            .await
            .as_ref(),
        Some(&registration),
        "the reuse keeps the exact registration"
    );

    let second = runtime.stand_down_child_mobs(release_deadline()).await;
    assert_eq!(
        second,
        crate::child_mob_storage::ChildMobStandDownOutcome::Released { child_mobs: 1 },
        "the earlier incarnation's debt settles as handed over, and the later incarnation \
         shut down cleanly"
    );
    let status = later.status_observation_snapshot();
    assert!(
        !matches!(
            status,
            meerkat_mob::MobState::Creating | meerkat_mob::MobState::Running
        ),
        "the later incarnation was asked, not skipped as clean: {status:?}"
    );
    assert_eq!(
        adapter
            .current_session_registration_witness(&sessions[0])
            .await
            .as_ref(),
        Some(&registration),
        "the earlier incarnation's debt never unregisters the later owner's registration"
    );
}

/// Unrelated ingress: worker-b's input while worker-a's cleanup is held.
const SIBLING_INPUT: &str = "acceptance-sibling-input";
/// worker-a's own input while its cleanup is held.
const HELD_MEMBER_INPUT: &str = "acceptance-held-member-input";
/// The member created while worker-a's cleanup is held.
const NEW_WORKER: &str = "worker-c";

/// Cleanup does not stall ingress. worker-a's retirement parks its runtime
/// unregister saga at the existing test hold, an awaited oneshot, so no
/// runtime worker is blocked. While it is held, worker-a's own input gets its
/// concrete native answer, worker-b's unrelated input is admitted and its turn
/// completes, and a new member is created and registered. Released, the
/// retirement completes and each admitted input reached exactly one turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ingress_is_answered_while_a_member_cleanup_is_held() {
    // Run alone: ingress hops onto Core's process-wide machine cleanup
    // dispatcher. The held unregister saga is not on that dispatcher: it is
    // tokio::spawn on this test's ambient runtime (meerkat-runtime
    // session_management.rs:8390-8402), and the hold awaits there
    // (11129-11139).
    if !crate::test_process_isolation::run_body_in_isolated_process(
        module_path!(),
        "ingress_is_answered_while_a_member_cleanup_is_held",
    ) {
        return;
    }
    // A hang guard for each answer: it bounds a row whose mob never
    // answers, and says nothing of how fast a mob answers. The row does not
    // have to fit Core's bound for a retirement's caller (thirty seconds):
    // whether the retirement is still held is read from the retirement's
    // own watch below, not from whether its caller still waits. Beside the
    // rest of the library's rows, on a host with fewer free processors than
    // runnable threads, these answers have taken longer than that bound.
    let answer_bound = Duration::from_mins(2);
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let adapter = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&adapter);
    let runtime = lifetime(dir.path(), &unique("ingress-root"), &host, |spec| {
        *captured.lock().expect("adapter slot") = spec.runtime_adapter.clone();
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("lifetime");
    let adapter = adapter
        .lock()
        .expect("adapter slot")
        .clone()
        .expect("the persistent composition carries its runtime adapter");
    let coordinator = coordinator_session(&runtime).await;
    let child_id = MobId::from(unique("ingress-child").as_str());
    let child = create_child(&runtime, &child_id, coordinator).await;
    let sessions = worker_sessions(&child).await;
    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    let spec = BoundedResultSpec::new("turn", 4096).expect("bounded result spec");
    let input =
        |text: &str| WorkSpec::new(ContentInput::Text(text.to_string()), WorkOrigin::Internal);

    // Lengthen the plain unregister's caller grace (2 s by default) so the
    // retirement waits on the held saga instead of answering in progress
    // while the test still holds it.
    adapter.test_set_unregister_caller_wait_grace(Duration::from_mins(2));
    let (entered, release) = adapter.test_hold_next_unregister_saga();
    // The member the retirement is asked of: the watch below is its own.
    let asked_of = child
        .get_member(&AgentIdentity::from(CHILD_WORKERS[0]))
        .await
        .expect("roster read")
        .expect("worker-a is seated")
        .generation;
    // The retire's answer and how long after the ask it came, taken where
    // the retire returns.
    let retiring = {
        let child = child.clone();
        tokio::spawn(async move {
            let asked_at = std::time::Instant::now();
            let answer = child.retire(AgentIdentity::from(CHILD_WORKERS[0])).await;
            (answer, asked_at.elapsed())
        })
    };
    tokio::time::timeout(answer_bound, entered)
        .await
        .expect("worker-a's unregister saga reached the hold")
        .expect("the saga hold reports its entry");
    // The retirement is the mob's own from its durable start: its caller
    // may be answered that it is in progress, and it goes on.
    let mut retirement = child
        .retirement_settlement(&AgentIdentity::from(CHILD_WORKERS[0]))
        .expect("the mob publishes worker-a's retirement");
    assert!(
        retirement.generation() == asked_of,
        "the retirement the mob publishes is of the member the retire was asked of: {:?} and \
         {asked_of:?}",
        retirement.generation()
    );

    // Unrelated ingress succeeds: admitted, and its turn completes.
    let sibling = tokio::time::timeout(
        answer_bound,
        child.start_work_for_identity_bounded(
            AgentIdentity::from(CHILD_WORKERS[1]),
            input(SIBLING_INPUT),
            HandlingMode::Queue,
            spec.clone(),
        ),
    )
    .await
    .expect("worker-b's ingress is answered while worker-a's cleanup is held")
    .expect("worker-b's ingress is admitted while worker-a's cleanup is held");
    tokio::time::timeout(answer_bound, sibling.wait_bounded(spec.clone()))
        .await
        .expect("worker-b's turn completes while worker-a's cleanup is held")
        .expect("worker-b's turn succeeds");

    // The held member's own ingress gets its concrete native answer.
    let held_member = tokio::time::timeout(
        answer_bound,
        child.start_work_for_identity_bounded(
            AgentIdentity::from(CHILD_WORKERS[0]),
            input(HELD_MEMBER_INPUT),
            HandlingMode::Queue,
            spec.clone(),
        ),
    )
    .await
    .expect("worker-a's ingress is answered while its cleanup is held");
    // The retirement has already removed worker-a's machine-owned session
    // binding while worker-a is still Retiring, so admission refuses the work
    // at once with the mob machine's own typed refusal for a retiring member.
    assert!(
        matches!(
            &held_member,
            Err(meerkat_mob::MobError::MemberNotFound(member))
                if member == &AgentIdentity::from(CHILD_WORKERS[0])
        ),
        "worker-a's ingress during its held cleanup: {:?}",
        held_member.as_ref().map(|_| "admitted")
    );

    // A new member is created and registered.
    tokio::time::timeout(
        answer_bound,
        state.mob_spawn(
            &child_id,
            ProfileName::from("worker"),
            AgentIdentity::from(NEW_WORKER),
            Some(MobRuntimeMode::TurnDriven),
            None,
            None,
        ),
    )
    .await
    .expect("member creation is answered while worker-a's cleanup is held")
    .expect("a new member is created while worker-a's cleanup is held");
    let created = child
        .resolve_bridge_session_id(&AgentIdentity::from(NEW_WORKER))
        .await
        .expect("the new member's session");
    assert!(
        adapter
            .current_session_registration_witness(&created)
            .await
            .is_some(),
        "the new member is registered"
    );

    // The cleanup was genuinely held throughout.
    assert!(
        adapter
            .current_session_registration_witness(&sessions[0])
            .await
            .is_some(),
        "worker-a's cleanup is still held: its registration stands"
    );
    assert!(
        !retirement.current().is_settled(),
        "worker-a's retirement is still waiting on its held cleanup: {:?}",
        retirement.current()
    );

    let _ = release.send(());
    let ended = tokio::time::timeout(answer_bound, retirement.settled())
        .await
        .expect("the retirement ends once its cleanup is released");
    assert!(
        matches!(ended, Some(meerkat_mob::RetirementSettlement::Retired)),
        "worker-a's retirement completes once its cleanup is released: {ended:?}"
    );
    // Its caller was answered that it completed, or, where the answers
    // above outlasted Core's bound for a retirement's caller, that it was
    // in progress: that answer is taken only when it came that long after
    // the ask. The bound is meerkat-mob's `MEMBER_RETIRE_TOTAL_TIMEOUT`
    // (`runtime/provisioner.rs`), thirty seconds in the build this binary
    // links; the constant is private to that crate, so its value is
    // written here.
    let callers_bound = Duration::from_secs(30);
    let (retired, answered_after) = tokio::time::timeout(answer_bound, retiring)
        .await
        .expect("the retirement's caller is answered")
        .expect("the retirement task");
    println!(
        "ROW: worker-a's retire answered its caller {retired:?} {:.1} s after the ask",
        answered_after.as_secs_f64()
    );
    let in_progress = retired
        .as_ref()
        .is_err_and(meerkat_mob::MobError::is_retirement_in_progress);
    assert!(
        retired.is_ok() || (in_progress && answered_after >= callers_bound),
        "worker-a's retirement answers its caller: {retired:?} {:.1} s after the ask",
        answered_after.as_secs_f64()
    );
    tokio::time::timeout(answer_bound, async {
        while adapter
            .current_session_registration_witness(&sessions[0])
            .await
            .is_some()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("worker-a's registration clears after the release");

    assert_eq!(
        host.model.requests_carrying(SIBLING_INPUT),
        1,
        "worker-b's input reached exactly one turn"
    );
    assert_eq!(
        host.model.requests_carrying(HELD_MEMBER_INPUT),
        0,
        "worker-a's refused input reached no turn"
    );
}

// ---------------------------------------------------------------------------
// R2: process-bound child mobs stay the default and are not restored
// ---------------------------------------------------------------------------

#[test]
fn process_bound_child_mobs_are_not_restored() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("bound:1", dir.path());
    assert!(
        !crate::child_mob_storage::child_mob_root(dir.path()).exists(),
        "process-bound child mobs never open the child root"
    );
    run_lifetime("bound:2", dir.path());
}

// ---------------------------------------------------------------------------
// R3: maintenance enumerates the child databases; destroy removes them
// ---------------------------------------------------------------------------

fn child_event_logs(dir: &Path) -> Vec<PathBuf> {
    crate::child_mob_storage::child_mob_databases(dir)
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("mob--"))
        })
        .collect()
}

#[test]
fn storage_maintenance_covers_the_child_databases() {
    let dir = tempfile::tempdir().expect("state dir");
    run_lifetime("maint:1", dir.path());

    // The lifetime process has exited, so the child root is free and no
    // store is open.
    let child_root = crate::child_mob_storage::child_mob_root(dir.path());
    let children = crate::child_mob_storage::child_mob_databases(dir.path());
    assert_eq!(child_event_logs(dir.path()).len(), 1, "{children:?}");
    assert!(
        children.contains(&child_root.join(REALM_PROFILE_DATABASE)),
        "the durable realm profile store is enumerated: {children:?}"
    );
    let fenced = crate::storage_migrate::enumerate_state_dir_databases(dir.path());
    for child in &children {
        assert!(fenced.contains(child), "{} is not fenced", child.display());
    }
    let diagnosis = crate::storage_doctor::diagnose_state_dir_blocking(
        &meerkat_core::storage_diagnostics::DiagnoseScope::new(vec![dir.path().to_path_buf()]),
        None,
    );
    let inventoried: Vec<&Path> = diagnosis
        .inventory
        .iter()
        .flat_map(|entry| entry.databases.iter().map(|db| db.path.as_path()))
        .collect();
    for child in &children {
        assert!(
            inventoried.contains(&child.as_path()),
            "{} is not inventoried",
            child.display()
        );
    }
    let report = crate::storage_migrate::migrate_state_dir(
        dir.path(),
        crate::storage_migrate::MigrateMode::Apply,
        None,
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    for child in &children {
        assert!(
            report.ledger.iter().any(|entry| &entry.database == child
                && entry.domain == "mob"
                && entry.after.is_some()),
            "{} has no applied `mob` ledger row",
            child.display()
        );
    }

    // A destroyed child leaves no event log behind and is not restored.
    run_lifetime("maint:2", dir.path());
    assert!(
        child_event_logs(dir.path()).is_empty(),
        "a destroyed child leaves no event log"
    );
    run_lifetime("maint:3", dir.path());
}

// ---------------------------------------------------------------------------
// R5: a storage-only late selection rebuilds; explicit ProcessBound never opens
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_late_storage_only_selection_rebuilds_the_agent_state() {
    let dir = tempfile::tempdir().expect("state dir");
    let mut spec = composed_spec(dir.path(), custody_free_storage());
    let initial = spec.agent_mob_mcp_state.clone().expect("initial state");
    let generation = initial
        .continuation_binding_generation()
        .expect("initial continuation binding");
    // Storage is the only changed input: empty child policy, same (absent)
    // participant store.
    spec = spec.with_child_mob_storage(durable(dir.path()));
    spec.apply_agent_mob_child_policy()
        .expect("apply the durable child root");
    let state = spec.agent_mob_mcp_state.as_ref().expect("final state");
    assert!(!Arc::ptr_eq(&initial, state));
    assert_ne!(state.continuation_binding_generation(), Some(generation));
    let child_root = crate::child_mob_storage::child_mob_root(dir.path());
    assert_eq!(
        spec.child_mob_root_claim
            .as_ref()
            .map(|claim| claim.root().to_path_buf()),
        Some(child_root.clone())
    );
    // D2: the native durable realm-profile store sits under the overlay.
    assert!(child_root.join(REALM_PROFILE_DATABASE).is_file());
    // D3: with no root custody, the state's default custody became durable.
    assert!(
        meerkat_mob_mcp::MobMcpState::persistent_forked_participant_store_path(dir.path())
            .is_file()
    );
    // R7: councils use Meta's canonical council slot.
    assert!(
        MetaStorageLayout::with_injected_roots(dir.path().to_path_buf(), None)
            .council_db()
            .is_file()
    );
}

/// A composed spec over a persistent root mob storage that records its Meta
/// layout and makes no child-mob selection.
fn persistent_root_spec(dir: &Path) -> MobBootstrapSpec {
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("root mob storage");
    composed_spec(dir, storage)
        .with_mob_storage_provenance(provenance)
        .with_meta_storage_layout(MetaStorageLayout::with_injected_roots(
            dir.to_path_buf(),
            None,
        ))
}

#[tokio::test]
async fn an_absent_selection_is_durable_only_over_a_persistent_root() {
    // Persistent root, recorded layout: the default claims the durable root.
    let dir = tempfile::tempdir().expect("state dir");
    let mut spec = persistent_root_spec(dir.path());
    spec.apply_agent_mob_child_policy()
        .expect("the default durable root opens");
    assert!(spec.child_mob_root_claim.is_some());
    assert_eq!(spec.child_mob_storage, Some(durable(dir.path())));
    drop(spec);

    // No persistent root: process-bound, nothing opened.
    let dir = tempfile::tempdir().expect("state dir");
    let mut spec = composed_spec(dir.path(), custody_free_storage()).with_meta_storage_layout(
        MetaStorageLayout::with_injected_roots(dir.path().to_path_buf(), None),
    );
    spec.apply_agent_mob_child_policy()
        .expect("process-bound child mobs open nothing");
    assert!(spec.child_mob_root_claim.is_none());
    assert!(!crate::child_mob_storage::child_mob_root(dir.path()).exists());

    // Persistent root but no recorded layout: a typed refusal, never an
    // implicit process-bound fallback, and nothing is opened.
    let dir = tempfile::tempdir().expect("state dir");
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.path().join("mob.sqlite3"))
            .expect("root mob storage");
    let mut spec = composed_spec(dir.path(), storage).with_mob_storage_provenance(provenance);
    assert!(matches!(
        child_storage_error(spec.apply_agent_mob_child_policy()),
        ChildMobStorageError::LayoutNotRecorded
    ));
    assert!(spec.child_mob_root_claim.is_none());
    assert!(!crate::child_mob_storage::child_mob_root(dir.path()).exists());

    // A recorded layout declared ephemeral is refused, not replaced.
    let dir = tempfile::tempdir().expect("state dir");
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.path().join("mob.sqlite3"))
            .expect("root mob storage");
    let mut spec = composed_spec(dir.path(), storage)
        .with_mob_storage_provenance(provenance)
        .with_meta_storage_layout(MetaStorageLayout::declared_ephemeral(
            dir.path().join("scratch"),
        ));
    assert!(matches!(
        child_storage_error(spec.apply_agent_mob_child_policy()),
        ChildMobStorageError::DeclaredEphemeralLayout { .. }
    ));
    assert!(spec.child_mob_root_claim.is_none());

    // An explicit process-bound choice over a persistent root is preserved.
    let dir = tempfile::tempdir().expect("state dir");
    let mut spec =
        persistent_root_spec(dir.path()).with_child_mob_storage(ChildMobStorage::ProcessBound);
    spec.apply_agent_mob_child_policy()
        .expect("explicit process-bound is honored");
    assert!(spec.child_mob_root_claim.is_none());
    assert!(!crate::child_mob_storage::child_mob_root(dir.path()).exists());
}

#[tokio::test]
async fn an_explicit_process_bound_selection_never_opens_the_child_root() {
    let dir = tempfile::tempdir().expect("state dir");
    // An unusable child root: a regular file where the directory would be.
    let child_root = crate::child_mob_storage::child_mob_root(dir.path());
    std::fs::write(&child_root, b"not a directory").expect("occupy the child root");
    let mut spec = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()))
        .with_child_mob_storage(ChildMobStorage::ProcessBound);
    spec.apply_agent_mob_child_policy()
        .expect("process-bound child mobs open nothing");
    assert!(spec.child_mob_root_claim.is_none());
    assert!(child_root.is_file());
}

#[tokio::test]
async fn durable_child_mobs_refuse_process_bound_participant_custody() {
    let dir = tempfile::tempdir().expect("state dir");
    // In-memory root storage carries in-memory custody and declares no
    // persistent provenance.
    let mut spec = composed_spec(dir.path(), MobStorage::in_memory())
        .with_child_mob_storage(durable(dir.path()));
    assert!(matches!(
        child_storage_error(spec.apply_agent_mob_child_policy()),
        ChildMobStorageError::ProcessBoundParticipantCustody
    ));
    assert!(spec.child_mob_root_claim.is_none());
    assert!(!crate::child_mob_storage::child_mob_root(dir.path()).exists());
}

// ---------------------------------------------------------------------------
// R6: authored realm profiles survive under the definition overlay
// ---------------------------------------------------------------------------

#[tokio::test]
async fn authored_realm_profiles_survive_under_the_definition_overlay() {
    let dir = tempfile::tempdir().expect("state dir");
    let authored = inline_profile("shared", "gpt-5.5");
    let inline = inline_profile("shared", "gpt-5.5-mini");
    let profile_store = |spec: &MobBootstrapSpec| {
        spec.agent_mob_mcp_state
            .as_ref()
            .and_then(|state| state.realm_profile_store().cloned())
            .expect("realm profile store")
    };

    // Lifetime A: no inline profile; an agent authors "shared".
    let mut spec = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    spec.apply_agent_mob_child_policy().expect("lifetime A");
    profile_store(&spec)
        .create("shared", &authored)
        .await
        .expect("author a realm profile");
    drop(spec);

    // Lifetime B: the definition now carries an inline "shared". It wins on
    // read, refuses mutation, and the authored row stays underneath.
    let mut definition = root_definition(&unique("overlay"));
    definition.profiles.insert(
        ProfileName::from("shared"),
        meerkat_mob::ProfileBinding::Inline(Box::new(inline.clone())),
    );
    let mut spec = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    spec.definition = definition;
    spec.apply_agent_mob_child_policy().expect("lifetime B");
    let store = profile_store(&spec);
    assert_eq!(
        store
            .get("shared")
            .await
            .expect("read")
            .map(|row| row.profile),
        Some(inline.clone())
    );
    assert!(store.update("shared", &inline, 1).await.is_err());
    drop(store);
    drop(spec);

    // Lifetime C: the inline definition is gone; the unchanged authored row
    // is visible again.
    let mut spec = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    spec.apply_agent_mob_child_policy().expect("lifetime C");
    assert_eq!(
        profile_store(&spec)
            .get("shared")
            .await
            .expect("read")
            .map(|row| row.profile),
        Some(authored)
    );
}

// ---------------------------------------------------------------------------
// R8: durable composition fails closed
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_second_owner_is_refused_until_the_first_composition_is_dropped() {
    let dir = tempfile::tempdir().expect("state dir");
    let mut first = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    first.apply_agent_mob_child_policy().expect("first owner");
    // Refused even though the child root is still empty.
    let mut second = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    assert!(matches!(
        child_storage_error(second.apply_agent_mob_child_policy()),
        ChildMobStorageError::AlreadyClaimed { .. }
    ));
    // The default is no way around the claim: an absent selection over a
    // persistent root resolves to the same durable root and is refused too.
    let mut defaulted = persistent_root_spec(dir.path());
    assert!(matches!(
        child_storage_error(defaulted.apply_agent_mob_child_policy()),
        ChildMobStorageError::AlreadyClaimed { .. }
    ));
    drop(first);
    let mut successor = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    successor.apply_agent_mob_child_policy().expect(
        "a successor is admitted once the first composition, which started nothing, is dropped",
    );
}

#[tokio::test]
async fn an_unusable_child_root_fails_composition() {
    let dir = tempfile::tempdir().expect("state dir");
    std::fs::write(
        crate::child_mob_storage::child_mob_root(dir.path()),
        b"not a directory",
    )
    .expect("occupy the child root");
    let mut spec = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    assert!(matches!(
        child_storage_error(spec.apply_agent_mob_child_policy()),
        ChildMobStorageError::RootUnavailable { .. }
    ));
}

#[tokio::test]
async fn an_unreadable_council_store_fails_composition() {
    let dir = tempfile::tempdir().expect("state dir");
    // A directory where the council database belongs: present, unopenable.
    std::fs::create_dir_all(
        MetaStorageLayout::with_injected_roots(dir.path().to_path_buf(), None).council_db(),
    )
    .expect("occupy the council path");
    let mut spec = composed_spec(dir.path(), custody_free_storage())
        .with_child_mob_storage(durable(dir.path()));
    assert!(matches!(
        child_storage_error(spec.apply_agent_mob_child_policy()),
        ChildMobStorageError::CouncilStore(_)
    ));
}

#[tokio::test]
async fn a_declared_ephemeral_layout_cannot_hold_durable_child_mobs() {
    let dir = tempfile::tempdir().expect("scratch dir");
    let mut spec = composed_spec(dir.path(), custody_free_storage()).with_child_mob_storage(
        ChildMobStorage::Durable(MetaStorageLayout::declared_ephemeral(
            dir.path().to_path_buf(),
        )),
    );
    assert!(matches!(
        child_storage_error(spec.apply_agent_mob_child_policy()),
        ChildMobStorageError::DeclaredEphemeralLayout { .. }
    ));
    assert!(!crate::child_mob_storage::child_mob_root(dir.path()).exists());
}

/// The weak identity-runtime back-link holds none of the runtime's
/// composition. With agent mob tools composed and the identity runtime
/// installed in the composition's slot, and before any shutdown,
/// downgrading the public view adds no strong reference to the composition
/// release, the identity runtime slot, the session service, the mob-tool
/// state or the identity runtime itself. A cloned `MobRuntime` observer
/// (2098603c) added to the release (`observer -> CompositionRelease -> tool
/// slot -> identity runtime slot`), and an observer `MobHandle` (204060a4)
/// still added to the session service. It still upgrades while the mob is
/// owned, and not after the idle mob's admission closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_weak_identity_runtime_retains_none_of_the_agent_tool_composition() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let runtime = lifetime(dir.path(), &unique("weak-composition"), &host, |spec| spec)
        .await
        .expect("lifetime");
    assert!(
        runtime.agent_mob_mcp_state().is_some(),
        "agent mob tools are composed"
    );
    let identity = Arc::new(
        crate::identity_first::IdentityRuntime::new(crate::identity_first::IdentityRuntimeConfig {
            continuity_store: Arc::new(
                crate::identity_first::LocalContinuityStore::in_memory().expect("continuity store"),
            ),
            lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
            runtime_instance_id: "weak-composition".to_string(),
            has_runtime_store: true,
            durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
            bridge: None,
            default_timeout: None,
        })
        // Like the composition: the identity runtime's own non-owning mob handle.
        .with_runtime_services(crate::identity_first::AgentRuntimeServices::new(
            runtime.handle().observer(),
        )),
    );
    runtime.install_identity_runtime_authority(Arc::clone(&identity));
    let counts = |runtime: &MobRuntime| {
        (
            runtime
                .process
                .composition_release
                .as_ref()
                .map(|release| Arc::strong_count(&release.0)),
            Some(Arc::strong_count(runtime.identity_plane().slot())),
            runtime
                .process
                .session_service
                .as_ref()
                .map(Arc::strong_count),
            runtime
                .process
                .agent_mob_mcp_state
                .as_ref()
                .map(Arc::strong_count),
        )
    };
    let view =
        crate::identity_first::PublicIdentityRuntime::new(Arc::clone(&identity), runtime.clone());
    let before = (counts(&runtime), Arc::strong_count(&identity));
    assert!(
        before.0.0.is_some() && before.0.1.is_some(),
        "the composition release and the identity runtime slot exist"
    );
    // The composition's own background work (the agent mob-tool state's
    // restore passes and sweeps, which bootstrap starts, hold the state and
    // its session service while they run) can take or drop strong references
    // between any two reads, however long the test waits first, so the reads
    // around one downgrade cannot be compared for equality. A strong
    // reference a link held would be held once per link: `LINKS` links held
    // together move such a count by `LINKS`, far beyond what that background
    // work moves it by.
    const LINKS: usize = 1024;
    let weak = view.downgrade();
    let more_links = (1..LINKS).map(|_| view.downgrade()).collect::<Vec<_>>();
    let ((release, slot, service, state), identity_count) = before;
    let ((release_now, slot_now, service_now, state_now), identity_now) =
        (counts(&runtime), Arc::strong_count(&identity));
    for (part, held, now) in [
        ("composition release", release, release_now),
        ("identity runtime slot", slot, slot_now),
        ("session service", service, service_now),
        ("mob-tool state", state, state_now),
        ("identity runtime", Some(identity_count), Some(identity_now)),
    ] {
        assert!(
            now.unwrap_or(0) < held.unwrap_or(0) + LINKS / 2,
            "the weak links hold strong references to the {part}: {held:?} before {LINKS} links, {now:?} with them"
        );
    }
    drop(more_links);

    drop(view);
    let upgraded = weak.upgrade().expect("upgrades while the mob is owned");
    assert!(Arc::ptr_eq(upgraded.runtime(), &identity));
    drop(upgraded);

    // Releasing the last public owner lets the idle mob close its
    // admission; the weak link is not an owner, so it does not hold it open.
    let mut closed = runtime.handle().observer().admission_closed();
    runtime.clear_identity_runtime_authority();
    drop(runtime);
    tokio::time::timeout(Duration::from_secs(10), async {
        while closed.borrow_and_update().is_none() {
            if closed.changed().await.is_err() {
                return;
            }
        }
    })
    .await
    .expect("the idle mob closes once its owners are gone");
    assert!(closed.borrow().is_some(), "admission closed");
    assert!(
        weak.upgrade().is_none(),
        "no public owner after the admission closed"
    );
}

/// A bundle offered to child mobs is forwarded to child mob creation like a
/// child-available one, so a create can check its profiles' opt-ins against
/// the offer even when nothing else is forwarded. A host-only bundle alone
/// forwards nothing.
#[test]
fn an_offered_bundle_is_forwarded_to_child_mob_creation() {
    let dir = tempfile::tempdir().expect("dir");
    let forwards = |availability| {
        let tools: Arc<dyn meerkat_core::AgentToolDispatcher> =
            Arc::new(HostTools(Arc::new(Mutex::new(Vec::new()))));
        !MobBootstrapSpec::ephemeral(
            root_definition(&unique("mob-offer")),
            meerkat_mob::MobStorage::in_memory(),
            dir.path().to_path_buf(),
            4,
            None,
        )
        .expect("spec")
        .register_tool_bundle_with_availability("host", tools, availability)
        .agent_mob_child_policy()
        .is_empty()
    };
    assert!(forwards(
        meerkat_mob_mcp::ChildToolBundleAvailability::ChildOffered
    ));
    assert!(forwards(
        meerkat_mob_mcp::ChildToolBundleAvailability::ChildAvailable
    ));
    assert!(!forwards(
        meerkat_mob_mcp::ChildToolBundleAvailability::HostOnly
    ));
}

// ---------------------------------------------------------------------------
// The launch's member auth binding reaches the root mob and the child mobs
// ---------------------------------------------------------------------------

/// A member auth binding goes into the launch's composition, for the spawns
/// of every mob the launch hosts, and is child policy too: the agent
/// mob-tool state is rebuilt with it at bootstrap, so the child mobs agents
/// create build their members with the binding.
#[tokio::test]
async fn a_member_auth_binding_reaches_the_root_and_the_child_mobs() {
    let dir = tempfile::tempdir().expect("state dir");
    let binding = meerkat_core::AuthBindingRef {
        realm: meerkat_core::RealmId::parse("native-team").expect("realm id"),
        binding: meerkat_core::BindingId::parse("b").expect("binding id"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    };
    let mut spec =
        composed_spec(dir.path(), custody_free_storage()).with_member_auth_binding(binding.clone());
    assert!(
        spec.launch_mob_composition()
            .member_auth_binding_customizer
            .is_some(),
        "the spawns of every mob the launch hosts carry the binding"
    );
    let policy = spec.agent_mob_child_policy();
    assert_eq!(policy.member_auth_binding, Some(binding));
    assert!(!policy.is_empty(), "the binding is child policy to forward");
    let initial = spec.agent_mob_mcp_state.clone().expect("initial state");
    spec.apply_agent_mob_child_policy()
        .expect("apply the child policy");
    let state = spec.agent_mob_mcp_state.as_ref().expect("final state");
    assert!(
        !Arc::ptr_eq(&initial, state),
        "the agent mob-tool state is rebuilt with the binding"
    );
}

/// The realm document the end-to-end binding row builds its members from:
/// binding `b`, on the realm whose default is `a`. The scripted model answers
/// every turn, so no key is ever resolved.
const BOUND_REALM_DOCUMENT: &str = r#"
[realm.native-team]
default_binding = "a"

[realm.native-team.backend.openai_main]
provider = "openai"
backend_kind = "openai_api"

[realm.native-team.auth.key_a]
provider = "openai"
auth_method = "api_key"
source = { kind = "env", env = "CHILD_MOB_BINDING_TEST_KEY_A" }

[realm.native-team.auth.key_b]
provider = "openai"
auth_method = "api_key"
source = { kind = "env", env = "CHILD_MOB_BINDING_TEST_KEY_B" }

[realm.native-team.binding.a]
backend_profile = "openai_main"
auth_profile = "key_a"

[realm.native-team.binding.b]
backend_profile = "openai_main"
auth_profile = "key_b"
"#;

fn native_team_binding(binding: &str) -> meerkat_core::AuthBindingRef {
    meerkat_core::AuthBindingRef {
        realm: meerkat_core::RealmId::parse("native-team").expect("realm id"),
        binding: meerkat_core::BindingId::parse(binding).expect("binding id"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    }
}

/// The members' configuration as a launch with `runtime_options.native_realm`
/// reads it: the realm document above, on disk under `root`, read through
/// the gateway's native realm reader.
async fn native_team_config(root: &Path) -> Config {
    let realms = root.join("realms");
    meerkat_store::ensure_realm_manifest_in(&realms, "native-team", None, None)
        .await
        .expect("the realm manifest");
    std::fs::write(
        meerkat_store::realm_paths_in(&realms, "native-team").config_path,
        BOUND_REALM_DOCUMENT,
    )
    .expect("the realm document");
    std::fs::create_dir_all(root.join("home")).expect("the user configuration root");
    std::fs::create_dir_all(root.join("context")).expect("the context root");
    let selection = crate::native_realm::NativeRealmSelection::parse(&json!({
        "realm_id": "native-team",
        "context_root": root.join("context"),
        "state_root": realms,
        "user_config_root": root.join("home"),
    }))
    .expect("a native realm");
    crate::native_realm::read_native_realm_config(&selection)
        .await
        .expect("the native realm's configuration")
}

/// A persistent lifetime whose members build from `config` with `binding`:
/// the stock persistent composition with the scripted model, a durable
/// child root, and the launch's member auth binding.
async fn bound_lifetime(
    dir: &Path,
    mob_id: &str,
    host: &Host,
    config: Config,
    binding: meerkat_core::AuthBindingRef,
) -> MobRuntime {
    configured_lifetime(dir, mob_id, host, config, Some(binding)).await
}

/// [`bound_lifetime`], with the launch's member auth binding only when
/// `binding` names one.
async fn configured_lifetime(
    dir: &Path,
    mob_id: &str,
    host: &Host,
    config: Config,
    binding: Option<meerkat_core::AuthBindingRef>,
) -> MobRuntime {
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("root mob storage");
    let spec = MobBootstrapSpec::persistent_inner(
        root_definition(mob_id),
        storage,
        provenance,
        dir.to_path_buf(),
        8,
        None,
        false,
        None,
        None,
        None,
        CapabilityFlags::default(),
        None,
        Some(config),
    )
    .await
    .expect("persistent spec")
    .with_child_mob_storage(durable(dir));
    let mut spec = match binding {
        Some(binding) => spec.with_member_auth_binding(binding),
        None => spec,
    };
    let model: Arc<dyn LlmClient> = host.model.clone();
    spec.options.default_llm_client = Some(model);
    Box::pin(MobRuntime::bootstrap(spec))
        .await
        .expect("bootstrap the lifetime")
}

/// One plain turn of `worker` in `child`, so its session commits a
/// checkpoint.
async fn run_plain_turn(child: &MobHandle, worker: &str) {
    let spec = BoundedResultSpec::new("turn", 4096).expect("bounded result spec");
    let work = child
        .start_work_for_identity_bounded(
            AgentIdentity::from(worker),
            WorkSpec::new(ContentInput::Text("go".to_string()), WorkOrigin::Internal),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("start a turn");
    tokio::time::timeout(Duration::from_mins(1), work.wait_bounded(spec))
        .await
        .expect("turn completes within the failure bound")
        .expect("turn succeeds");
}

/// `(mob, member, auth binding)` of every member session the lifetime's
/// session store holds, read from each session's own record: the binding
/// the member was built with, never the option a launch sent.
async fn recorded_member_bindings(
    dir: &Path,
) -> Vec<(String, String, Option<meerkat_core::AuthBindingRef>)> {
    use meerkat::SessionStore as _;
    let store = meerkat_store::SqliteSessionStore::open(
        MetaStorageLayout::with_injected_roots(dir.to_path_buf(), None).runtime_db(),
    )
    .expect("open the session store");
    let mut recorded = Vec::new();
    for meta in store
        .list(meerkat::SessionFilter::default())
        .await
        .expect("list the sessions")
    {
        let Some(session) = store.load(&meta.id).await.expect("load a session") else {
            continue;
        };
        let Some(metadata) = session
            .try_session_metadata()
            .expect("decode the session metadata")
        else {
            continue;
        };
        if let Some(member) = metadata.mob_member_binding {
            recorded.push((member.mob_id, member.member, metadata.auth_binding));
        }
    }
    recorded
}

/// End to end, with the binding customizer composed as the stdio gateway
/// composes it: the root mob's member and the members of a child mob an
/// agent creates through the agent mob-tool state each record the launch's
/// binding on their own session, and a spawn into the child that names
/// another binding is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_auth_binding_is_recorded_by_the_members_of_a_child_mob() {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let binding = native_team_binding("b");
    let runtime = bound_lifetime(
        dir.path(),
        &unique("bound-root"),
        &host,
        native_team_config(native.path()).await,
        binding.clone(),
    )
    .await;
    let coordinator = coordinator_session(&runtime).await;
    let child_id = MobId::from(unique("bound-child").as_str());
    let child = create_child(&runtime, &child_id, coordinator).await;
    for worker in CHILD_WORKERS {
        run_plain_turn(&child, worker).await;
    }

    let refused = runtime
        .agent_mob_mcp_state()
        .expect("agent mob state")
        .mob_spawn_spec(
            &child_id,
            SpawnMemberSpec::new(ProfileName::from("worker"), AgentIdentity::from("rogue"))
                .with_auth_binding(native_team_binding("a")),
        )
        .await;
    assert!(
        refused.is_err(),
        "a child spawn that names another binding is refused: {refused:?}"
    );
    drop(child);
    stand_down_released(runtime, 1).await;

    let recorded = recorded_member_bindings(dir.path()).await;
    let child_mob = child_id.to_string();
    for worker in CHILD_WORKERS {
        assert!(
            recorded
                .iter()
                .any(|(mob, member, _)| *mob == child_mob && member == worker),
            "{worker} of the child mob records its session: {recorded:?}"
        );
    }
    assert!(
        recorded
            .iter()
            .any(|(mob, member, _)| *mob != child_mob && member == "coordinator"),
        "the root mob's member records its session: {recorded:?}"
    );
    assert!(
        recorded
            .iter()
            .all(|(_, _, recorded_binding)| recorded_binding.as_ref() == Some(&binding)),
        "every member session records the launch binding: {recorded:?}"
    );
    assert!(
        recorded.iter().all(|(_, member, _)| member != "rogue"),
        "the refused spawn built nothing: {recorded:?}"
    );
}

/// Under a member auth binding a spawn whose build would get Meerkat's
/// fallback web search (web search enabled on a model the provider serves
/// without its own search) is refused at its build, and the spawn caller
/// meets the refusal typed: the message names `member_auth_binding_uncarried`
/// with the reason, and the error keeps the kind and reason as data, which
/// `meta/spawn_member` answers in `error.data`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spawn_refused_at_its_build_reaches_the_caller_typed() {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let runtime = bound_lifetime(
        dir.path(),
        &unique("bound-search"),
        &host,
        native_team_config(native.path()).await,
        native_team_binding("b"),
    )
    .await;
    let mut spec = SpawnMemberSpec::new(
        ProfileName::from("coordinator"),
        AgentIdentity::from("searcher"),
    );
    spec.override_profile = MobDefinition::from_toml(
        "[mob]\nid = \"override\"\n\n[profiles.searcher]\nmodel = \"gpt-5.3-codex\"\n\
         provider = \"openai\"\nruntime_mode = \"turn_driven\"\n\
         [profiles.searcher.tools]\ncomms = true\n",
    )
    .expect("the override definition")
    .profiles["searcher"]
        .as_inline()
        .cloned();
    spec.tool_category_overrides.web_search = meerkat_core::ToolCategoryOverride::Enable;
    let refused = Box::pin(runtime.handle().spawn_spec(spec))
        .await
        .expect_err("the fallback web search is refused at the build");
    assert!(
        refused
            .to_string()
            .contains("member_auth_binding_uncarried:"),
        "{refused}"
    );
    let data = crate::native_realm::member_build_refusal_data(&MobRuntimeError::Mob(refused))
        .expect("the refusal keeps its data");
    assert_eq!(data["kind"], json!("member_auth_binding_uncarried"));
    assert!(
        data["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("fallback web search")),
        "{data}"
    );
    stand_down_released(runtime, 0).await;
}

/// The same refusal for a profile that states the enable itself
/// (`tools.web_search = true`) and a spawn that names no override: the
/// profile's enable is the build's, so the member is refused at its build
/// with the same kind and reason as a spawn's own enable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_profile_enabling_web_search_is_refused_at_its_build_as_a_spawns_enable_is() {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let runtime = bound_lifetime(
        dir.path(),
        &unique("bound-profile-search"),
        &host,
        native_team_config(native.path()).await,
        native_team_binding("b"),
    )
    .await;
    let mut spec = SpawnMemberSpec::new(
        ProfileName::from("coordinator"),
        AgentIdentity::from("searcher"),
    );
    spec.override_profile = MobDefinition::from_toml(
        "[mob]\nid = \"override\"\n\n[profiles.searcher]\nmodel = \"gpt-5.3-codex\"\n\
         provider = \"openai\"\nruntime_mode = \"turn_driven\"\n\
         [profiles.searcher.tools]\ncomms = true\nweb_search = true\n",
    )
    .expect("the override definition")
    .profiles["searcher"]
        .as_inline()
        .cloned();
    let refused = Box::pin(runtime.handle().spawn_spec(spec))
        .await
        .expect_err("the profile's enable is refused at the build");
    assert!(
        refused
            .to_string()
            .contains("member_auth_binding_uncarried:"),
        "{refused}"
    );
    let data = crate::native_realm::member_build_refusal_data(&MobRuntimeError::Mob(refused))
        .expect("the refusal keeps its data");
    assert_eq!(data["kind"], json!("member_auth_binding_uncarried"));
    assert!(
        data["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("fallback web search")),
        "{data}"
    );
    stand_down_released(runtime, 0).await;
}

/// A host's member registration hook, as a host composing the stdio gateway
/// installs one: it selects each member's own session document as its
/// destination and the host's policy for its prepared surface, and records
/// the tool names of every prepared surface it decides.
#[derive(Default)]
struct SurfaceRecordingHook {
    prepared: Mutex<Vec<Vec<String>>>,
    projected: Mutex<Vec<Vec<String>>>,
}

impl SurfaceRecordingHook {
    /// The tool names of each prepared surface the hook decided, in order.
    fn prepared(&self) -> Vec<Vec<String>> {
        self.prepared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Of each prepared surface the hook decided, in order, the tool names
    /// its static visibility filters leave: the tools the member's model can
    /// be offered.
    fn projected(&self) -> Vec<Vec<String>> {
        self.projected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl meerkat_mob::MemberRuntimeRegistrationHook for SurfaceRecordingHook {
    async fn select_destination(
        &self,
        identity: &meerkat_mob::MemberRuntimeBuildIdentity,
    ) -> Result<meerkat_mob::MemberDestinationSelection, meerkat_mob::MobError> {
        Ok(crate::unified_runtime::held_identity_test_support::destination(identity))
    }

    async fn expected_destination(
        &self,
        identity: &meerkat_mob::MemberRuntimeBuildIdentity,
    ) -> Result<meerkat_mob::MemberDestinationSelection, meerkat_mob::MobError> {
        Ok(crate::unified_runtime::held_identity_test_support::destination(identity))
    }

    async fn verify_member_surface(
        &self,
        _identity: &meerkat_mob::MemberRuntimeBuildIdentity,
        _surface: &[meerkat_core::ToolDef],
    ) -> Result<(), meerkat_mob::MobError> {
        Ok(())
    }

    async fn prepare_member_surface(
        &self,
        _identity: &meerkat_mob::MemberRuntimeBuildIdentity,
        surface: &meerkat_core::PreparedToolSurface,
    ) -> Result<meerkat_core::ToolSurfaceSelection, meerkat_mob::MobError> {
        let tools: Vec<String> = surface
            .tools
            .iter()
            .map(|tool| tool.name.as_str().to_string())
            .collect();
        self.prepared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(tools);
        self.projected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(
                surface
                    .projected
                    .iter()
                    .map(|tool| tool.name.as_str().to_string())
                    .collect(),
            );
        Ok(meerkat_core::ToolSurfaceSelection {
            binding: host_policy(),
            compiled_against: surface.clone(),
        })
    }
}

/// [`bound_lifetime`] composed as a governing host composes the stdio
/// gateway: the runtime machine carries the host's governed work host, and
/// after the launch's member auth binding the host's `prepare_bootstrap`
/// adds its policy registry and, with `hook`, its member registration hook
/// (a hooked member's destination needs the governed work host). With and
/// without `hook` the composition is otherwise the same, so the hook is the
/// only difference between the two.
async fn governed_bound_lifetime(
    dir: &Path,
    mob_id: &str,
    host: &Host,
    config: Config,
    binding: meerkat_core::AuthBindingRef,
    hook: Option<Arc<dyn meerkat_mob::MemberRuntimeRegistrationHook>>,
) -> MobRuntime {
    let model: Arc<dyn LlmClient> = host.model.clone();
    governed_bound_lifetime_of(dir, root_definition(mob_id), model, config, binding, hook).await
}

/// [`governed_bound_lifetime`] over the root mob `definition`, with `model`
/// as every member's model.
async fn governed_bound_lifetime_of(
    dir: &Path,
    definition: MobDefinition,
    model: Arc<dyn LlmClient>,
    config: Config,
    binding: meerkat_core::AuthBindingRef,
    hook: Option<Arc<dyn meerkat_mob::MemberRuntimeRegistrationHook>>,
) -> MobRuntime {
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("root mob storage");
    let meerkat_realm = MetaStorageLayout::with_injected_roots(dir.to_path_buf(), None)
        .meerkat_level_realm()
        .expect("the state directory's meerkat-level realm")
        .clone();
    let mut spec = MobBootstrapSpec::persistent_inner_with_provider_stores(
        definition,
        storage,
        provenance,
        dir.to_path_buf(),
        8,
        None,
        false,
        None,
        None,
        None,
        CapabilityFlags::default(),
        None,
        Some(config),
        None,
        meerkat_realm,
        Some(crate::unified_runtime::held_identity_test_support::host_configuration()),
        None,
        None,
        None,
        PersistentAuthority::StateDir,
        None,
        None,
        None,
        Vec::new(),
        meerkat::WorkGraphAttentionHostKeys::default(),
    )
    .await
    .expect("persistent spec")
    .with_child_mob_storage(durable(dir))
    .with_member_auth_binding(binding)
    .with_tool_consequence_policy_registry(host_registry());
    if let Some(hook) = hook {
        spec = spec.with_member_runtime_registration_hook(hook);
    }
    spec.options.default_llm_client = Some(model);
    Box::pin(MobRuntime::bootstrap(spec))
        .await
        .expect("bootstrap the governed bound lifetime")
}

/// [`native_team_config`] whose `global` realm holds a default OpenAI
/// credential (an inline key that is never sent): the one Meerkat's default
/// binding selection finds for a member's mob realm, which defines no
/// binding, as its fallback web search executor selects it. It is not the
/// launch binding `b`.
async fn native_team_config_with_default_credential(root: &Path) -> Config {
    let mut config = native_team_config(root).await;
    config.realm.insert(
        meerkat_core::connection::GLOBAL_REALM_SLUG.to_string(),
        meerkat_core::RealmConfigSection::from_inline_api_keys(&[(
            "openai",
            "sk-default-credential-test",
        )]),
    );
    config
}

/// A spawn of the root's `coordinator` profile as `member`, with web search
/// enabled: `gpt-5.5`, whose own web search the binding's OpenAI backend
/// serves, with no dispatch admission, no tool restriction and an unmanaged
/// application tool policy.
fn web_search_spawn(member: &str) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new(
        ProfileName::from("coordinator"),
        AgentIdentity::from(member),
    );
    spec.tool_category_overrides.web_search = meerkat_core::ToolCategoryOverride::Enable;
    spec
}

/// Under a member auth binding, a member that a host's registration hook
/// registers is built through its registration's tool-surface gate: Meerkat
/// prepares it for the host's decision with the provider's native tools off,
/// its unmanaged application tool policy included, so its enabled web search
/// would be Meerkat's fallback executor on default selection (here the
/// members' `global` default credential), never on the launch binding, for
/// the member's whole life. The spawn is refused at its build, typed
/// (`member_auth_binding_uncarried`), before its host decides any surface,
/// and nothing is built, although its model's own search would serve it
/// without the hook (the row below).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hooked_member_build_refuses_the_fallback_web_search_typed() {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let hook = Arc::new(SurfaceRecordingHook::default());
    let runtime = governed_bound_lifetime(
        dir.path(),
        &unique("hooked-search"),
        &host,
        native_team_config_with_default_credential(native.path()).await,
        native_team_binding("b"),
        Some(Arc::clone(&hook) as Arc<dyn meerkat_mob::MemberRuntimeRegistrationHook>),
    )
    .await;
    let refused = Box::pin(runtime.handle().spawn_spec(web_search_spawn("searcher")))
        .await
        .expect_err("the hooked member's fallback web search is refused at its build");
    assert!(
        refused
            .to_string()
            .contains("member_auth_binding_uncarried:"),
        "{refused}"
    );
    let data = crate::native_realm::member_build_refusal_data(&MobRuntimeError::Mob(refused))
        .expect("the refusal keeps its data");
    assert_eq!(data["kind"], json!("member_auth_binding_uncarried"));
    assert!(
        data["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("fallback web search")),
        "{data}"
    );
    assert!(
        hook.prepared().is_empty(),
        "no construction reached its host: {:?}",
        hook.prepared()
    );
    stand_down_released(runtime, 0).await;
    let recorded = recorded_member_bindings(dir.path()).await;
    assert!(
        recorded.iter().all(|(_, member, _)| member != "searcher"),
        "the refused spawn built nothing: {recorded:?}"
    );
}

/// The control of the row above: the same governed composition (the host's
/// governed work host and policy registry), launch binding, members'
/// configuration, model, enabled web search and unmanaged application tool
/// policy; only the host's registration hook is missing, so no registration
/// carries a tool-surface gate. Meerkat completes the member's build in one
/// step, so the provider's own search serves it on the member's binding: the
/// spawn passes the build check, the member's tools carry no fallback
/// `web_search` tool, and its session records the launch binding.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unhooked_member_build_keeps_native_web_search() {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let binding = native_team_binding("b");
    let runtime = governed_bound_lifetime(
        dir.path(),
        &unique("unhooked-search"),
        &host,
        native_team_config_with_default_credential(native.path()).await,
        binding.clone(),
        None,
    )
    .await;
    Box::pin(runtime.handle().spawn_spec(web_search_spawn("searcher")))
        .await
        .expect("the provider's own web search passes the build check");
    let session_id = runtime
        .handle()
        .resolve_bridge_session_id(&AgentIdentity::from("searcher"))
        .await
        .expect("the member's session");
    let resolved = resolved_tools_for_session(runtime.session_service(), "searcher", session_id)
        .await
        .expect("the member's tools");
    assert!(
        !resolved.tools.iter().any(|tool| tool == "web_search"),
        "the provider's own search serves the member, not Meerkat's fallback tool: {:?}",
        resolved.tools
    );
    stand_down_released(runtime, 0).await;
    let recorded = recorded_member_bindings(dir.path()).await;
    assert!(
        recorded.iter().any(|(_, member, recorded_binding)| {
            member == "searcher" && recorded_binding.as_ref() == Some(&binding)
        }),
        "the member's session records the launch binding: {recorded:?}"
    );
}

/// A durable child mob an agent created before a launch named a member auth
/// binding is restored with the definition it was created with, so a bound
/// launch reads every stored child definition first: one that would build
/// members off the binding (an inline profile with image generation here)
/// refuses the launch typed and is named; a child on the binding is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_child_mob_off_the_binding_refuses_a_bound_launch() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let runtime = lifetime(dir.path(), &unique("unbound-root"), &host, |spec| {
        // The row makes its child by a host's create, in the place of an
        // agent's.
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("a lifetime without a member auth binding");
    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    let plain = MobId::from(unique("plain-child").as_str());
    state
        .mob_create_definition(child_definition(&plain))
        .await
        .expect("create a child on the binding");
    let imaging = MobId::from(unique("imaging-child").as_str());
    let imaging_definition: MobDefinition = serde_json::from_value(json!({
        "id": imaging.to_string(),
        "profiles": { "worker": {
            "model": "gpt-5.5",
            "runtime_mode": "turn_driven",
            "tools": { "comms": true, "image_generation": true }
        } }
    }))
    .expect("child definition with image generation");
    state
        .mob_create_definition(imaging_definition)
        .await
        .expect("create a child with image generation");
    stand_down_released(runtime, 2).await;

    let refusal = crate::native_realm::validate_stored_child_mobs(
        dir.path(),
        &native_team_binding("b"),
        None,
    )
    .await
    .expect_err("the stored child off the binding refuses a bound launch");
    assert_eq!(
        refusal.data()["kind"],
        json!("member_auth_binding_uncarried")
    );
    let reason = refusal.data()["reason"].as_str().expect("a reason");
    assert!(
        reason.contains(&format!("child mob '{imaging}'"))
            && reason.contains("tools.image_generation")
            && !reason.contains(&format!("child mob '{plain}'")),
        "{reason}"
    );
}

/// A stored child mob whose destroy is pending is one Meerkat only finishes
/// destroying, rebuilding none of its members, so a bound launch's scan
/// skips it: the same child off the binding refuses the launch until its
/// store records the admitted destroy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_child_mob_whose_destroy_is_pending_is_skipped() {
    use meerkat_mob::MobEventStore as _;
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let runtime = lifetime(dir.path(), &unique("unbound-root"), &host, |spec| {
        // The row makes its child by a host's create, in the place of an
        // agent's.
        spec.with_child_mob_storage(durable(dir.path()))
    })
    .await
    .expect("a lifetime without a member auth binding");
    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    let destroying = MobId::from(unique("destroying-child").as_str());
    let definition: MobDefinition = serde_json::from_value(json!({
        "id": destroying.to_string(),
        "profiles": { "worker": {
            "model": "gpt-5.5",
            "runtime_mode": "turn_driven",
            "tools": { "comms": true, "image_generation": true }
        } }
    }))
    .expect("child definition with image generation");
    state
        .mob_create_definition(definition)
        .await
        .expect("create a child with image generation");
    stand_down_released(runtime, 1).await;

    let binding = native_team_binding("b");
    crate::native_realm::validate_stored_child_mobs(dir.path(), &binding, None)
        .await
        .expect_err("the child off the binding refuses a bound launch");
    let stores = child_event_logs(dir.path());
    assert_eq!(stores.len(), 1, "the one child's store: {stores:?}");
    meerkat_mob::SqliteMobStores::open(&stores[0])
        .expect("open the child store")
        .event_store()
        .append(meerkat_mob::NewMobEvent::for_test(
            destroying,
            meerkat_mob::MobEventKind::MobDestroying,
        ))
        .await
        .expect("record an admitted destroy");
    crate::native_realm::validate_stored_child_mobs(dir.path(), &binding, None)
        .await
        .expect("a child whose destroy is pending is skipped");
}

// ---------------------------------------------------------------------------
// Console side chats under the launch's member auth binding
// ---------------------------------------------------------------------------

/// Fork `source` into the side chat `alias`, retried while the runtime still
/// settles the source's last turn.
async fn fork_side_chat_when_idle(
    runtime: &MobRuntime,
    source: &str,
    alias: &str,
) -> Result<crate::side_chat::SideChatFork, crate::side_chat::SideChatError> {
    for _ in 0..50 {
        match Box::pin(crate::side_chat::fork_side_chat(
            runtime, None, source, alias, None, None, None,
        ))
        .await
        {
            Err(crate::side_chat::SideChatError::Fork(crate::fork::ForkMemberError::Mob(
                meerkat_mob::MobError::ForkSourceUnavailable {
                    cause: meerkat_mob::error::ForkSourceUnavailableCause::Running,
                    ..
                },
            ))) => tokio::time::sleep(Duration::from_millis(100)).await,
            answer => return answer,
        }
    }
    Box::pin(crate::side_chat::fork_side_chat(
        runtime, None, source, alias, None, None, None,
    ))
    .await
}

/// Under a member auth binding a side chat of a member built on the launch
/// binding is seated on it: Meerkat seats the side chat from its source's
/// records, which carry the launch binding, so the side chat's own session
/// records it and its first turn runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_chat_of_a_member_on_the_launch_binding_seats_and_runs_on_it() {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let binding = native_team_binding("b");
    let runtime = bound_lifetime(
        dir.path(),
        &unique("bound-side-chat"),
        &host,
        native_team_config(native.path()).await,
        binding.clone(),
    )
    .await;
    coordinator_session(&runtime).await;
    run_plain_turn(&runtime.handle(), "coordinator").await;

    let fork = fork_side_chat_when_idle(&runtime, "coordinator", "coordinator-side")
        .await
        .expect("a side chat of a member on the launch binding forks");
    assert_eq!(fork.outcome.member_alias, "coordinator-side");
    run_plain_turn(&runtime.handle(), "coordinator-side").await;
    stand_down_released(runtime, 0).await;

    let recorded = recorded_member_bindings(dir.path()).await;
    for member in ["coordinator", "coordinator-side"] {
        assert!(
            recorded
                .iter()
                .any(|(_, recorded_member, recorded_binding)| {
                    recorded_member == member && recorded_binding.as_ref() == Some(&binding)
                }),
            "{member} records the launch binding: {recorded:?}"
        );
    }
}

/// Under a member auth binding a side chat of a member whose session records
/// another binding or none (built before the launch named one) is refused
/// typed, `member_auth_binding_uncarried`, before anything is forked:
/// Meerkat would seat the side chat from the source's records, off the
/// binding, and the member build guard would refuse its build only after the
/// fork committed the side chat's session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_side_chat_of_a_member_off_the_launch_binding_is_refused_before_anything_is_forked() {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let mob_id = unique("unbound-side-chat");
    let binding = native_team_binding("b");
    let unbound = configured_lifetime(
        dir.path(),
        &mob_id,
        &host,
        native_team_config(native.path()).await,
        None,
    )
    .await;
    coordinator_session(&unbound).await;
    run_plain_turn(&unbound.handle(), "coordinator").await;
    stand_down_released(unbound, 0).await;
    let before = recorded_member_bindings(dir.path()).await;
    assert!(
        before.iter().any(|(_, member, recorded_binding)| {
            member == "coordinator" && recorded_binding.as_ref() != Some(&binding)
        }),
        "the source's session records no launch binding: {before:?}"
    );

    let runtime = bound_lifetime(
        dir.path(),
        &mob_id,
        &host,
        native_team_config(native.path()).await,
        binding,
    )
    .await;
    let refused = fork_side_chat_when_idle(&runtime, "coordinator", "coordinator-side")
        .await
        .expect_err("a side chat of a member off the launch binding is refused");
    let error = crate::side_chat::fork_member_error(&refused);
    assert_eq!(error.code, -32602, "{error:?}");
    assert_eq!(
        error.data.as_ref().and_then(|data| data.get("kind")),
        Some(&json!("member_auth_binding_uncarried")),
        "{error:?}"
    );
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from("coordinator-side"))
            .await
            .expect("read the roster")
            .is_none(),
        "nothing was seated"
    );
    stand_down_released(runtime, 0).await;
    assert_eq!(
        recorded_member_bindings(dir.path()).await.len(),
        before.len(),
        "the refusal committed no session"
    );
}

// ---------------------------------------------------------------------------
// Members on socket comms: the composition serves one member
// ---------------------------------------------------------------------------

/// The members' configuration of a launch with the member socket option:
/// TCP comms on a kernel-picked port.
fn socket_member_config() -> Config {
    let mut config = Config::default();
    config.comms.mode = meerkat_core::CommsRuntimeMode::Tcp;
    config.comms.address = Some("127.0.0.1:0".to_string());
    config
}

/// The refusal `member` is answered while another member has the
/// composition's place. It names the refused member only.
fn socket_place_refusal_of(member: &str) -> String {
    format!(
        "member '{member}' cannot be created: this gateway's members run on socket comms \
         (member_comms_address, or [comms] mode tcp or uds), which serve one member per \
         gateway, and another member of this gateway already holds its comms key. Retire \
         that member first, or run the members on in-process comms."
    )
}

/// `refused` is the refusal of `member`, and carries none of `holder_facts`
/// (the name, mob and session of the member that holds the place).
fn assert_socket_place_refusal(entry: &str, refused: &str, member: &str, holder_facts: &[String]) {
    assert!(
        refused.contains(&socket_place_refusal_of(member)),
        "{entry} must be refused while another member holds the place: {refused}"
    );
    for fact in holder_facts {
        assert!(
            !refused.contains(fact.as_str()),
            "{entry}: the refusal names nothing of the member that holds the place, but it \
             carries {fact:?}: {refused}"
        );
    }
}

/// With socket comms the members' transport key belongs to the realm, so
/// the composition serves one member. While the root mob's first member
/// holds the place, every other way an agent seats a member is refused
/// before anything is built, in a text that names nothing of the holder:
/// its spawn tool, a helper, a fork helper and a
/// durable fork in the root mob, a member of a child mob it created, and a
/// member of its implicit delegation mob. Retiring the holder frees the
/// place, for a child mob's member too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_socket_composition_serves_one_member_across_the_root_and_the_child_mobs() {
    let dir = tempfile::tempdir().expect("state dir");
    let host = Host::new();
    let root_id = unique("socket-root");
    let runtime =
        configured_lifetime(dir.path(), &root_id, &host, socket_member_config(), None).await;
    let owner = coordinator_session(&runtime).await;
    let state = runtime.agent_mob_mcp_state().expect("agent mob state");
    let root = MobId::from(root_id.as_str());
    let coordinator = AgentIdentity::from("coordinator");
    // What no refusal may carry of the holder. A fork names its source
    // itself, so its refusal is checked for the holder's mob and session.
    let holder_place = [root_id.clone(), owner.to_string()];
    let holder = [
        "coordinator".to_string(),
        root_id.clone(),
        owner.to_string(),
    ];

    let refused = state
        .mob_spawn(
            &root,
            ProfileName::from("coordinator"),
            AgentIdentity::from("second"),
            Some(MobRuntimeMode::TurnDriven),
            None,
            None,
        )
        .await
        .expect_err("a second member of the root mob");
    assert_socket_place_refusal("the spawn tool", &refused.to_string(), "second", &holder);

    let helper_options = || {
        let mut options = meerkat_mob::HelperOptions::default();
        options.role_name = Some(ProfileName::from("coordinator"));
        options
    };
    let refused = state
        .mob_spawn_helper(
            &root,
            AgentIdentity::from("helper"),
            "say one word".to_string(),
            helper_options(),
            "answer",
            4096,
        )
        .await
        .expect_err("a helper of the root mob");
    assert_socket_place_refusal("a helper", &refused.to_string(), "helper", &holder);

    let refused = state
        .mob_fork_helper(
            &root,
            &coordinator,
            AgentIdentity::from("fork-helper"),
            "say one word".to_string(),
            meerkat_mob::ForkContext::default(),
            helper_options(),
            "answer",
            4096,
        )
        .await
        .expect_err("a fork helper of the holder");
    assert_socket_place_refusal(
        "a fork helper",
        &refused.to_string(),
        "fork-helper",
        &holder_place,
    );

    let refused = state
        .mob_fork_member(
            &root,
            &coordinator,
            AgentIdentity::from("fork-member"),
            None,
            None,
            None,
        )
        .await
        .expect_err("a durable fork of the holder");
    assert_socket_place_refusal(
        "a durable fork",
        &refused.to_string(),
        "fork-member",
        &holder_place,
    );

    let child_id = MobId::from(unique("socket-child").as_str());
    state
        .mob_create_definition_with_owner_bridge_session(
            child_definition(&child_id),
            owner.clone(),
            true,
            false,
        )
        .await
        .expect("create the child mob");
    let child_worker = || {
        state.mob_spawn(
            &child_id,
            ProfileName::from("worker"),
            AgentIdentity::from("worker-a"),
            Some(MobRuntimeMode::TurnDriven),
            None,
            None,
        )
    };
    let refused = child_worker().await.expect_err("a member of a child mob");
    assert_socket_place_refusal(
        "a child mob's member",
        &refused.to_string(),
        "worker-a",
        &holder,
    );

    let implicit = state
        .get_or_create_implicit_mob_for_bridge_session(&owner.to_string(), "gpt-5.5")
        .await
        .expect("the holder's implicit delegation mob");
    let refused = state
        .mob_spawn(
            &implicit,
            ProfileName::from("delegate"),
            AgentIdentity::from("delegate-a"),
            None,
            None,
            None,
        )
        .await
        .expect_err("a member of the implicit delegation mob");
    assert_socket_place_refusal("a delegate", &refused.to_string(), "delegate-a", &holder);

    let root_members: Vec<_> = runtime
        .handle()
        .list_members()
        .await
        .into_iter()
        .map(|entry| entry.agent_identity)
        .collect();
    assert_eq!(
        root_members,
        std::slice::from_ref(&coordinator),
        "no refused member is seated"
    );
    let child = state.handle_for(&child_id).await.expect("child handle");
    assert!(
        child.list_members().await.is_empty(),
        "no refused member is seated in the child mob"
    );

    // The implicit delegation mob ends with its owner, so the child mob's
    // member is the next one built.
    runtime
        .handle()
        .retire(coordinator)
        .await
        .expect("retire the holder");
    child_worker()
        .await
        .expect("the child mob's member takes the freed place");
    let refused = runtime
        .handle()
        .spawn_spec(SpawnMemberSpec::new(
            ProfileName::from("coordinator"),
            AgentIdentity::from("second"),
        ))
        .await
        .expect_err("a root member while the child mob's member holds the place");
    assert_socket_place_refusal(
        "a root spawn",
        &refused.to_string(),
        "second",
        &["worker-a".to_string(), child_id.to_string()],
    );
}

// ---------------------------------------------------------------------------
// A profile's deny of the stock tool `ask_user`, on every member build
// ---------------------------------------------------------------------------
//
// The rows below build one member each on the governed composition of the
// rows above, with the host's registration hook (the member is built through
// its registration's tool-surface gate, so Meta mounts no `ask_user` on it)
// or without it and otherwise the same. That composition admits no turn that
// is not governed work, so these rows judge the build: whether it is refused,
// the surface its host decided, the tools the member's session lists for its
// model, and the tool policy its session records. What a model's call is
// answered is run in `tests/ask_user_denied.rs`.

/// The stock tool the rows below deny.
const ASK_USER: &str = "ask_user";
/// Meta's other stock tool, mounted where `ask_user` is.
const ALERT_USER: &str = "alert_user";
/// The comms tools every member of the rows' mob has, and the tool catalog's
/// control tools, which every member has but one whose spawn carries
/// external tools of its own.
const DENY_NAME_COMMS_TOOLS: [&str; 7] = [
    "acknowledge_arrival",
    "peers",
    "reply_to_peer",
    "send_message",
    "send_request",
    "send_response",
    "send_status",
];
const DENY_NAME_CATALOG_TOOLS: [&str; 2] = ["tool_catalog_load", "tool_catalog_search"];
/// The handover tool, which every member has: a member's session can be
/// compacted.
const DENY_NAME_HANDOVER_TOOL: &str = meerkat_core::COMPACTION_HANDOVER_TOOL_NAME;

/// A host's own tool named `ask_user`, as a host puts one among a member
/// build's external tools.
struct HostsOwnAskUser;

#[async_trait]
impl AgentToolDispatcher for HostsOwnAskUser {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        vec![Arc::new(ToolDef::new(
            ASK_USER,
            "The host's own tool of this name.",
            json!({"type": "object", "properties": {}}),
        ))]
        .into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Ok(ToolDispatchOutcome::sync_result(ToolResult::new(
            call.id.to_string(),
            "answered by the host's own tool".to_string(),
            false,
        )))
    }

    fn capabilities(&self) -> meerkat_core::agent::DispatcherCapabilities {
        meerkat_core::agent::DispatcherCapabilities::default()
    }
}

/// The rows' root mob: three profiles that differ only in `tools.deny`.
/// `plain` denies nothing, `denier` denies the stock tool `ask_user`, and
/// `mistyped` denies `ask_usr`, a name no tool of any build has.
fn deny_name_definition(mob_id: &str) -> MobDefinition {
    let profile = |name: &str, deny: &str| {
        format!(
            "[profiles.{name}]\nmodel = \"gpt-5.5\"\nruntime_mode = \"turn_driven\"\n\
             [profiles.{name}.tools]\ncomms = true\n{deny}\n"
        )
    };
    MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n\n{}{}{}",
        profile("plain", ""),
        profile("denier", "deny = [\"ask_user\"]\n"),
        profile("mistyped", "deny = [\"ask_usr\"]\n"),
    ))
    .expect("the deny rows' definition")
}

/// How a row's one member is built.
#[derive(Clone, Copy)]
struct DenyNameCase {
    /// The host installs a member registration hook, so the member is built
    /// through its registration's tool-surface gate and Meta mounts no
    /// `ask_user` on it.
    host_decides_surface: bool,
    /// The member's profile: `plain`, `denier` or `mistyped`.
    profile: &'static str,
    /// The host supplies its own tool named `ask_user` among the member
    /// build's external tools.
    hosts_own_tool: bool,
}

/// What a row observed of a member that was built.
struct DenyNameBuilt {
    /// The member's spawn carried the host's own tool named `ask_user`.
    hosts_own_tool: bool,
    /// Meta mounted its stock tools on the member's build: its host decides
    /// no surface, and the build has no tool of its own named `ask_user`.
    stock_mounted: bool,
    /// The tools the member's session lists for its model, sorted.
    listed: Vec<String>,
    /// The tool names of each prepared surface the host's hook decided:
    /// every tool the build composed.
    host_decided: Vec<Vec<String>>,
    /// Of each of those surfaces, the tool names its static visibility
    /// filters leave: the tools the member's model can be offered.
    host_offered: Vec<Vec<String>>,
    /// The tool access policy the member's session records as the one its
    /// calls are judged by; none when it records none, or when the store
    /// holds no record of the member's session.
    recorded_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
}

/// The tool access policy the session of `member` records in the lifetime's
/// session store, read from the session's own record; none when the session
/// records none, or when the store holds no record of it.
async fn recorded_tool_access_policy(
    dir: &Path,
    member: &str,
) -> Option<meerkat_core::ops::ToolAccessPolicy> {
    use meerkat::SessionStore as _;
    let store = meerkat_store::SqliteSessionStore::open(
        MetaStorageLayout::with_injected_roots(dir.to_path_buf(), None).runtime_db(),
    )
    .expect("open the session store");
    for meta in store
        .list(meerkat::SessionFilter::default())
        .await
        .expect("list the sessions")
    {
        let Some(session) = store.load(&meta.id).await.expect("load a session") else {
            continue;
        };
        let Some(metadata) = session
            .try_session_metadata()
            .expect("decode the session metadata")
        else {
            continue;
        };
        if metadata
            .mob_member_binding
            .as_ref()
            .is_some_and(|binding| binding.member == member)
        {
            return metadata.tooling.tool_access_policy;
        }
    }
    None
}

/// Build the member of `case`. A refused build answers its error, after the
/// row checked that nothing was built.
async fn build_deny_name_member(case: DenyNameCase) -> Result<DenyNameBuilt, String> {
    let dir = tempfile::tempdir().expect("state dir");
    let native = tempfile::tempdir().expect("native realm root");
    let host = Host::new();
    let model: Arc<dyn LlmClient> = host.model.clone();
    let hook = Arc::new(SurfaceRecordingHook::default());
    let runtime = governed_bound_lifetime_of(
        dir.path(),
        deny_name_definition(&unique("deny-name")),
        model,
        native_team_config_with_default_credential(native.path()).await,
        native_team_binding("b"),
        case.host_decides_surface
            .then(|| Arc::clone(&hook) as Arc<dyn meerkat_mob::MemberRuntimeRegistrationHook>),
    )
    .await;
    let member = AgentIdentity::from("member");
    let mut spawn = SpawnMemberSpec::new(ProfileName::from(case.profile), member.clone());
    if case.hosts_own_tool {
        spawn.external_tools = Some(Arc::new(HostsOwnAskUser));
    }
    if let Err(refused) = Box::pin(runtime.handle().spawn_spec(spawn)).await {
        assert!(
            runtime
                .handle()
                .resolve_bridge_session_id(&member)
                .await
                .is_none(),
            "a refused build leaves no member"
        );
        stand_down_released(runtime, 0).await;
        return Err(refused.to_string());
    }
    let session_id = runtime
        .handle()
        .resolve_bridge_session_id(&member)
        .await
        .expect("the member's session");
    let mut listed = resolved_tools_for_session(runtime.session_service(), "member", session_id)
        .await
        .expect("the member's tools")
        .tools;
    listed.sort();
    let host_decided = hook.prepared();
    let host_offered = hook.projected();
    stand_down_released(runtime, 0).await;
    Ok(DenyNameBuilt {
        hosts_own_tool: case.hosts_own_tool,
        stock_mounted: !case.host_decides_surface && !case.hosts_own_tool,
        listed,
        host_decided,
        host_offered,
        recorded_policy: recorded_tool_access_policy(dir.path(), "member").await,
    })
}

/// The tools the built member has beside any tool named `ask_user`, with
/// `ask_user` when `with_ask_user`, sorted. A member Meta mounted its stock
/// tools on has the other stock tool, `alert_user`, with the deny of
/// `ask_user` or without it: the deny names one tool.
fn deny_name_tools(built: &DenyNameBuilt, with_ask_user: bool) -> Vec<String> {
    let mut tools: Vec<String> = DENY_NAME_COMMS_TOOLS
        .iter()
        .map(ToString::to_string)
        .collect();
    tools.push(DENY_NAME_HANDOVER_TOOL.to_string());
    if !built.hosts_own_tool {
        tools.extend(DENY_NAME_CATALOG_TOOLS.iter().map(ToString::to_string));
    }
    if built.stock_mounted {
        tools.push(ALERT_USER.to_string());
    }
    if with_ask_user {
        tools.push(ASK_USER.to_string());
    }
    tools.sort();
    tools
}

/// The member built on the profile that denies `ask_user`. Its session
/// lists its own tools for its model and no tool named `ask_user`, and
/// records a policy that denies the name: the policy every call of the
/// member is judged by, which refuses a call to whichever tool of the build
/// carries a denied name (a call to a name no tool of the build has is
/// answered as not found, with the deny or without it).
fn assert_built_with_ask_user_denied(
    built: Result<DenyNameBuilt, String>,
    case: &str,
) -> DenyNameBuilt {
    let built = match built {
        Ok(built) => built,
        Err(refused) => panic!("{case}: the member builds, but its build was refused: {refused}"),
    };
    assert_eq!(
        built.listed,
        deny_name_tools(&built, false),
        "{case}: the member's session lists its own tools and not ask_user"
    );
    assert!(
        matches!(
            &built.recorded_policy,
            Some(meerkat_core::ops::ToolAccessPolicy::DenyList(names))
                if names.contains(ASK_USER)
        ),
        "{case}: the member's session records a policy that denies ask_user: {:?}",
        built.recorded_policy
    );
    built
}

/// Whether any of `surfaces` names `ask_user`.
fn names_ask_user(surfaces: &[Vec<String>]) -> bool {
    surfaces
        .iter()
        .any(|surface| surface.iter().any(|tool| tool == ASK_USER))
}

/// The host decided its member's surface, and the tools of that surface the
/// member's model can be offered name no `ask_user`.
fn assert_host_offered_no_ask_user(built: &DenyNameBuilt, case: &str) {
    assert!(
        !built.host_offered.is_empty() && !names_ask_user(&built.host_offered),
        "{case}: the host decided the member's surface, and the tools of it the member's \
         model can be offered name no ask_user: {:?}",
        built.host_offered
    );
}

/// A member whose host decides its tool surface (a host with a member
/// registration hook) carries no stock `ask_user`. A profile that denies
/// the stock tool is still a profile such a member builds on: the stock
/// name is one a deny list may name on every member build, mounted there or
/// not. The member is not offered the tool, the surface its host decided
/// names none, and its session's policy denies the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_host_decides_its_surface_builds_on_a_profile_that_denies_ask_user() {
    let case = "not mounted (the host decides the surface) and denied";
    let built = assert_built_with_ask_user_denied(
        build_deny_name_member(DenyNameCase {
            host_decides_surface: true,
            profile: "denier",
            hosts_own_tool: false,
        })
        .await,
        case,
    );
    assert_host_offered_no_ask_user(&built, case);
    assert!(
        !names_ask_user(&built.host_decided),
        "{case}: the build composed no tool named ask_user: {:?}",
        built.host_decided
    );
}

/// The same member without the deny builds as it did and is not offered the
/// tool: Meta mounts none on a build whose surface its host decides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_host_decides_its_surface_is_not_offered_ask_user() {
    let case = "not mounted (the host decides the surface) and not denied";
    let built = build_deny_name_member(DenyNameCase {
        host_decides_surface: true,
        profile: "plain",
        hosts_own_tool: false,
    })
    .await
    .expect("the member builds");
    assert_eq!(built.listed, deny_name_tools(&built, false), "{case}");
    assert_host_offered_no_ask_user(&built, case);
    assert!(
        !names_ask_user(&built.host_decided),
        "{case}: the build composed no tool named ask_user: {:?}",
        built.host_decided
    );
}

/// The control of the two rows above, on the same composition without the
/// host's hook: Meta mounts the stock tool, and a profile that denies it
/// keeps it from the member's model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_host_decides_no_surface_builds_on_a_profile_that_denies_ask_user() {
    assert_built_with_ask_user_denied(
        build_deny_name_member(DenyNameCase {
            host_decides_surface: false,
            profile: "denier",
            hosts_own_tool: false,
        })
        .await,
        "mounted and denied",
    );
}

/// And without the deny that member is offered the stock tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_host_decides_no_surface_is_offered_ask_user() {
    let built = build_deny_name_member(DenyNameCase {
        host_decides_surface: false,
        profile: "plain",
        hosts_own_tool: false,
    })
    .await
    .expect("the member builds");
    assert_eq!(
        built.listed,
        deny_name_tools(&built, true),
        "mounted and not denied"
    );
}

/// A host that decides its member's surface also supplies its own tool
/// named `ask_user` among the build's external tools. A profile that denies
/// the name is still a profile the member builds on, and the deny does to
/// the host's own tool what a deny does to every tool. The tool stays one
/// the build composed, so the surface its host decides names it; the tools
/// of that surface the member's model can be offered do not, the member's
/// session does not list it, and the session's policy denies the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hosts_own_ask_user_on_a_surface_its_host_decides_builds_on_a_profile_that_denies_it() {
    let case = "the host's own ask_user on a surface the host decides, denied";
    let built = assert_built_with_ask_user_denied(
        build_deny_name_member(DenyNameCase {
            host_decides_surface: true,
            profile: "denier",
            hosts_own_tool: true,
        })
        .await,
        case,
    );
    assert_host_offered_no_ask_user(&built, case);
    assert!(
        names_ask_user(&built.host_decided),
        "{case}: the host's own tool is one the build composed: {:?}",
        built.host_decided
    );
}

/// The same member without the deny is offered the host's own tool under
/// the name `ask_user`: its host decided a surface that offers it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hosts_own_ask_user_on_a_surface_its_host_decides_is_offered_without_a_deny() {
    let built = build_deny_name_member(DenyNameCase {
        host_decides_surface: true,
        profile: "plain",
        hosts_own_tool: true,
    })
    .await
    .expect("the member builds");
    assert_eq!(built.listed, deny_name_tools(&built, true));
    assert!(
        names_ask_user(&built.host_offered),
        "the host decided a surface that offers its own ask_user: {:?}",
        built.host_offered
    );
}

/// A mistyped name in `tools.deny` (`ask_usr`: in no tool vocabulary of the
/// build, and no stock tool's name) still refuses the member's build, typed,
/// naming the profile and the name, whether or not the host decides the
/// member's surface and whether or not the host supplies its own tool named
/// `ask_user`. Nothing is built.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mistyped_deny_name_still_refuses_the_members_build() {
    for (case, host_decides_surface, hosts_own_tool) in [
        ("mounted", false, false),
        ("the host decides the surface", true, false),
        ("the host's own ask_user", true, true),
    ] {
        let refused = build_deny_name_member(DenyNameCase {
            host_decides_surface,
            profile: "mistyped",
            hosts_own_tool,
        })
        .await
        .err()
        .unwrap_or_else(|| panic!("{case}: a mistyped deny name refuses the build"));
        println!("MISTYPED DENY NAME ({case}): {refused}");
        assert!(
            refused.contains(
                "profile 'mistyped' denies tool 'ask_usr', which is in none of its tool \
                 vocabularies"
            ),
            "{case}: {refused}"
        );
    }
}
