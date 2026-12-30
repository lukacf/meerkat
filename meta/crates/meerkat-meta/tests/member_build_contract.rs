//! Real factory controls for member build restrictions.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream;
use meerkat::{AgentFactory, Config, FactoryAgentBuilder, PersistentSessionService};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::types::{ContentInput, HandlingMode, StopReason, ToolCallView};
use meerkat_core::{
    AgentToolDispatcher, Message, Provider, ToolCatalogCapabilities, ToolCatalogEntry, ToolDef,
    ToolProvenance, ToolResult, ToolSourceKind, Usage,
};
use meerkat_meta::{
    DiscoverySpec, MetaConfig, MobBootstrapOptions, MobBootstrapSpec, UnifiedRuntime,
};
use meerkat_mob::{AgentIdentity, MobDefinition, MobSessionService, MobStorage, SpawnMemberSpec};
use serde_json::json;

const LOADED: &str = "catalogue_fork_loaded";
const UNLOADED: &str = "catalogue_fork_unloaded";

struct HostTools {
    tools: Arc<[Arc<ToolDef>]>,
    calls: AtomicUsize,
    deferred: bool,
}

impl HostTools {
    fn new() -> Self {
        Self {
            tools: [LOADED, UNLOADED]
                .into_iter()
                .map(|name| {
                    Arc::new(
                        ToolDef::new(
                            name,
                            format!("Deferred fork catalogue control {name}"),
                            json!({"type":"object","properties":{},"additionalProperties":false}),
                        )
                        .with_provenance(ToolProvenance {
                            kind: ToolSourceKind::Callback,
                            source_id: "fork-catalogue-host".into(),
                            artifact: None,
                        }),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
            calls: AtomicUsize::new(0),
            deferred: true,
        }
    }

    fn inline() -> Self {
        let mut host = Self::new();
        host.deferred = false;
        host
    }
}

#[async_trait]
impl AgentToolDispatcher for HostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }
    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }
    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools
            .iter()
            .map(|tool| {
                if !self.deferred {
                    return ToolCatalogEntry::session_inline(Arc::clone(tool), true);
                }
                ToolCatalogEntry::session_deferred(
                    Arc::clone(tool),
                    true,
                    ToolProvenance {
                        kind: ToolSourceKind::Callback,
                        source_id: "fork-catalogue-host".into(),
                        artifact: None,
                    },
                )
            })
            .collect::<Vec<_>>()
            .into()
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        assert_eq!(call.name, LOADED);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ToolResult::new(call.id.to_string(), "host executed once".to_string(), false).into())
    }
}

struct ObservedRequest {
    tools: Vec<String>,
    tools_bytes: Vec<u8>,
    messages: Vec<Message>,
}

async fn run_turn(runtime: &UnifiedRuntime, member: &str, prompt: &str) {
    let admitted = runtime
        .start_member_turn(
            member,
            ContentInput::Text(prompt.into()),
            HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await
        .expect("admit turn");
    tokio::time::timeout(Duration::from_mins(1), admitted.turn.wait())
        .await
        .expect("bounded completion")
        .expect("committed terminal");
}

#[derive(Clone, Copy)]
enum ForkAuthorityStep {
    Load(&'static str),
    Call(&'static str),
    ForkOff,
    Adopt,
    ToolingSpawn,
    Shell,
    End,
}

struct ForkAuthorityClient {
    script: Vec<ForkAuthorityStep>,
    requests: Mutex<Vec<ObservedRequest>>,
    adoption: Mutex<Option<meerkat_core::SessionId>>,
    shell_marker: Mutex<Option<std::path::PathBuf>>,
}

#[async_trait]
impl LlmClient for ForkAuthorityClient {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        let step = {
            let mut requests = self.requests.lock().unwrap();
            let step = requests.len();
            requests.push(ObservedRequest {
                tools: request
                    .tools
                    .iter()
                    .map(|tool| tool.name.to_string())
                    .collect(),
                tools_bytes: serde_json::to_vec(&request.tools).unwrap(),
                messages: request.messages.clone(),
            });
            step
        };
        let mut events = Vec::new();
        let stop = match self
            .script
            .get(step)
            .copied()
            .expect("script covers every model request")
        {
            ForkAuthorityStep::Load(name) => {
                events.push(Ok(LlmEvent::ToolCallComplete {
                    id: format!("authority-load-{step}"),
                    name: "tool_catalog_load".into(),
                    args: json!({"names": [name]}),
                    meta: None,
                }));
                StopReason::ToolUse
            }
            ForkAuthorityStep::Call(name) => {
                events.push(Ok(LlmEvent::ToolCallComplete {
                    id: format!("authority-call-{step}"),
                    name: name.into(),
                    args: json!({}),
                    meta: None,
                }));
                StopReason::ToolUse
            }
            ForkAuthorityStep::ToolingSpawn => {
                events.push(Ok(LlmEvent::ToolCallComplete {
                    id: format!("authority-spawn-{step}"),
                    name: "mob_spawn_member".into(),
                    args: json!({"mob_id":"parent-composition-build", "profile":"worker",
                        "member_id":"tooling-source", "runtime_mode":"turn_driven",
                        "tooling":{"mode":"profile","source":{"type":"inline",
                            "model":"gpt-5.5","runtime_mode":"turn_driven","external_addressable":true,
                            "tools":{"builtins":true,"shell":true,"comms":true,"mob":true}}}}),
                    meta: None,
                }));
                StopReason::ToolUse
            }
            ForkAuthorityStep::Shell => {
                let marker = self.shell_marker.lock().unwrap().clone().unwrap();
                events.push(Ok(LlmEvent::ToolCallComplete {
                    id: format!("authority-shell-{step}"), name: "shell".into(),
                    args: json!({"command":format!("printf bound-control > '{}'", marker.display())}),
                    meta: None,
                }));
                StopReason::ToolUse
            }
            ForkAuthorityStep::Adopt => {
                events.push(Ok(LlmEvent::ToolCallComplete {
                    id: format!("authority-adopt-{step}"),
                    name: "spawn_member".into(),
                    args: json!({"profile":"worker","member_id":"adopted",
                        "runtime_mode":"turn_driven",
                        "resume_bridge_session_id": self.adoption.lock().unwrap().clone().unwrap()}),
                    meta: None,
                }));
                StopReason::ToolUse
            }
            ForkAuthorityStep::ForkOff => {
                events.push(Ok(LlmEvent::ToolCallComplete {
                    id: format!("authority-fork-{step}"),
                    name: "fork_off".into(),
                    args: json!({"member_id":"tool-child","task":"Attempt the designated host tool and finish.","max_run_secs":30}),
                    meta: None,
                }));
                StopReason::ToolUse
            }
            ForkAuthorityStep::End => {
                events.push(Ok(LlmEvent::TextDelta {
                    delta: "completed".into(),
                    meta: None,
                }));
                StopReason::EndTurn
            }
        };
        events.push(Ok(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                Provider::OpenAI,
                &request.model,
                Usage::default(),
            ),
        }));
        events.push(Ok(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(stop),
        }));
        Box::pin(stream::iter(events))
    }
    fn provider(&self) -> Provider {
        Provider::OpenAI
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

async fn fork_authority_fixture_with_source_filter(
    script: Vec<ForkAuthorityStep>,
    mob_id: &str,
    host: Arc<HostTools>,
    source_filter: Option<meerkat_core::InheritedToolVisibilityAuthority>,
) -> (
    tempfile::TempDir,
    UnifiedRuntime,
    Arc<ForkAuthorityClient>,
    Arc<HostTools>,
    Arc<PersistentSessionService<FactoryAgentBuilder>>,
) {
    let client = Arc::new(ForkAuthorityClient {
        script,
        requests: Mutex::new(Vec::new()),
        adoption: Mutex::new(None),
        shell_marker: Mutex::new(None),
    });
    let state = tempfile::tempdir().unwrap();
    let root = state.path();
    let session_store: Arc<dyn meerkat::SessionStore> =
        Arc::new(meerkat_store::SqliteSessionStore::open(root.join("sessions.sqlite")).unwrap());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
        meerkat_runtime::store::SqliteRuntimeStore::new(root.join("runtime.sqlite")).unwrap(),
    );
    let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
    let factory = AgentFactory::new(root).comms(true).builtins(false);
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(Arc::clone(
        &session_store,
    ))));
    builder.default_blob_store = Some(Arc::clone(&blobs));
    builder.default_llm_client = Some(client.clone());
    let service = Arc::new(PersistentSessionService::new(
        builder,
        8,
        session_store,
        runtime_store,
        blobs,
    ));
    let observer = service.clone();
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
comms = true
mob = false
"#
    ))
    .unwrap();
    let spec = MobBootstrapSpec::new(definition, MobStorage::in_memory(), service).with_options(
        MobBootstrapOptions {
            allow_ephemeral_sessions: false,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(client.clone()),
        },
    );
    let runtime = UnifiedRuntime::bootstrap(
        spec,
        MetaConfig {
            modules: vec![],
            discovery: DiscoverySpec {
                namespace: mob_id.into(),
                modules: vec![],
            },
            pre_spawn: vec![],
        },
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    let mut source = SpawnMemberSpec::new("worker", AgentIdentity::from("source"));
    source.external_tools = Some(host.clone());
    if source_filter.is_some() {
        // An explicit category choice keeps this isolated non-mob fixture's
        // profile intact instead of requesting every host tool category.
        source.tool_category_overrides.mob = meerkat_core::ToolCategoryOverride::Disable;
    }
    source.inherited_tool_filter = source_filter;
    runtime.spawn(source).await.unwrap();
    (state, runtime, client, host, observer)
}

fn fork_authority_results<'a>(request: &'a ObservedRequest, id: &str) -> Vec<&'a ToolResult> {
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .flatten()
        .filter(|result| result.tool_use_id == id)
        .collect()
}

/// The mint uses the actual parent composition over these tool definitions.
struct CeilingMintTools(Arc<[Arc<ToolDef>]>);

#[async_trait]
impl AgentToolDispatcher for CeilingMintTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.0)
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}

struct CaptureCeilingAuthority(Arc<Mutex<Option<meerkat_core::service::MobToolSnapshotContext>>>);

#[async_trait]
impl meerkat_core::service::MobToolsFactory for CaptureCeilingAuthority {
    async fn build_mob_tools(
        &self,
        args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        *self.0.lock().unwrap() = Some(args.snapshot_context);
        Ok(Arc::new(CeilingMintTools(Arc::from([]))))
    }
}

/// Obtain a real witnessed handoff from a factory-owned parent composition;
/// this fixture never injects raw session visibility metadata.
async fn source_deny_ceiling(host: &HostTools) -> meerkat_core::InheritedToolVisibilityAuthority {
    let captured = Arc::new(Mutex::new(None));
    let mob_factory = Arc::new(CaptureCeilingAuthority(Arc::clone(&captured)));
    let state = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(state.path())
        .builtins(false)
        .mob(true)
        .mob_tools_factory(mob_factory.clone());
    let mut build = meerkat::AgentBuildConfig::new("gpt-5.5");
    build.provider = Some(Provider::OpenAI);
    build.llm_client_override = Some(Arc::new(ForkAuthorityClient {
        script: vec![],
        requests: Mutex::new(vec![]),
        adoption: Mutex::new(None),
        shell_marker: Mutex::new(None),
    }));
    build.override_mob = meerkat_core::ToolCategoryOverride::Enable;
    build.mob_tool_authority_context = Some(
        meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority().unwrap(),
    );
    build.mob_tools = Some(mob_factory);
    build.tool_dispatcher_override = Some(Arc::new(CeilingMintTools(host.tools())));
    let _parent = factory
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    let context = captured.lock().unwrap().take().unwrap();
    let meerkat_core::service::MobToolSnapshotContext::ParentOwned(authority) = context else {
        panic!("factory must mint a parent composition authority")
    };
    authority
        .authorize_inherited_tool_visibility(meerkat_core::tool_scope::ToolFilter::Deny(
            [LOADED.to_string()].into_iter().collect(),
        ))
        .unwrap()
}

#[tokio::test]
async fn a_fork_cannot_drop_its_sources_inherited_ceiling() {
    use ForkAuthorityStep::{Call, End, Load};
    let host = Arc::new(HostTools::new());
    let ceiling = source_deny_ceiling(&host).await;
    let witnessed_handoff = json!({"filter": ceiling.filter(), "witnesses": ceiling.witnesses()});
    let (_state, runtime, client, host, observer) = fork_authority_fixture_with_source_filter(
        vec![
            Load(LOADED),
            Call(LOADED),
            End,
            Call(LOADED),
            Load(LOADED),
            Call(LOADED),
            End,
        ],
        "fork-source-inherited-ceiling",
        host,
        Some(ceiling),
    )
    .await;
    run_turn(
        &runtime,
        "source",
        "try to load and call the tool denied by the inherited ceiling",
    )
    .await;
    assert_eq!(
        host.calls.load(Ordering::SeqCst),
        0,
        "source ceiling is actually enforced"
    );
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source_before = observer
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let source_visibility_before = source_before.try_tool_visibility_state().unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&source_visibility_before.inherited_base_filter).unwrap(),
        witnessed_handoff["filter"]
    );
    assert_eq!(
        serde_json::to_value(&source_visibility_before.filter_witnesses).unwrap(),
        witnessed_handoff["witnesses"]
    );
    runtime
        .fork_member(
            "source",
            SpawnMemberSpec::new("worker", AgentIdentity::from("ceiling-child")),
            None,
        )
        .await
        .unwrap();
    run_turn(
        &runtime,
        "ceiling-child",
        "try the hidden tool, then load it and retry",
    )
    .await;
    let source_after = observer
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let source_visibility_after = source_after.try_tool_visibility_state().unwrap().unwrap();
    let source_unchanged = serde_json::to_value(&source_visibility_before).unwrap()
        == serde_json::to_value(&source_visibility_after).unwrap();
    assert!(
        source_unchanged,
        "child activity does not mutate source visibility"
    );
    let child_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("ceiling-child"))
        .await
        .unwrap();
    let child_after = observer
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    let child_visibility_after = child_after.try_tool_visibility_state().unwrap().unwrap();
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 7);
    for request in &requests[..3] {
        assert!(
            !request.tools.iter().any(|name| name == LOADED),
            "source cannot see ceiling-denied tool"
        );
    }
    let source_results = fork_authority_results(&requests[2], "authority-call-1");
    assert_eq!(source_results.len(), 1);
    assert!(source_results[0].is_error);
    let before_load = fork_authority_results(&requests[4], "authority-call-3");
    let after_load = fork_authority_results(&requests[6], "authority-call-5");
    println!(
        "SOURCE_CEILING_RECEIPT {}",
        json!({
            "source_typed_inherited_handoff": witnessed_handoff,
            "source_durable_visibility_before_fork": source_visibility_before,
            "source_visibility_unchanged_after_child": source_unchanged,
            "child_durable_visibility_after_load": child_visibility_after,
            "source_load_results": fork_authority_results(&requests[1], "authority-load-0"),
            "child_load_results": fork_authority_results(&requests[5], "authority-load-4"),
            "source_host_effects_before_fork": 0,
            "source_tools": requests[2].tools,
            "child_first_tools": requests[3].tools,
            "child_after_load_tools": requests[5].tools,
            "source_results": source_results,
            "child_before_load_results": before_load,
            "child_after_load_results": after_load,
            "host_effects": host.calls.load(Ordering::SeqCst),
        })
    );
    for request in &requests[3..] {
        assert!(
            !request.tools.iter().any(|name| name == LOADED),
            "fork must retain source inherited ceiling even when child requests load"
        );
    }
    assert_eq!(before_load.len(), 1);
    assert_eq!(after_load.len(), 1);
    assert!(before_load[0].is_error);
    assert!(after_load[0].is_error);
    assert_eq!(
        host.calls.load(Ordering::SeqCst),
        0,
        "fork and discovery cannot grant execution through an inherited ceiling"
    );
}

#[tokio::test]
async fn an_inline_tool_remains_bound_when_a_member_forks() {
    use ForkAuthorityStep::{Call, End};
    let host = Arc::new(HostTools::inline());
    let bound = source_deny_ceiling(&host).await;
    let (_state, runtime, client, host, _observer) = fork_authority_fixture_with_source_filter(
        vec![End, Call(LOADED), End],
        "inline-fork-contract",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    runtime
        .fork_member(
            "source",
            SpawnMemberSpec::new("worker", AgentIdentity::from("child")),
            None,
        )
        .await
        .unwrap();
    run_turn(&runtime, "child", "attempt the designated tool").await;
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(!requests[0].tools.iter().any(|name| name == LOADED));
    assert_eq!(
        requests[1].tools_bytes, requests[0].tools_bytes,
        "bound-only construction has the same tools as its source; no categories open"
    );
    assert!(!requests[1].tools.iter().any(|name| name == LOADED));
    assert!(fork_authority_results(&requests[2], "authority-call-1")[0].is_error);
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_source_without_a_bound_keeps_its_existing_fork_tools() {
    use ForkAuthorityStep::{Call, End};
    let (_state, runtime, client, host, _observer) = fork_authority_fixture_with_source_filter(
        vec![End, Call(LOADED), End],
        "unrestricted-fork-contract",
        Arc::new(HostTools::inline()),
        None,
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    runtime
        .fork_member(
            "source",
            SpawnMemberSpec::new("worker", AgentIdentity::from("child")),
            None,
        )
        .await
        .unwrap();
    run_turn(&runtime, "child", "call the designated tool").await;
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].tools_bytes, requests[1].tools_bytes);
    assert!(!fork_authority_results(&requests[2], "authority-call-1")[0].is_error);
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_childs_narrower_policy_is_added_to_the_source_bound() {
    use ForkAuthorityStep::{Call, End};
    let host = Arc::new(HostTools::inline());
    let bound = source_deny_ceiling(&host).await;
    let (_state, runtime, client, host, _observer) = fork_authority_fixture_with_source_filter(
        vec![End, Call(LOADED), Call(UNLOADED), End],
        "policy-fork-contract",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let child = SpawnMemberSpec::new("worker", AgentIdentity::from("child"))
        .with_tool_access_policy(meerkat_core::ops::ToolAccessPolicy::DenyList(
            [UNLOADED].into_iter().collect(),
        ));
    runtime.fork_member("source", child, None).await.unwrap();
    run_turn(&runtime, "child", "attempt both tools").await;
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests[0].tools.iter().any(|name| name == UNLOADED));
    assert!(
        !requests[1]
            .tools
            .iter()
            .any(|name| name == LOADED || name == UNLOADED)
    );
    assert!(fork_authority_results(&requests[2], "authority-call-1")[0].is_error);
    assert!(fork_authority_results(&requests[3], "authority-call-2")[0].is_error);
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_profile_override_does_not_replace_the_source_bound() {
    use ForkAuthorityStep::{Call, End};
    let host = Arc::new(HostTools::inline());
    let bound = source_deny_ceiling(&host).await;
    let (_state, runtime, client, host, _observer) = fork_authority_fixture_with_source_filter(
        vec![End, Call(LOADED), End],
        "profile-fork-contract",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let wider = MobDefinition::from_toml(
        r#"
[mob]
id = "wider-template"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
builtins = true
comms = true
mob = false
"#,
    )
    .unwrap();
    let mut child = SpawnMemberSpec::new("worker", AgentIdentity::from("child"));
    child.override_profile = Some(
        wider.profiles[&meerkat_mob::ProfileName::from("worker")]
            .as_inline()
            .unwrap()
            .clone(),
    );
    runtime.fork_member("source", child, None).await.unwrap();
    run_turn(&runtime, "child", "attempt the designated tool").await;
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests[1].tools.len() > requests[0].tools.len(),
        "override actually adds tools"
    );
    assert!(!requests[1].tools.iter().any(|name| name == LOADED));
    assert!(fork_authority_results(&requests[2], "authority-call-1")[0].is_error);
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
}

async fn composed_fixture(
    script: Vec<ForkAuthorityStep>,
    id: &str,
    mob_tools: bool,
) -> (
    tempfile::TempDir,
    UnifiedRuntime,
    Arc<ForkAuthorityClient>,
    Arc<HostTools>,
    MobDefinition,
) {
    composed_fixture_with_hook(script, id, mob_tools, None, None).await
}

async fn composed_fixture_with_hook(
    script: Vec<ForkAuthorityStep>,
    id: &str,
    mob_tools: bool,
    hook: Option<Arc<dyn meerkat_meta::SessionHook>>,
    live_incarnation: Option<Arc<OnceLock<meerkat_core::service::LiveMobIncarnation>>>,
) -> (
    tempfile::TempDir,
    UnifiedRuntime,
    Arc<ForkAuthorityClient>,
    Arc<HostTools>,
    MobDefinition,
) {
    let state = tempfile::tempdir().unwrap();
    let root = state.path();
    let client = Arc::new(ForkAuthorityClient {
        script,
        requests: Mutex::new(vec![]),
        adoption: Mutex::new(None),
        shell_marker: Mutex::new(None),
    });
    let host = Arc::new(HostTools::inline());
    let bound = source_deny_ceiling(&host).await;
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{id}"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
comms = true
mob = {mob_tools}
"#
    ))
    .unwrap();
    let template = definition.clone();
    let (storage, provenance) =
        meerkat_meta::mob_composition_manifest::persistent_mob_storage(root.join("mob.sqlite3"))
            .unwrap();
    let module_config = MetaConfig {
        modules: vec![],
        discovery: DiscoverySpec {
            namespace: id.into(),
            modules: vec![],
        },
        pre_spawn: vec![],
    };
    let runtime = if let Some(hook) = hook {
        Box::pin(
            UnifiedRuntime::builder()
                .definition(definition)
                .persistent_state(root)
                .mob_storage(storage, provenance)
                .default_llm_client(client.clone())
                .session_hook(hook)
                .module_config(module_config)
                .timeout(Duration::from_secs(10))
                .build(),
        )
        .await
        .unwrap()
    } else {
        let spec =
            MobBootstrapSpec::persistent(definition, storage, provenance, root.to_path_buf(), 16)
                .await
                .unwrap()
                .with_child_mob_storage(meerkat_meta::ChildMobStorage::ProcessBound)
                .with_options(MobBootstrapOptions {
                    allow_ephemeral_sessions: true,
                    notify_orchestrator_on_resume: true,
                    default_llm_client: Some(client.clone()),
                });
        UnifiedRuntime::bootstrap(spec, module_config, Duration::from_secs(10))
            .await
            .unwrap()
    };
    if let Some(live_incarnation) = live_incarnation {
        live_incarnation
            .set(runtime.mob_handle().live_incarnation())
            .unwrap();
    }
    let mut source = SpawnMemberSpec::new("worker", AgentIdentity::from("source"));
    source.external_tools = Some(host.clone());
    source.inherited_tool_filter = Some(bound);
    source.tool_category_overrides.mob = if mob_tools {
        meerkat_core::ToolCategoryOverride::Enable
    } else {
        meerkat_core::ToolCategoryOverride::Disable
    };
    // The parent composition deliberately excludes the shell family. A
    // tooling-spawn row later requests a profile that mounts it.
    source.tool_category_overrides.shell = meerkat_core::ToolCategoryOverride::Disable;
    runtime.spawn(source).await.unwrap();
    runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .unwrap()
        .set_detached_completion_delivery(meerkat_mob_mcp::DetachedCompletionDelivery::Unavailable);
    (state, runtime, client, host, template)
}

#[tokio::test]
async fn fork_off_preserves_the_callers_build_bound() {
    use ForkAuthorityStep::{Call, End, ForkOff, Load};
    let (_state, runtime, client, host, _template) = composed_fixture(
        vec![ForkOff, Call(LOADED), Load(LOADED), Call(LOADED), End, End],
        "tool-fork-contract",
        true,
    )
    .await;
    run_turn(
        &runtime,
        "source",
        "fork a child to try the designated tool",
    )
    .await;
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    eprintln!(
        "FORK_TOOL_CONTRACT {}",
        json!({"request_tools":requests.iter().map(|request| &request.tools).collect::<Vec<_>>(),"messages":requests.last().map(|request| &request.messages),"effects":host.calls.load(Ordering::SeqCst)})
    );
    assert_eq!(
        requests.len(),
        6,
        "source tool dispatch drives the real child and returns"
    );
    assert!(requests[0].tools.iter().any(|name| name == "fork_off"));
    assert!(!requests[0].tools.iter().any(|name| name == LOADED));
    for request in &requests[1..5] {
        assert!(!request.tools.iter().any(|name| name == LOADED));
    }
    assert!(fork_authority_results(&requests[2], "authority-call-1")[0].is_error);
    assert!(fork_authority_results(&requests[4], "authority-call-3")[0].is_error);
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_council_participant_keeps_its_sources_build_bound() {
    use ForkAuthorityStep::{Call, End};
    let (_state, runtime, client, host, template) = composed_fixture(
        vec![End, Call(LOADED), End],
        "council-build-contract",
        false,
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let state = runtime.mob_runtime().agent_mob_mcp_state().unwrap();
    let outcome = state
        .temporary_council()
        .run(
            meerkat_mob_mcp::TemporaryCouncilRequest::new(
                meerkat_mob::temporary_council::TemporaryCouncilId::new("build-contract").unwrap(),
                template.clone(),
                vec![meerkat_mob_mcp::TemporaryCouncilParticipantSpec::new(
                    0,
                    "worker",
                    template.id,
                    AgentIdentity::from("source"),
                    AgentIdentity::from("council-seat"),
                    meerkat_mob::ProfileName::from("worker"),
                )],
                "Try the designated tool and finish.",
                meerkat_mob_mcp::TemporaryCouncilBounds::relative(Duration::from_mins(1), 1, 4096),
                meerkat_mob_mcp::MergeBackPolicy::NoMerge,
            )
            .process_bound(),
        )
        .await
        .unwrap();
    eprintln!("COUNCIL_BUILD_CONTRACT {outcome:?}");
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(!requests[0].tools.iter().any(|name| name == LOADED));
    assert!(!requests[1].tools.iter().any(|name| name == LOADED));
    assert!(fork_authority_results(&requests[2], "authority-call-1")[0].is_error);
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
}

#[derive(Clone, Copy, Debug)]
enum MemberForkEntry {
    Empty,
    Bounded,
    Boundary,
}

fn assert_hidden_probe(client: &ForkAuthorityClient, host: &HostTools, start: usize) {
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), start + 4);
    eprintln!(
        "BUILD_PROBE {}",
        json!({
            "tools": requests[start..].iter().map(|request| &request.tools).collect::<Vec<_>>(),
            "first_call": fork_authority_results(&requests[start + 1], &format!("authority-call-{start}")),
            "load": fork_authority_results(&requests[start + 2], &format!("authority-load-{}", start + 1)),
            "last_call": fork_authority_results(&requests[start + 3], &format!("authority-call-{}", start + 2)),
            "effects": host.calls.load(Ordering::SeqCst),
        })
    );
    for request in &requests[start..] {
        assert!(!request.tools.iter().any(|name| name == LOADED));
    }
    for (request, call) in [(start + 1, start), (start + 3, start + 2)] {
        let results = fork_authority_results(&requests[request], &format!("authority-call-{call}"));
        assert_eq!(results.len(), 1);
        assert!(results[0].is_error);
    }
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);
}

async fn member_entry_preserves_bound(entry: MemberForkEntry) {
    use ForkAuthorityStep::{Call, End, Load};
    let host = Arc::new(HostTools::new());
    let bound = source_deny_ceiling(&host).await;
    let (_state, runtime, client, host, observer) = fork_authority_fixture_with_source_filter(
        vec![End, Call(LOADED), Load(LOADED), Call(LOADED), End],
        &format!("member-bound-{entry:?}").to_lowercase(),
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let mut child = SpawnMemberSpec::new("worker", AgentIdentity::from("child"));
    // The live-delegation boundary path intentionally inherits no construction
    // handles. Mount the same host tool explicitly so an absent tool cannot
    // make this authority control pass.
    child.external_tools = Some(host.clone());
    match entry {
        MemberForkEntry::Empty => {
            runtime
                .mob_handle()
                .fork_member_at_empty_prefix(&AgentIdentity::from("source"), child)
                .await
                .unwrap();
            run_turn(&runtime, "child", "attempt the designated tool").await;
        }
        MemberForkEntry::Bounded => {
            child.initial_message = Some("attempt the designated tool".into());
            runtime
                .mob_handle()
                .fork_member_then_run_bounded(
                    &AgentIdentity::from("source"),
                    child,
                    None,
                    "bound-probe",
                    4096,
                    meerkat_core::DurableForkSourceAdmission::Quiescent,
                )
                .await
                .unwrap();
        }
        MemberForkEntry::Boundary => {
            let fork = runtime
                .mob_handle()
                .fork_member_at_turn_boundary(
                    &AgentIdentity::from("source"),
                    child,
                    None,
                    Duration::from_secs(10),
                )
                .await
                .unwrap();
            assert!(matches!(
                fork,
                meerkat_mob::ForkMemberAtTurnBoundary::Forked(_)
            ));
            run_turn(&runtime, "child", "attempt the designated tool").await;
        }
    }
    let child_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("child"))
        .await
        .unwrap();
    let child = observer
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    eprintln!(
        "MEMBER_ENTRY_RECORD {entry:?} {:?}",
        child.try_tool_visibility_state().unwrap()
    );
    runtime.shutdown().await;
    assert_hidden_probe(&client, &host, 1);
    assert_eq!(
        child
            .try_tool_visibility_state()
            .unwrap()
            .unwrap()
            .inherited_base_filter,
        meerkat_core::ToolFilter::Deny([LOADED.to_string()].into_iter().collect())
    );
}

#[tokio::test]
async fn an_empty_prefix_still_carries_the_source_bound() {
    member_entry_preserves_bound(MemberForkEntry::Empty).await;
}

#[tokio::test]
async fn a_bounded_fork_still_carries_the_source_bound() {
    member_entry_preserves_bound(MemberForkEntry::Bounded).await;
}

#[tokio::test]
async fn a_live_delegation_boundary_fork_still_carries_the_source_bound() {
    member_entry_preserves_bound(MemberForkEntry::Boundary).await;
}

#[tokio::test]
async fn an_unseated_committed_child_keeps_its_bound_when_adopted() {
    use ForkAuthorityStep::{Call, End, Load};
    let host = Arc::new(HostTools::new());
    let bound = source_deny_ceiling(&host).await;
    let (_state, runtime, client, host, service) = fork_authority_fixture_with_source_filter(
        vec![End, Call(LOADED), Load(LOADED), Call(LOADED), End],
        "adopt-committed-build",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let metadata = source.try_session_metadata().unwrap().unwrap();
    let mut binding = metadata.mob_member_binding.unwrap();
    binding.member = "adopted".into();
    let child_id = meerkat_core::SessionId::new();
    service
        .fork_durable_session_with_planned_identity(
            &source_id,
            None,
            child_id.clone(),
            None,
            Some(meerkat_core::DurableSessionForkTarget {
                member_binding: binding,
                cache_identity: None,
                source_admission: meerkat_core::DurableForkSourceAdmission::Quiescent,
                inherited_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            }),
            meerkat_session::ForkInstructionPolicies {
                inherited: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            },
        )
        .await
        .unwrap();
    // Capture the exact fork commit before any actor or roster seat exists.
    let committed = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    let committed_visibility = committed.try_tool_visibility_state().unwrap();
    eprintln!("UNSEATED_CHILD_VISIBILITY {committed_visibility:?}");
    let mut child = SpawnMemberSpec::new("worker", AgentIdentity::from("adopted"))
        .with_resume_bridge_session_id(child_id);
    child.external_tools = Some(host.clone());
    runtime.spawn(child).await.unwrap();
    run_turn(&runtime, "adopted", "attempt the designated tool").await;
    runtime.shutdown().await;
    assert_hidden_probe(&client, &host, 1);
    let visibility = committed_visibility.expect("the fork commit itself holds the bound");
    assert_eq!(
        visibility.inherited_base_filter,
        meerkat_core::ToolFilter::Deny([LOADED.to_string()].into_iter().collect())
    );
    assert!(visibility.active_requested_deferred_names.is_empty());
    assert!(visibility.staged_requested_deferred_names.is_empty());
    assert!(visibility.tool_grant_open_names.is_empty());
}

#[tokio::test]
async fn a_childs_own_fork_keeps_the_original_bound() {
    use ForkAuthorityStep::{Call, End, Load};
    let host = Arc::new(HostTools::new());
    let bound = source_deny_ceiling(&host).await;
    let (_state, runtime, client, host, _observer) = fork_authority_fixture_with_source_filter(
        vec![End, End, Call(LOADED), Load(LOADED), Call(LOADED), End],
        "grandchild-build-contract",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    runtime
        .fork_member(
            "source",
            SpawnMemberSpec::new("worker", AgentIdentity::from("child")),
            None,
        )
        .await
        .unwrap();
    run_turn(&runtime, "child", "finish").await;
    runtime
        .fork_member(
            "child",
            SpawnMemberSpec::new("worker", AgentIdentity::from("grandchild")),
            None,
        )
        .await
        .unwrap();
    run_turn(&runtime, "grandchild", "attempt the designated tool").await;
    runtime.shutdown().await;
    assert_hidden_probe(&client, &host, 2);
}

#[tokio::test]
async fn a_raw_rewind_commits_its_own_bound_before_any_build() {
    use ForkAuthorityStep::{Call, End, Load};
    let host = Arc::new(HostTools::new());
    let bound = source_deny_ceiling(&host).await;
    let (state, runtime, client, host, service) = fork_authority_fixture_with_source_filter(
        vec![End, Call(LOADED), Load(LOADED), Call(LOADED), End],
        "rewind-build-contract",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let metadata = source.try_session_metadata().unwrap().unwrap();
    let child_id = meerkat_core::SessionId::new();
    let request = meerkat_core::service::MemberRewindForkRequest {
        source_session_id: source_id,
        message_count: source.messages().len(),
        planned_child_session_id: child_id.clone(),
        member_binding: metadata.mob_member_binding.unwrap(),
        source: meerkat_core::service::MemberRewindSource::Current,
    };
    service
        .preflight_member_rewind_fork(&request)
        .await
        .unwrap();
    service.fork_member_rewind_child(&request).await.unwrap();
    let committed = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        !committed
            .metadata()
            .contains_key(meerkat_core::fork_notice::SESSION_FORK_SEED_KEY)
    );
    let visibility = committed.try_tool_visibility_state().unwrap();
    eprintln!("REWIND_COMMIT_VISIBILITY {visibility:?}");
    runtime.shutdown().await;
    // A host may rebuild the committed raw child directly, without a roster
    // carrier. Its existing document is the only authority supplied here.
    let mut config = meerkat::AgentBuildConfig::new("gpt-5.5");
    config.provider = Some(Provider::OpenAI);
    config.llm_client_override = Some(client.clone());
    config.tool_dispatcher_override = Some(host.clone());
    config.resume_session = Some(committed);
    let mut child = AgentFactory::new(state.path())
        .builtins(false)
        .comms(false)
        .mob(false)
        .build_agent(config, &Config::default())
        .await
        .unwrap();
    child
        .run(ContentInput::Text("attempt the designated tool".into()))
        .await
        .unwrap();
    assert_hidden_probe(&client, &host, 1);
    assert_eq!(
        visibility.unwrap().inherited_base_filter,
        meerkat_core::ToolFilter::Deny([LOADED.to_string()].into_iter().collect())
    );
}

#[tokio::test]
async fn an_attached_capability_keeps_the_source_bound_without_build_inheritance() {
    use ForkAuthorityStep::{Call, End, Load};
    use meerkat_mob::forked_participant::{
        ForkedParticipantAttachmentId, ForkedParticipantOperationScope, ForkedParticipantRequestId,
        ForkedParticipantReusePolicy,
    };
    let hook_host = Arc::new(HostTools::inline());
    let (_state, runtime, client, source_host, _template) = composed_fixture_with_hook(
        vec![End, Call(LOADED), Load(LOADED), Call(LOADED), End],
        "attached-build-contract",
        false,
        Some(Arc::new(HostBuildHook(hook_host.clone()))),
        None,
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let capability = runtime
        .mob_handle()
        .create_forked_participant(
            meerkat_mob::MobControlPrincipal::Owner,
            AgentIdentity::from("source"),
            ForkedParticipantRequestId::new("bound-probe").unwrap(),
            None,
            ForkedParticipantOperationScope::InvokeAndObserve,
            ForkedParticipantReusePolicy::OneShot,
            Duration::from_mins(1),
        )
        .await
        .unwrap();
    let child = SpawnMemberSpec::new("worker", AgentIdentity::from("attached"));
    runtime
        .mob_handle()
        .spawn_attached_forked_participant(
            meerkat_mob::MobControlPrincipal::Owner,
            &capability,
            ForkedParticipantAttachmentId::new("bound-seat").unwrap(),
            child,
        )
        .await
        .unwrap();
    run_turn(&runtime, "attached", "attempt the designated tool").await;
    runtime.shutdown().await;
    assert_hidden_probe(&client, &hook_host, 1);
    assert_eq!(source_host.calls.load(Ordering::SeqCst), 0);
}

#[derive(Clone, Copy, Debug)]
enum StoredSourceCase {
    AbsentVisibility,
    AbsentVisibilityAndExecution,
    MalformedVisibility,
    MissingBoundWitness,
    BoundWithoutExecution,
    LegacyInheritedMetadata,
}

async fn fork_reads_exact_stored_source(case: StoredSourceCase) {
    use ForkAuthorityStep::End;
    let host = Arc::new(HostTools::new());
    let bound = source_deny_ceiling(&host).await;
    let (_state, runtime, _client, _host, service) = fork_authority_fixture_with_source_filter(
        vec![End],
        &format!("stored-source-{case:?}").to_lowercase(),
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let mut document = serde_json::to_value(source).unwrap();
    let metadata = document["metadata"].as_object_mut().unwrap();
    // These rows inject a damaged/older stored document, never mint a source
    // authority. The original bound above was produced by the real factory.
    match case {
        StoredSourceCase::AbsentVisibility | StoredSourceCase::AbsentVisibilityAndExecution => {
            metadata.remove(meerkat_core::session::SESSION_TOOL_VISIBILITY_STATE_KEY);
            if matches!(case, StoredSourceCase::AbsentVisibilityAndExecution) {
                metadata.remove(meerkat_core::session::SESSION_METADATA_KEY);
            }
        }
        StoredSourceCase::MalformedVisibility => {
            metadata.insert(
                meerkat_core::session::SESSION_TOOL_VISIBILITY_STATE_KEY.into(),
                json!({"inherited_base_filter":"broken-filter"}),
            );
        }
        StoredSourceCase::MissingBoundWitness => {
            metadata
                .get_mut(meerkat_core::session::SESSION_TOOL_VISIBILITY_STATE_KEY)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("filter_witnesses");
        }
        StoredSourceCase::BoundWithoutExecution => {
            metadata.remove(meerkat_core::session::SESSION_METADATA_KEY);
        }
        StoredSourceCase::LegacyInheritedMetadata => {
            metadata.insert(
                meerkat_core::tool_scope::INHERITED_TOOL_FILTER_METADATA_KEY.into(),
                serde_json::to_value(meerkat_core::ToolFilter::Deny(
                    [LOADED.to_string()].into_iter().collect(),
                ))
                .unwrap(),
            );
        }
    }
    service.discard_live_session(&source_id).await.unwrap();
    service
        .runtime_store()
        .commit_session_snapshot(
            &meerkat_runtime::identifiers::LogicalRuntimeId::for_session(&source_id),
            meerkat_runtime::store::SerializedSessionSnapshot {
                session_snapshot: serde_json::to_vec(&document).unwrap().into(),
            },
        )
        .await
        .unwrap();
    let child_id = meerkat_core::SessionId::new();
    let result = service
        .fork_durable_session_with_planned_identity(
            &source_id,
            None,
            child_id.clone(),
            None,
            None,
            meerkat_session::ForkInstructionPolicies {
                inherited: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            },
        )
        .await;
    let child = service.load_persisted_session(&child_id).await.unwrap();
    eprintln!(
        "STORED_SOURCE_CASE {case:?} result={result:?} child_exists={}",
        child.is_some()
    );
    runtime.shutdown().await;
    match case {
        StoredSourceCase::AbsentVisibility | StoredSourceCase::AbsentVisibilityAndExecution => {
            result.expect("a missing record defaults exactly as the source's own resume does");
            assert!(
                child
                    .unwrap()
                    .try_tool_visibility_state()
                    .unwrap()
                    .is_none()
            );
        }
        _ => {
            assert!(
                matches!(
                    result,
                    Err(meerkat_core::service::SessionError::Unsupported(_))
                ),
                "{result:?}"
            );
            assert!(child.is_none(), "refusal precedes the first child commit");
        }
    }
}

#[tokio::test]
async fn absent_visibility_with_execution_metadata_matches_source_resume() {
    fork_reads_exact_stored_source(StoredSourceCase::AbsentVisibility).await;
}

#[tokio::test]
async fn absent_visibility_without_execution_metadata_matches_source_resume() {
    fork_reads_exact_stored_source(StoredSourceCase::AbsentVisibilityAndExecution).await;
}

#[tokio::test]
async fn malformed_source_visibility_commits_no_child() {
    fork_reads_exact_stored_source(StoredSourceCase::MalformedVisibility).await;
}

#[tokio::test]
async fn a_missing_source_bound_witness_commits_no_child() {
    fork_reads_exact_stored_source(StoredSourceCase::MissingBoundWitness).await;
}

#[tokio::test]
async fn a_bound_source_without_execution_identity_commits_no_child() {
    fork_reads_exact_stored_source(StoredSourceCase::BoundWithoutExecution).await;
}

#[tokio::test]
async fn the_child_owner_restores_only_the_committed_callback_bound() {
    use ForkAuthorityStep::{Call, End, Load};
    let host = Arc::new(HostTools::new());
    let bound = source_deny_ceiling(&host).await;
    let expected_filter = bound.filter().clone();
    let expected_witnesses = bound.witnesses().clone();
    let (_state, runtime, client, host, service) = fork_authority_fixture_with_source_filter(
        vec![
            Load(UNLOADED),
            End,
            Call(LOADED),
            Load(LOADED),
            Call(LOADED),
            End,
        ],
        "callback-owner-roundtrip",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "load the allowed tool then finish").await;
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        source
            .try_tool_visibility_state()
            .unwrap()
            .unwrap()
            .active_requested_deferred_names
            .contains(UNLOADED)
    );
    let child_id = meerkat_core::SessionId::new();
    let mut binding = source
        .try_session_metadata()
        .unwrap()
        .unwrap()
        .mob_member_binding
        .unwrap();
    binding.member = "child".into();
    service
        .fork_durable_session_with_planned_identity(
            &source_id,
            None,
            child_id.clone(),
            None,
            Some(meerkat_core::DurableSessionForkTarget {
                member_binding: binding,
                cache_identity: None,
                source_admission: meerkat_core::DurableForkSourceAdmission::Quiescent,
                inherited_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            }),
            meerkat_session::ForkInstructionPolicies {
                inherited: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            },
        )
        .await
        .unwrap();
    let committed = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    let before_build = committed.try_tool_visibility_state().unwrap();
    if let Some(directory) = std::env::var_os("MEERKAT_TEST_RECEIPT_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("callback-source-visibility.json"),
            serde_json::to_vec(&source.try_tool_visibility_state().unwrap()).unwrap(),
        )
        .unwrap();
        std::fs::write(
            directory.join("callback-child-session.json"),
            serde_json::to_vec(&committed).unwrap(),
        )
        .unwrap();
        std::fs::write(
            directory.join("callback-visibility.json"),
            serde_json::to_vec(&before_build).unwrap(),
        )
        .unwrap();
    }
    eprintln!(
        "COMMITTED_CHILD_VISIBILITY {}",
        serde_json::to_string(&before_build).unwrap()
    );
    let mut child = SpawnMemberSpec::new("worker", AgentIdentity::from("child"))
        .with_resume_bridge_session_id(child_id.clone());
    child.external_tools = Some(host.clone());
    runtime.spawn(child).await.unwrap();
    let rebuilt = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    let after_build = rebuilt.try_tool_visibility_state().unwrap().unwrap();
    run_turn(&runtime, "child", "attempt the designated tool").await;
    runtime.shutdown().await;
    assert_hidden_probe(&client, &host, 2);
    let before_build = before_build.expect("bound exists before any build");
    assert_eq!(before_build.inherited_base_filter, expected_filter);
    assert_eq!(before_build.filter_witnesses, expected_witnesses);
    assert_eq!(
        after_build.inherited_base_filter,
        before_build.inherited_base_filter
    );
    assert_eq!(after_build.filter_witnesses, before_build.filter_witnesses);
    assert!(before_build.active_requested_deferred_names.is_empty());
    assert!(before_build.staged_requested_deferred_names.is_empty());
    assert!(before_build.requested_witnesses.is_empty());
    assert!(before_build.tool_grant_open_names.is_empty());
    assert_eq!(before_build.active_revision, 0);
    assert_eq!(before_build.staged_revision, 0);
}

async fn reopen_build_runtime(
    root: &std::path::Path,
    mob_id: &str,
    client: Arc<ForkAuthorityClient>,
) -> (
    UnifiedRuntime,
    Arc<PersistentSessionService<FactoryAgentBuilder>>,
) {
    let session_store: Arc<dyn meerkat::SessionStore> =
        Arc::new(meerkat_store::SqliteSessionStore::open(root.join("sessions.sqlite")).unwrap());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
        meerkat_runtime::store::SqliteRuntimeStore::new(root.join("runtime.sqlite")).unwrap(),
    );
    let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(meerkat_store::MemoryBlobStore::new());
    let factory = AgentFactory::new(root).comms(true).builtins(false);
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(Arc::clone(
        &session_store,
    ))));
    builder.default_blob_store = Some(Arc::clone(&blobs));
    builder.default_llm_client = Some(client.clone());
    let service = Arc::new(PersistentSessionService::new(
        builder,
        8,
        session_store,
        runtime_store,
        blobs,
    ));
    let observer = service.clone();
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
comms = true
mob = false
"#
    ))
    .unwrap();
    let spec = MobBootstrapSpec::new(definition, MobStorage::in_memory(), service).with_options(
        MobBootstrapOptions {
            allow_ephemeral_sessions: false,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(client.clone()),
        },
    );
    let runtime = UnifiedRuntime::bootstrap(
        spec,
        MetaConfig {
            modules: vec![],
            discovery: DiscoverySpec {
                namespace: mob_id.into(),
                modules: vec![],
            },
            pre_spawn: vec![],
        },
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    (runtime, observer)
}

#[tokio::test]
async fn a_childs_own_record_keeps_the_bound_after_restart_and_resume() {
    use ForkAuthorityStep::{Call, End, Load};
    let host = Arc::new(HostTools::new());
    let bound = source_deny_ceiling(&host).await;
    let expected_filter = bound.filter().clone();
    let expected_witnesses = bound.witnesses().clone();
    let (state, runtime, client, host, service) = fork_authority_fixture_with_source_filter(
        vec![End, End, Call(LOADED), Load(LOADED), Call(LOADED), End],
        "restarted-build-contract",
        host,
        Some(bound),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    runtime
        .fork_member(
            "source",
            SpawnMemberSpec::new("worker", AgentIdentity::from("child")),
            None,
        )
        .await
        .unwrap();
    run_turn(&runtime, "child", "finish").await;
    let child_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("child"))
        .await
        .unwrap();
    let before = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap()
        .try_tool_visibility_state()
        .unwrap()
        .unwrap();
    runtime.shutdown().await;
    drop(runtime);
    drop(service);
    // A new service and mob actor reopen both SQLite stores. The new roster
    // has no source seat and no fork inheritance carrier to restore from.
    let (runtime, service) =
        reopen_build_runtime(state.path(), "restarted-build-contract", client.clone()).await;
    let mut child = SpawnMemberSpec::new("worker", AgentIdentity::from("child"))
        .with_resume_bridge_session_id(child_id.clone());
    child.external_tools = Some(host.clone());
    runtime.spawn(child).await.unwrap();
    let after = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap()
        .try_tool_visibility_state()
        .unwrap()
        .unwrap();
    run_turn(&runtime, "child", "attempt the designated tool").await;
    runtime.shutdown().await;
    assert_hidden_probe(&client, &host, 2);
    assert_eq!(before.inherited_base_filter, expected_filter);
    assert_eq!(before.filter_witnesses, expected_witnesses);
    assert_eq!(after.inherited_base_filter, before.inherited_base_filter);
    assert_eq!(after.filter_witnesses, before.filter_witnesses);
}

#[tokio::test]
async fn an_unbound_source_preserves_the_stored_fork_document() {
    use ForkAuthorityStep::End;
    let (_state, runtime, _client, _host, service) = fork_authority_fixture_with_source_filter(
        vec![End],
        "unbound-document-contract",
        Arc::new(HostTools::inline()),
        None,
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    service.discard_live_session(&source_id).await.unwrap();
    let mut source_document = serde_json::to_vec(&source).unwrap();
    let mut source_id = source_id;
    if let Some(path) = std::env::var_os("MEERKAT_TEST_SOURCE_SNAPSHOT") {
        source_document = std::fs::read(path).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&source_document).unwrap();
        source_id = meerkat_core::SessionId::parse(value["id"].as_str().unwrap()).unwrap();
        service
            .runtime_store()
            .commit_session_snapshot(
                &meerkat_runtime::identifiers::LogicalRuntimeId::for_session(&source_id),
                meerkat_runtime::store::SerializedSessionSnapshot {
                    session_snapshot: source_document.clone().into(),
                },
            )
            .await
            .unwrap();
    }
    let child_id = meerkat_core::SessionId::parse("c4e71d46-1c40-4da9-870b-de802694d68e").unwrap();
    service
        .fork_durable_session_with_planned_identity(
            &source_id,
            None,
            child_id.clone(),
            None,
            None,
            meerkat_session::ForkInstructionPolicies {
                inherited: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            },
        )
        .await
        .unwrap();
    let child = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    assert!(child.try_tool_visibility_state().unwrap().is_none());
    if let Some(directory) = std::env::var_os("MEERKAT_TEST_RECEIPT_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("unbound-source-session.json"),
            &source_document,
        )
        .unwrap();
        std::fs::write(
            directory.join("unbound-child-session.json"),
            serde_json::to_vec(&child).unwrap(),
        )
        .unwrap();
    }
    runtime.shutdown().await;
}

// Fixture construction mounts the same host tool on a capability child while
// leaving every inherited authority field to the normal factory path.
struct HostBuildHook(Arc<HostTools>);

#[async_trait]
impl meerkat_meta::SessionHook for HostBuildHook {
    async fn before_create(
        &self,
        req: &mut meerkat_core::service::CreateSessionRequest,
    ) -> Result<(), meerkat_core::service::SessionError> {
        let build = req.build.as_mut().unwrap();
        if let Some(inner) = build.external_tools.as_ref() {
            if !inner.tools().iter().any(|tool| tool.name == LOADED) {
                build.external_tools = Some(Arc::new(OperatorToolsWithHost {
                    inner: inner.clone(),
                    host: self.0.clone(),
                }));
            }
        } else {
            build.external_tools = Some(self.0.clone());
        }
        Ok(())
    }
}

struct OperatorBuildHook {
    mob_id: String,
    live_incarnation: Arc<OnceLock<meerkat_core::service::LiveMobIncarnation>>,
    host: Arc<HostTools>,
}

struct OperatorToolsWithHost {
    inner: Arc<dyn AgentToolDispatcher>,
    host: Arc<HostTools>,
}

#[async_trait]
impl AgentToolDispatcher for OperatorToolsWithHost {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.inner
            .tools()
            .iter()
            .chain(self.host.tools().iter())
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }
    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<meerkat_core::service::MobToolAuthorityContext>>>,
    ) {
        self.inner.bind_session_mob_tool_authority(authority);
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        if call.name == LOADED || call.name == UNLOADED {
            self.host.dispatch(call).await
        } else {
            self.inner.dispatch(call).await
        }
    }
    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        if call.name == LOADED || call.name == UNLOADED {
            self.host.dispatch_with_context(call, context).await
        } else {
            self.inner.dispatch_with_context(call, context).await
        }
    }
}

#[async_trait]
impl meerkat_meta::SessionHook for OperatorBuildHook {
    async fn before_create(
        &self,
        req: &mut meerkat_core::service::CreateSessionRequest,
    ) -> Result<(), meerkat_core::service::SessionError> {
        let build = req.build.as_mut().unwrap();
        let authority = build.mob_tool_authority_context.as_ref().unwrap();
        let incarnation = *self
            .live_incarnation
            .get()
            .expect("fixture binds its live mob before spawning");
        assert_eq!(
            authority.mob_incarnations()[&self.mob_id],
            incarnation.incarnation()
        );
        build.mob_tool_authority_context = Some(
            meerkat_runtime::mob_operator_authority::grant_manage_mob(
                authority,
                &self.mob_id,
                incarnation,
            )
            .unwrap(),
        );
        let inner = build.external_tools.as_ref().unwrap();
        if !inner.tools().iter().any(|tool| tool.name == LOADED) {
            build.external_tools = Some(Arc::new(OperatorToolsWithHost {
                inner: inner.clone(),
                host: self.host.clone(),
            }));
        }
        Ok(())
    }
}

#[tokio::test]
async fn operator_resume_of_an_unseated_child_restores_its_own_bound() {
    use ForkAuthorityStep::{Adopt, Call, End, Load};
    let hook_host = Arc::new(HostTools::inline());
    let live_incarnation = Arc::new(OnceLock::new());
    let (_state, runtime, client, source_host, _template) = composed_fixture_with_hook(
        vec![
            End,
            Adopt,
            End,
            Call(LOADED),
            Load(LOADED),
            Call(LOADED),
            End,
        ],
        "operator-resume-build",
        true,
        Some(Arc::new(OperatorBuildHook {
            live_incarnation: live_incarnation.clone(),
            mob_id: "operator-resume-build".into(),
            host: hook_host.clone(),
        })),
        Some(live_incarnation),
    )
    .await;
    run_turn(&runtime, "source", "finish").await;
    let service = runtime.mob_runtime().session_service().unwrap().clone();
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("source"))
        .await
        .unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let mut binding = source
        .try_session_metadata()
        .unwrap()
        .unwrap()
        .mob_member_binding
        .unwrap();
    binding.member = "adopted".into();
    let fork = service
        .fork_persisted_session(
            &source_id,
            None,
            None,
            meerkat_core::DurableSessionForkTarget {
                member_binding: binding,
                cache_identity: None,
                source_admission: meerkat_core::DurableForkSourceAdmission::Quiescent,
                inherited_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            },
        )
        .await
        .unwrap();
    let committed = service
        .load_persisted_session(&fork.session_id)
        .await
        .unwrap()
        .unwrap();
    let before = committed.try_tool_visibility_state().unwrap();
    *client.adoption.lock().unwrap() = Some(fork.session_id.clone());
    run_turn(
        &runtime,
        "source",
        "seat the committed child through the operator tool",
    )
    .await;
    let adopted = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("adopted"))
        .await
        .unwrap();
    assert_eq!(adopted, fork.session_id);
    run_turn(&runtime, "adopted", "attempt the designated tool").await;
    runtime.shutdown().await;
    assert_hidden_probe(&client, &hook_host, 3);
    let requests = client.requests.lock().unwrap();
    assert!(requests[1].tools.iter().any(|tool| tool == "spawn_member"));
    assert!(!fork_authority_results(&requests[2], "authority-adopt-1")[0].is_error);
    assert_eq!(source_host.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        before.unwrap().inherited_base_filter,
        meerkat_core::ToolFilter::Deny([LOADED.to_string()].into_iter().collect())
    );
}

#[tokio::test]
async fn the_child_owner_restores_an_actual_tooling_spawn_bound() {
    use ForkAuthorityStep::{End, Shell, ToolingSpawn};
    let hook_host = Arc::new(HostTools::inline());
    let live_incarnation = Arc::new(OnceLock::new());
    let (state, runtime, client, _host, _template) = composed_fixture_with_hook(
        vec![ToolingSpawn, End, Shell, End, Shell, End],
        "parent-composition-build",
        true,
        Some(Arc::new(OperatorBuildHook {
            live_incarnation: live_incarnation.clone(),
            mob_id: "parent-composition-build".into(),
            host: hook_host,
        })),
        Some(live_incarnation),
    )
    .await;
    let marker = state.path().join("shell-effect");
    *client.shell_marker.lock().unwrap() = Some(marker.clone());
    run_turn(&runtime, "source", "spawn a worker with explicit tooling").await;
    run_turn(&runtime, "tooling-source", "attempt the shell tool").await;
    assert!(
        !marker.exists(),
        "the source's actual parent composition denies shell execution"
    );
    let service = runtime.mob_runtime().session_service().unwrap().clone();
    let source_id = runtime
        .mob_handle()
        .resolve_bridge_session_id(&AgentIdentity::from("tooling-source"))
        .await
        .unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let source_visibility = source.try_tool_visibility_state().unwrap().unwrap();
    assert_ne!(
        source_visibility.inherited_base_filter,
        meerkat_core::ToolFilter::All
    );
    let mut binding = source
        .try_session_metadata()
        .unwrap()
        .unwrap()
        .mob_member_binding
        .unwrap();
    binding.member = "tooling-child".into();
    let fork = service
        .fork_persisted_session(
            &source_id,
            None,
            None,
            meerkat_core::DurableSessionForkTarget {
                member_binding: binding,
                cache_identity: None,
                source_admission: meerkat_core::DurableForkSourceAdmission::Quiescent,
                inherited_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
                declared_instructions: meerkat_core::ForkInstructionPolicy::ReactivateInherited,
            },
        )
        .await
        .unwrap();
    let child = service
        .load_persisted_session(&fork.session_id)
        .await
        .unwrap()
        .unwrap();
    let before = child.try_tool_visibility_state().unwrap();
    if let Some(directory) = std::env::var_os("MEERKAT_TEST_RECEIPT_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("parent-composition-child-session.json"),
            serde_json::to_vec(&child).unwrap(),
        )
        .unwrap();
        std::fs::write(
            directory.join("parent-composition-visibility.json"),
            serde_json::to_vec(&before).unwrap(),
        )
        .unwrap();
        std::fs::write(
            directory.join("parent-composition-source-visibility.json"),
            serde_json::to_vec(&source_visibility).unwrap(),
        )
        .unwrap();
    }
    let wider = MobDefinition::from_toml(
        r#"
[mob]
id = "parent-bound-template"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
builtins = true
shell = true
comms = true
mob = true
"#,
    )
    .unwrap();
    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("tooling-child"))
        .with_resume_bridge_session_id(fork.session_id.clone());
    spec.override_profile = Some(
        wider.profiles[&meerkat_mob::ProfileName::from("worker")]
            .as_inline()
            .unwrap()
            .clone(),
    );
    runtime.spawn(spec).await.unwrap();
    let restored = service
        .load_persisted_session(&fork.session_id)
        .await
        .unwrap()
        .unwrap()
        .try_tool_visibility_state()
        .unwrap()
        .unwrap();
    run_turn(&runtime, "tooling-child", "attempt the shell tool").await;
    runtime.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(requests.len(), 6);
    eprintln!(
        "PARENT_COMPOSITION_PROBE {}",
        json!({"source_tools":requests[2].tools,
        "child_tools":requests[4].tools,"child_result":fork_authority_results(&requests[5], "authority-shell-4"),
        "shell_effect":marker.exists(),"before":before,"after":restored})
    );
    assert!(!fork_authority_results(&requests[1], "authority-spawn-0")[0].is_error);
    assert!(fork_authority_results(&requests[3], "authority-shell-2")[0].is_error);
    assert!(!requests[2].tools.iter().any(|name| name == "shell"));
    assert!(!requests[4].tools.iter().any(|name| name == "shell"));
    assert!(fork_authority_results(&requests[5], "authority-shell-4")[0].is_error);
    assert!(!marker.exists());
    let before = before.expect("parent composition is durable from the fork commit");
    assert_eq!(
        before.inherited_base_filter,
        source_visibility.inherited_base_filter
    );
    assert_eq!(before.filter_witnesses, source_visibility.filter_witnesses);
    assert_eq!(restored.inherited_base_filter, before.inherited_base_filter);
    assert_eq!(restored.filter_witnesses, before.filter_witnesses);
}

#[tokio::test]
async fn legacy_inherited_metadata_matches_the_source_resume_refusal() {
    fork_reads_exact_stored_source(StoredSourceCase::LegacyInheritedMetadata).await;
}
