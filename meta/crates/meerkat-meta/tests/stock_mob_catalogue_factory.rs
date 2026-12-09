//! Default stock catalogues preserve their request bytes; explicitly opted local
//! mob catalogues remain exact through the real AgentFactory.
//! The model and host are fixtures. Stock surfaces use production constructors.
//! Announcements and remote upcalls are compatibility controls, not opted support.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory, Config, FactoryAgentBuilder};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::service::{MobToolSnapshotContext, MobToolsBuildArgs, MobToolsFactory};
use meerkat_core::{
    AgentToolDispatcher, DynamicToolComposite, Provider, SessionId, StopReason, ToolCallView,
    ToolCatalogCapabilities, ToolDef, ToolDispatchOutcome, ToolError, ToolResult,
};
use meerkat_meta::mob_announcements::tools::MobAnnouncementTools;
use meerkat_mob::runtime::member_upcall::{MemberUpcallBindingStamp, MemberUpcallToolDispatcher};
use meerkat_mob::{
    AgentIdentity, MobBuilder, MobControlPrincipal, MobDefinition, MobHandle, MobStorage,
};
use meerkat_mob_mcp::{AgentMobToolSurface, AgentMobToolSurfaceFactory, MobMcpState};
use serde_json::json;

const MODEL: &str = "gpt-5.5";
const PROBE: &str = "stock_catalogue_probe";

#[derive(Default)]
struct Counts {
    asks: AtomicUsize,
    dispatches: AtomicUsize,
}

struct CountedSource(Arc<Counts>);

#[async_trait]
impl AgentToolDispatcher for CountedSource {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.0.asks.fetch_add(1, Ordering::SeqCst);
        vec![Arc::new(ToolDef::new(
            PROBE,
            "Count one actual host call.",
            json!({"type":"object","properties":{}}),
        ))]
        .into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        assert_eq!(call.name, PROBE);
        self.0.dispatches.fetch_add(1, Ordering::SeqCst);
        Ok(ToolResult::new(call.id.to_owned(), "{}".to_owned(), false).into())
    }
}

#[derive(Default)]
struct ModelCapture {
    offerings: Mutex<Vec<Vec<u8>>>,
    requests: Mutex<Vec<Vec<u8>>>,
    counted_round: AtomicUsize,
}

struct CallThenDone {
    counts: Arc<Counts>,
    capture: Arc<ModelCapture>,
}

#[async_trait]
impl LlmClient for CallThenDone {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        let mut offerings = self.capture.offerings.lock().unwrap();
        let first = offerings.is_empty();
        offerings.push(serde_json::to_vec(&request.tools).unwrap());
        self.capture
            .requests
            .lock()
            .unwrap()
            .push(serde_json::to_vec(request).unwrap());
        let (event, stop) = if first {
            // Excludes factory construction and first-request listing; includes
            // the actual plan, dispatch and preparation of the next request.
            self.counts.asks.store(0, Ordering::SeqCst);
            (
                LlmEvent::ToolCallComplete {
                    id: "stock-probe-call".to_owned(),
                    name: PROBE.to_owned(),
                    args: json!({}),
                    meta: None,
                },
                StopReason::ToolUse,
            )
        } else {
            self.capture
                .counted_round
                .store(self.counts.asks.load(Ordering::SeqCst), Ordering::SeqCst);
            (
                LlmEvent::TextDelta {
                    delta: "done".to_owned(),
                    meta: None,
                },
                StopReason::EndTurn,
            )
        };
        Box::pin(futures::stream::iter(vec![
            Ok(event),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    Default::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(stop),
            }),
        ]))
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// External baseline receipts avoid committing large generated tool schemas.
/// Qualification sets this directory to captures from the untouched base source.
fn compare_baseline(name: &str, bytes: &[u8]) {
    if let Some(path) = std::env::var_os("MEERKAT_STOCK_CATALOGUE_BASELINE") {
        let expected = std::fs::read(std::path::PathBuf::from(path).join(name)).unwrap();
        capture_bytes(name, bytes);
        assert!(
            bytes == expected,
            "original source bytes differ: {name} ({} vs {} bytes)",
            bytes.len(),
            expected.len()
        );
    }
}

fn capture_bytes(name: &str, bytes: &[u8]) {
    if let Some(path) = std::env::var_os("MEERKAT_STOCK_CATALOGUE_CAPTURE") {
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(std::path::PathBuf::from(path).join(name), bytes).unwrap();
    }
}

struct Stock {
    root: tempfile::TempDir,
    handle: MobHandle,
    state: Arc<MobMcpState>,
    local: Arc<dyn AgentToolDispatcher>,
    remote: Arc<dyn AgentToolDispatcher>,
    discovery: meerkat_core::ToolDiscovery,
}

impl Stock {
    async fn new() -> Self {
        Self::from_profile_mode(None).await
    }

    async fn from_profile_mode(mode: Option<&str>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let service = Arc::new(meerkat_session::EphemeralSessionService::new(
            FactoryAgentBuilder::new(
                AgentFactory::new(root.path().join("service")),
                Config::default(),
            ),
            8,
        ));
        let discovery_table = mode.map_or_else(String::new, |mode| {
            format!("\n[profiles.worker.tools.discovery]\nmode = {mode:?}\n")
        });
        let definition = MobDefinition::from_toml(&format!(
            r#"[mob]
id = "stock-catalogue-mob"
[profiles.worker]
model = "{MODEL}"
runtime_mode = "turn_driven"
[profiles.worker.tools]
mob = true
{discovery_table}"#,
        ))
        .unwrap();
        let meerkat_mob::ProfileBinding::Inline(profile) =
            &definition.profiles[&meerkat_mob::ProfileName::from("worker")]
        else {
            panic!("the fixture uses an actual inline profile");
        };
        let discovery = profile.tools.discovery.to_build();
        let handle = MobBuilder::new(definition, MobStorage::in_memory())
            .with_session_service(service.clone())
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .unwrap();
        let local = handle.member_operator_tools_for_test().unwrap();
        let state = Arc::new(MobMcpState::new(service, MobControlPrincipal::Owner).unwrap());
        let remote = Arc::new(MemberUpcallToolDispatcher::new(
            AgentIdentity::from("remote-worker"),
            Arc::new(MemberUpcallBindingStamp::new(
                1,
                1,
                "stock-host",
                1,
                "stock-session",
            )),
            meerkat_core::comms::PeerRoute::new(meerkat_core::comms::PeerId::from_ed25519_pubkey(
                &[9; 32],
            )),
            Arc::new(
                meerkat_comms::CommsRuntime::inproc_only(&format!(
                    "stock-remote-{}",
                    root.path().file_name().unwrap().to_string_lossy(),
                ))
                .unwrap(),
            ),
            None,
        ));
        Self {
            root,
            handle,
            state,
            local,
            remote,
            discovery,
        }
    }

    fn announcements(&self) -> Arc<dyn AgentToolDispatcher> {
        Arc::new(MobAnnouncementTools::new(Arc::new(OnceLock::new())))
    }

    async fn leaves(&self) -> Vec<(&'static str, Arc<dyn AgentToolDispatcher>)> {
        let factory = AgentMobToolSurfaceFactory::new(self.state.clone());
        let empty = factory
            .build_mob_tools(MobToolsBuildArgs {
                session_id: SessionId::new(),
                model: MODEL.to_owned(),
                provider: Provider::OpenAI,
                self_hosted_server_id: None,
                authority_context: None,
                effective_authority: None,
                comms_name: None,
                comms_runtime: None,
                snapshot_context: MobToolSnapshotContext::Standalone,
                tool_discovery: Default::default(),
            })
            .await
            .unwrap();
        let agent = Arc::new(AgentMobToolSurface::new(
            self.state.clone(),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority().unwrap(),
            MODEL.to_owned(),
            SessionId::new(),
            None,
            None,
            None,
        ));
        vec![
            (
                "EmptyToolDispatcher",
                Arc::new(meerkat_tools::EmptyToolDispatcher),
            ),
            ("EmptyAgentToolSurface", empty),
            ("MobAnnouncementTools", self.announcements()),
            ("AgentMobToolSurface", agent),
            ("MobOperatorToolDispatcher", self.local.clone()),
            ("MemberUpcallToolDispatcher", self.remote.clone()),
        ]
    }
}

struct CapturingMobFactory {
    inner: AgentMobToolSurfaceFactory,
    label: String,
    expected_discovery: meerkat_core::ToolDiscovery,
}

#[async_trait]
impl MobToolsFactory for CapturingMobFactory {
    async fn build_mob_tools(
        &self,
        args: MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        assert!(matches!(
            &args.snapshot_context,
            MobToolSnapshotContext::ParentOwned(_)
        ));
        assert_eq!(args.tool_discovery, self.expected_discovery);
        let leaf = self.inner.build_mob_tools(args).await?;
        assert_eq!(
            leaf.tool_catalog_capabilities().exact_catalog,
            self.expected_discovery.asks_for_deferral()
        );
        if !self.expected_discovery.asks_for_deferral() && self.label.starts_with("agent-") {
            compare_baseline(
                &format!("factory-mob-leaf-{}.json", self.label),
                &serde_json::to_vec(&leaf_snapshot(leaf.as_ref())).unwrap(),
            );
        }
        println!(
            "STOCK_FACTORY {} ParentOwned snapshot {}",
            self.label,
            parity_debug_hash(&leaf_snapshot(leaf.as_ref()))
        );
        if let Some(path) = std::env::var_os("MEERKAT_STOCK_CATALOGUE_CAPTURE") {
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(
                std::path::PathBuf::from(path)
                    .join(format!("factory-mob-leaf-{}.json", self.label)),
                serde_json::to_vec(&leaf_snapshot(leaf.as_ref())).unwrap(),
            )
            .unwrap();
        }
        Ok(leaf)
    }
}

async fn stock_agent(stock: &Stock, label: &str, build: AgentBuildConfig) -> meerkat::DynAgent {
    stock_agent_with_mob(stock, label, build, true).await
}

async fn stock_agent_with_mob(
    stock: &Stock,
    label: &str,
    build: AgentBuildConfig,
    mob: bool,
) -> meerkat::DynAgent {
    stock_agent_with_discovery(stock, label, build, mob, stock.discovery.clone()).await
}

async fn stock_agent_with_discovery(
    stock: &Stock,
    label: &str,
    build: AgentBuildConfig,
    mob: bool,
    discovery: meerkat_core::ToolDiscovery,
) -> meerkat::DynAgent {
    stock_agent_with_discovery_and_workgraph(stock, label, build, mob, discovery, true).await
}

async fn stock_agent_with_discovery_and_workgraph(
    stock: &Stock,
    label: &str,
    mut build: AgentBuildConfig,
    mob: bool,
    discovery: meerkat_core::ToolDiscovery,
    with_workgraph: bool,
) -> meerkat::DynAgent {
    let grant = meerkat_core::service::WorkGraphNamespaceGrant::new(
        "stock-catalogue".to_owned(),
        "main".to_owned(),
    )
    .unwrap();
    let workgraph = meerkat::WorkGraphService::with_namespace_grant(
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
        grant.clone(),
    )
    .unwrap();
    let factory = AgentFactory::new(stock.root.path().join(label))
        .project_root(stock.root.path())
        .context_root(stock.root.path())
        .user_config_root(stock.root.path().join("user-config"))
        .builtins(true)
        .shell(true)
        .comms(true)
        .schedule(true)
        .workgraph(with_workgraph)
        .memory(true)
        .mob(mob)
        .with_comms_runtime(Arc::new(
            meerkat_comms::CommsRuntime::inproc_only(&format!(
                "stock-factory-{label}-{}",
                stock.root.path().file_name().unwrap().to_string_lossy(),
            ))
            .unwrap(),
        ))
        .mob_tools_factory(Arc::new(CapturingMobFactory {
            inner: AgentMobToolSurfaceFactory::new(stock.state.clone()),
            label: label.to_owned(),
            expected_discovery: discovery.clone(),
        }));
    build.tool_discovery = discovery;
    build.override_mob = if mob {
        meerkat_core::ToolCategoryOverride::Enable
    } else {
        meerkat_core::ToolCategoryOverride::Disable
    };
    build.schedule_tools = Some(Arc::new(meerkat_schedule::ScheduleToolDispatcher::new(
        meerkat_schedule::ScheduleService::new(Arc::new(
            meerkat_schedule::MemoryScheduleStore::default(),
        )),
    )));
    build.workgraph_tools = with_workgraph.then(|| {
        Arc::new(meerkat::WorkGraphToolSurface::new(workgraph)) as Arc<dyn AgentToolDispatcher>
    });
    build.workgraph_namespace_grant = with_workgraph.then_some(grant);
    factory
        .build_agent(build, &Config::default())
        .await
        .unwrap()
}

async fn factory_round(
    stock: &Stock,
    remote: bool,
    announcements: bool,
    levels: usize,
) -> (bool, usize, Vec<Vec<u8>>) {
    let counts = Arc::new(Counts::default());
    let capture = Arc::new(ModelCapture::default());
    let operator = if remote {
        stock.remote.clone()
    } else {
        stock.local.clone()
    };
    let mut sources: Vec<Arc<dyn AgentToolDispatcher>> =
        vec![Arc::new(CountedSource(counts.clone())), operator];
    if announcements {
        sources.push(stock.announcements());
    }
    let mut external: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(sources));
    // Added composition levels wrap the same actual stock surface. Inserting
    // an EmptyToolDispatcher here would invent an opted-in stock branch that
    // production does not mount (its compatible unit-struct default stays nonexact).
    for _ in 0..levels {
        external = Arc::new(DynamicToolComposite::new(vec![external]));
    }
    let mut agent = stock_agent(
        stock,
        &format!("agent-{remote}-{announcements}-{levels}"),
        AgentBuildConfig {
            llm_client_override: Some(Arc::new(CallThenDone {
                counts: counts.clone(),
                capture: capture.clone(),
            })),
            external_tools: Some(external),
            ..AgentBuildConfig::new(MODEL)
        },
    )
    .await;
    let exact = agent.tool_catalog_view().unwrap().exact_catalog;
    agent
        .run("Call the stock catalogue probe once.".into())
        .await
        .unwrap();
    assert_eq!(counts.dispatches.load(Ordering::SeqCst), 1);
    if let Some(path) = std::env::var_os("MEERKAT_STOCK_CATALOGUE_CAPTURE") {
        let path = std::path::PathBuf::from(path);
        std::fs::create_dir_all(&path).unwrap();
        for (request, bytes) in capture.requests.lock().unwrap().iter().enumerate() {
            std::fs::write(
                path.join(format!(
                    "request-{remote}-{announcements}-{levels}-{request}.json"
                )),
                bytes,
            )
            .unwrap();
        }
    }
    let offerings = capture.offerings.lock().unwrap().clone();
    assert_eq!(offerings.len(), 2);
    assert_eq!(
        offerings[0], offerings[1],
        "inline tools stay identical across the call"
    );
    let defs: Vec<ToolDef> = serde_json::from_slice(&offerings[0]).unwrap();
    assert!(
        !defs
            .iter()
            .any(|tool| tool.name.as_str() == "tool_catalog_search"
                || tool.name.as_str() == "tool_catalog_load")
    );
    for required in [
        PROBE,
        "shell",
        "shell_jobs",
        "send_message",
        "meerkat_schedule_create",
        "workgraph_list",
        "memory_search",
        "memory_handover",
        "delegate",
        "spawn_member",
    ] {
        assert!(
            defs.iter().any(|tool| tool.name.as_str() == required),
            "enabled stock family must offer {required}"
        );
    }
    for name in ["mob_announce", "mob_subscription"] {
        assert_eq!(
            defs.iter().any(|tool| tool.name.as_str() == name),
            announcements,
            "{name} matches the fixture's real mounted sources"
        );
    }
    (
        exact,
        capture.counted_round.load(Ordering::SeqCst),
        offerings,
    )
}

#[tokio::test]
async fn default_and_explicit_inline_factories_preserve_original_offering_bytes() {
    for mode in [None, Some("inline")] {
        let stock = Stock::from_profile_mode(mode).await;
        for (remote, announcements) in [(false, true), (true, true), (false, false)] {
            let (exact, asks, offerings) = factory_round(&stock, remote, announcements, 0).await;
            assert!(!exact, "legacy source stays nonexact: {mode:?}");
            let name = format!("inline-{remote}-{announcements}-0.json");
            compare_baseline(&name, &offerings[0]);
            capture_bytes(&format!("default-{mode:?}-{name}"), &offerings[0]);
            println!(
                "STOCK_DEFAULT_FACTORY mode={mode:?} remote={remote} announcements={announcements} asks={asks}"
            );
        }
        stock.handle.destroy().await.unwrap();
    }
}

/// Same actual session-bound constructor in both modes. Source reads for one
/// catalogue projection are separate from the full fenced-call measurement:
/// resolving ownership at every composition level can still add call overhead.
async fn session_bound_factory_round(
    stock: &Stock,
    levels: usize,
    with_workgraph: bool,
) -> (usize, Vec<u8>) {
    let counts = Arc::new(Counts::default());
    let capture = Arc::new(ModelCapture::default());
    let (operator, authority) = stock
        .handle
        .session_bound_member_operator_tools_for_test(stock.discovery.clone())
        .unwrap();
    let exact = stock.discovery.asks_for_deferral();
    assert_eq!(operator.tool_catalog_capabilities().exact_catalog, exact);
    let mut external: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
        Arc::new(CountedSource(counts.clone())),
        operator,
    ]));
    for depth in 0..=levels {
        if depth > 0 {
            external = Arc::new(DynamicToolComposite::new(vec![external]));
        }
        assert_eq!(external.tool_catalog_capabilities().exact_catalog, exact);
        if exact {
            counts.asks.store(0, Ordering::SeqCst);
            let catalog = external.tool_catalog();
            assert!(
                catalog
                    .iter()
                    .any(|entry| entry.tool.name.as_str() == PROBE)
            );
            assert_eq!(
                counts.asks.load(Ordering::SeqCst),
                1,
                "one exact projection reads the source once at depth {depth}"
            );
        }
    }
    let mut agent = stock_agent_with_discovery_and_workgraph(
        stock,
        &format!("supported-{exact}-workgraph-{with_workgraph}-{levels}"),
        AgentBuildConfig {
            llm_client_override: Some(Arc::new(CallThenDone {
                counts: counts.clone(),
                capture: capture.clone(),
            })),
            external_tools: Some(external),
            mob_tool_authority_context: Some(authority),
            ..AgentBuildConfig::new(MODEL)
        },
        true,
        stock.discovery.clone(),
        with_workgraph,
    )
    .await;
    assert_eq!(agent.tool_catalog_view().unwrap().exact_catalog, exact);
    agent
        .run("Call the stock catalogue probe once.".into())
        .await
        .unwrap();
    let offerings = capture.offerings.lock().unwrap();
    let reads = capture.counted_round.load(Ordering::SeqCst);
    let label = format!("supported-{exact}-workgraph-{with_workgraph}-{levels}");
    for (index, offering) in offerings.iter().enumerate() {
        capture_bytes(&format!("{label}-offering-{index}.json"), offering);
    }
    for (index, request) in capture.requests.lock().unwrap().iter().enumerate() {
        capture_bytes(&format!("{label}-request-{index}.json"), request);
    }
    capture_bytes(
        &format!("{label}-counts.json"),
        &serde_json::to_vec(
            &json!({"reads": reads, "dispatches": counts.dispatches.load(Ordering::SeqCst)}),
        )
        .unwrap(),
    );
    assert_eq!(counts.dispatches.load(Ordering::SeqCst), 1);
    assert_eq!(offerings.len(), 2);
    assert_eq!(offerings[0], offerings[1]);
    let defs: Vec<Arc<ToolDef>> = serde_json::from_slice(&offerings[0]).unwrap();
    let offered = names(&defs);
    println!(
        "STOCK_SUPPORTED exact={exact} workgraph={with_workgraph} depth={levels} asks={reads} offered={offered:?}"
    );
    for required in [
        PROBE,
        "spawn_member",
        "member_status",
        "delegate",
        "shell",
        "send_message",
        "meerkat_schedule_create",
        "memory_search",
    ] {
        assert!(offered.contains(required), "native family: {required}");
    }
    assert_eq!(offered.contains("workgraph_list"), with_workgraph);
    if exact && with_workgraph {
        // The real WorkGraph source has two deferred governance tools and
        // advertises that it may need catalogue controls. Exactness exposes
        // that existing behavior; it is not an all-inline workload.
        assert!(
            offered.contains(SEARCH) && offered.contains(LOAD),
            "{offered:?}"
        );
        for name in DEFERRED_WORKGRAPH_TOOLS {
            assert!(!offered.contains(name), "deferred WorkGraph tool: {name}");
        }
    } else {
        // Default nonexact compositions stay inline. The opted-in case here
        // has only inline sources because WorkGraph is disabled.
        assert!(
            !offered.contains(SEARCH) && !offered.contains(LOAD),
            "{offered:?}"
        );
    }
    (reads, offerings[0].clone())
}

#[tokio::test]
async fn explicit_local_profile_has_exact_catalogues_and_additive_factory_call_cost() {
    let default = Stock::new().await;
    let (_, full_default_offering) = session_bound_factory_round(&default, 0, true).await;
    // Pin the supported layout to the pre-C1 raw offering too. The original
    // baseline's fixed helper and this production session-bound helper must
    // produce the same vocabulary before claiming comparable counts.
    compare_baseline("inline-false-false-0.json", &full_default_offering);
    // Finish both default layouts and release this fixed-name mob before the
    // opted-in fixture registers the same supervisor name.
    let (before, default_offering) = session_bound_factory_round(&default, 0, false).await;
    let mut default_actor = default.handle.actor_task_watch();
    default.handle.destroy().await.unwrap();
    assert_eq!(
        default_actor.wait().await,
        meerkat_mob::MobActorTaskWait::Returned,
        "the previous actor releases its supervisor route before reusing the mob name"
    );
    let opted = Stock::from_profile_mode(Some("deferred")).await;
    let (_, full_opted_offering) = session_bound_factory_round(&opted, 0, true).await;
    let full_default: Vec<Arc<ToolDef>> = serde_json::from_slice(&full_default_offering).unwrap();
    let full_opted: Vec<Arc<ToolDef>> = serde_json::from_slice(&full_opted_offering).unwrap();
    for name in DEFERRED_WORKGRAPH_TOOLS {
        assert!(
            names(&full_default).contains(name),
            "baseline WorkGraph tool: {name}"
        );
    }
    let expected_session_tools: Vec<_> = full_default
        .iter()
        .filter(|tool| !DEFERRED_WORKGRAPH_TOOLS.contains(&tool.name.as_str()))
        .collect();
    let actual_session_tools: Vec<_> = full_opted
        .iter()
        .filter(|tool| tool.name.as_str() != SEARCH && tool.name.as_str() != LOAD)
        .collect();
    assert_eq!(
        serde_json::to_vec(&actual_session_tools).unwrap(),
        serde_json::to_vec(&expected_session_tools).unwrap(),
        "all other full-stock definitions keep their order and complete bytes"
    );

    // Measure the same first tool round with genuinely inline-only sources in
    // both modes. Full-stock WorkGraph discovery is checked separately above.
    let mut reads = Vec::new();
    for levels in 0..=6 {
        let (count, offering) = session_bound_factory_round(&opted, levels, false).await;
        assert_eq!(
            offering, default_offering,
            "same inline workload at depth {levels}"
        );
        reads.push(count);
    }
    opted.handle.destroy().await.unwrap();
    assert!(
        reads[0] <= before,
        "exact local catalogue must not increase inline depth-zero reads: {before} -> {reads:?}"
    );
    let first_step = reads[1].saturating_sub(reads[0]);
    assert!(
        reads
            .windows(2)
            .all(|pair| pair[1].saturating_sub(pair[0]) <= first_step),
        "added composition levels must not multiply source reads: {reads:?}"
    );
    capture_bytes(
        "supported-counts.json",
        &serde_json::to_vec(&json!({
            "default_depth_zero": before, "explicit_deferred_depth_zero_through_six": reads,
            "exact_projection_reads_each_depth": 1
        }))
        .unwrap(),
    );
}

const DEFERRED_WORKGRAPH_TOOLS: [&str; 2] =
    ["workgraph_attention_reassign", "workgraph_policy_escalate"];
const SEARCH: &str = "tool_catalog_search";
const LOAD: &str = "tool_catalog_load";
const DEFERRED: &str = "host_stock_weekly_report";
const OTHER_DEFERRED: &str = "host_stock_monthly_report";

struct DeferredHost {
    calls: AtomicUsize,
    pending: bool,
}

#[async_trait]
impl AgentToolDispatcher for DeferredHost {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        [
            (DEFERRED, "Read the weekly stock report."),
            (OTHER_DEFERRED, "Read the monthly stock report."),
        ]
        .into_iter()
        .map(|(name, description)| {
            Arc::new(
                ToolDef::new(name, description, json!({"type":"object","properties":{}}))
                    .with_provenance(meerkat_core::ToolProvenance::new(
                        meerkat_core::ToolSourceKind::Callback,
                        "stock-mob-host",
                    )),
            )
        })
        .collect::<Vec<_>>()
        .into()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.tools()
            .iter()
            .map(|tool| {
                meerkat_core::ToolCatalogEntry::session_deferred(
                    tool.clone(),
                    true,
                    meerkat_core::ToolProvenance::new(
                        meerkat_core::ToolSourceKind::Callback,
                        "stock-mob-host",
                    ),
                )
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: true,
        }
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        if self.pending {
            vec!["stock-pending-source".to_owned()].into()
        } else {
            Arc::from([])
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        assert_eq!(call.name, DEFERRED);
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ToolResult::new(call.id.to_owned(), "host report".to_owned(), false).into())
    }
}

struct ScriptedModel {
    requests: Mutex<Vec<LlmRequest>>,
    calls: Vec<(&'static str, &'static str, serde_json::Value)>,
    boundaries: Vec<(usize, Arc<dyn Fn() + Send + Sync>)>,
}

#[async_trait]
impl LlmClient for ScriptedModel {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        let mut requests = self.requests.lock().unwrap();
        let index = requests.len();
        requests.push(request.clone());
        drop(requests);
        for (boundary, action) in &self.boundaries {
            if *boundary == index {
                action();
            }
        }
        let (event, stop) = match self.calls.get(index) {
            Some((id, name, args)) => (
                LlmEvent::ToolCallComplete {
                    id: (*id).to_owned(),
                    name: (*name).to_owned(),
                    args: args.clone(),
                    meta: None,
                },
                StopReason::ToolUse,
            ),
            None => (
                LlmEvent::TextDelta {
                    delta: "done".to_owned(),
                    meta: None,
                },
                StopReason::EndTurn,
            ),
        };
        Box::pin(futures::stream::iter(vec![
            Ok(event),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    Default::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(stop),
            }),
        ]))
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

fn result_of(request: &LlmRequest, id: &str) -> ToolResult {
    request
        .messages
        .iter()
        .find_map(|message| match message {
            meerkat_core::Message::ToolResults { results, .. } => results
                .iter()
                .find(|result| result.tool_use_id == id)
                .cloned(),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no tool result for {id}"))
}

fn names(tools: &[Arc<ToolDef>]) -> std::collections::BTreeSet<String> {
    tools.iter().map(|tool| tool.name.to_string()).collect()
}

#[tokio::test]
async fn explicit_local_profile_keeps_native_tools_inline_and_loads_the_host_schema() {
    let stock = Stock::from_profile_mode(Some("deferred")).await;
    let (operator, authority) = stock
        .handle
        .session_bound_member_operator_tools_for_test(stock.discovery.clone())
        .unwrap();
    let host = Arc::new(DeferredHost {
        calls: AtomicUsize::new(0),
        pending: false,
    });
    let expected_host = host
        .tools()
        .iter()
        .find(|tool| tool.name.as_str() == DEFERRED)
        .unwrap()
        .clone();
    let model = Arc::new(ScriptedModel {
        requests: Mutex::new(Vec::new()),
        calls: vec![
            ("search", SEARCH, json!({"query":"stock report"})),
            ("load", LOAD, json!({"names":[DEFERRED]})),
            ("host", DEFERRED, json!({})),
        ],
        boundaries: Vec::new(),
    });
    let mut agent = stock_agent(
        &stock,
        "local-discovery",
        AgentBuildConfig {
            external_tools: Some(Arc::new(DynamicToolComposite::new(vec![
                host.clone(),
                operator.clone(),
            ]))),
            llm_client_override: Some(model.clone()),
            mob_tool_authority_context: Some(authority),
            ..AgentBuildConfig::new(MODEL)
        },
    )
    .await;
    assert!(agent.tool_catalog_view().unwrap().exact_catalog);
    agent
        .run("Discover and call the host stock report.".into())
        .await
        .unwrap();
    let requests = model.requests.lock().unwrap().clone();
    let operator_names = names(&operator.tools());
    assert!(!operator_names.is_empty());
    assert_eq!(requests.len(), 4);
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    for (index, request) in requests.iter().enumerate() {
        let offered = names(&request.tools);
        assert!(operator_names.is_subset(&offered));
        for native in [
            "delegate",
            "fork_off",
            "council",
            "shell",
            "send_message",
            "memory_search",
        ] {
            assert!(offered.contains(native), "native {native}, request {index}");
        }
        assert!(offered.contains(SEARCH) && offered.contains(LOAD));
        assert_eq!(offered.contains(DEFERRED), index >= 2);
        assert!(!offered.contains(OTHER_DEFERRED));
        if index >= 2 {
            let actual = request
                .tools
                .iter()
                .find(|tool| tool.name.as_str() == DEFERRED)
                .unwrap();
            assert_eq!(
                serde_json::to_vec(actual).unwrap(),
                serde_json::to_vec(&expected_host).unwrap()
            );
        }
    }
    let search = json_result(&requests[3], "search");
    assert_eq!(search["catalog_exact"], true);
    assert_eq!(search["total_matches"], 2);
    assert!(
        search["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["visibility_status"] == "deferred")
    );
    assert_eq!(
        json_result(&requests[3], "load")["accepted_names"],
        json!([DEFERRED])
    );
    assert_eq!(
        result_of(&requests[3], "host").text_content(),
        "host report"
    );
    stock.handle.destroy().await.unwrap();
}

fn json_result(request: &LlmRequest, id: &str) -> serde_json::Value {
    let result = result_of(request, id);
    assert!(!result.is_error, "{id}: {}", result.text_content());
    serde_json::from_str(&result.text_content()).unwrap()
}

/// A direct factory control for a post-composition build rewrite. The local
/// operator is real and captures the profile before the factory receives the
/// final Inline choice; this does not exercise Meta's SessionHook routing.
#[tokio::test]
async fn final_inline_overrides_a_precomposed_exact_local_operator() {
    for mob in [false, true] {
        let mut baseline = None;
        for (profile_mode, discovery) in [
            (None, meerkat_core::ToolDiscovery::default()),
            (
                Some("deferred"),
                meerkat_core::ToolDiscovery::with_mode(Some(
                    meerkat_core::ToolDiscoveryMode::Inline,
                )),
            ),
        ] {
            let stock = Stock::from_profile_mode(profile_mode).await;
            let (operator, authority) = stock
                .handle
                .session_bound_member_operator_tools_for_test(stock.discovery.clone())
                .unwrap();
            let operator_exact = stock.discovery.asks_for_deferral();
            assert_eq!(
                operator.tool_catalog_capabilities().exact_catalog,
                operator_exact
            );
            let host = Arc::new(DeferredHost {
                calls: AtomicUsize::new(0),
                pending: false,
            });
            let model = Arc::new(ScriptedModel {
                requests: Mutex::new(Vec::new()),
                calls: vec![("host", DEFERRED, json!({}))],
                boundaries: Vec::new(),
            });
            let mut agent = stock_agent_with_discovery(
                &stock,
                if mob {
                    "final-inline-visible-operator"
                } else {
                    "final-inline-hidden-operator"
                },
                AgentBuildConfig {
                    external_tools: Some(Arc::new(DynamicToolComposite::new(vec![
                        host.clone(),
                        operator.clone(),
                    ]))),
                    llm_client_override: Some(model.clone()),
                    mob_tool_authority_context: Some(authority),
                    ..AgentBuildConfig::new(MODEL)
                },
                mob,
                discovery,
            )
            .await;
            let operator_tools = operator.tools();
            if mob {
                // This variant proves the visible operator's full schemas stay
                // inline. AgentMob can also make the composition nonexact, so
                // this variant alone does not isolate the final Inline layer.
                assert!(!operator_tools.is_empty());
            } else {
                // Disabling the mob family hides the session-bound operator
                // without changing its declaration. The opted composition stays
                // exact without an AgentMob leaf; the final Inline choice keeps
                // every eligible host tool inline and mounts no controls.
                assert!(operator_tools.is_empty());
            }
            assert_eq!(
                operator.tool_catalog_capabilities().exact_catalog,
                operator_exact
            );
            assert_eq!(
                agent.tool_catalog_view().unwrap().exact_catalog,
                operator_exact && !mob,
                "the final Inline choice preserves the composed sources' exactness"
            );
            agent
                .run("Call the inline stock report.".into())
                .await
                .unwrap();
            assert_eq!(host.calls.load(Ordering::SeqCst), 1);
            let requests = model.requests.lock().unwrap().clone();
            assert_eq!(requests.len(), 2);
            let mut offerings = Vec::new();
            for request in requests {
                let offered = names(&request.tools);
                assert!(offered.contains(DEFERRED) && offered.contains(OTHER_DEFERRED));
                assert!(!offered.contains(SEARCH) && !offered.contains(LOAD));
                for expected in operator_tools.iter() {
                    let actual = request
                        .tools
                        .iter()
                        .find(|tool| tool.name == expected.name)
                        .unwrap_or_else(|| {
                            panic!("visible operator schema missing: {}", expected.name)
                        });
                    assert_eq!(
                        serde_json::to_vec(actual).unwrap(),
                        serde_json::to_vec(expected).unwrap(),
                        "the full visible operator schema stays inline in every request"
                    );
                }
                offerings.push(serde_json::to_vec(&request.tools).unwrap());
            }
            assert_eq!(offerings[0], offerings[1]);
            if let Some(previous) = &baseline {
                assert_eq!(
                    &offerings, previous,
                    "final Inline preserves the default request bytes"
                );
            } else {
                baseline = Some(offerings);
            }
            stock.handle.destroy().await.unwrap();
        }
    }
}

#[tokio::test]
async fn live_operator_rebinding_preserves_loaded_host_discovery() {
    let stock = Stock::from_profile_mode(Some("deferred")).await;
    let (operator, authority) = stock
        .handle
        .session_bound_member_operator_tools_for_test(stock.discovery.clone())
        .unwrap();
    let rebound_authority = Arc::new(std::sync::RwLock::new(authority.clone()));
    let host = Arc::new(DeferredHost {
        calls: AtomicUsize::new(0),
        pending: false,
    });
    let external: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite::new(vec![
        host.clone(),
        operator.clone(),
    ]));
    let mut boundaries: Vec<(usize, Arc<dyn Fn() + Send + Sync>)> = Vec::new();
    for index in 0..7 {
        let operator = operator.clone();
        boundaries.push((
            index,
            Arc::new(move || {
                assert!(
                    operator.tool_catalog_capabilities().exact_catalog,
                    "boundary {index}"
                );
                let catalogued: std::collections::BTreeSet<_> = operator
                    .tool_catalog()
                    .iter()
                    .map(|entry| entry.tool.name.to_string())
                    .collect();
                assert_eq!(names(&operator.tools()), catalogued, "boundary {index}");
            }),
        ));
    }
    let removed = operator.clone();
    boundaries.push((
        1,
        Arc::new(move || removed.bind_session_mob_tool_authority(None)),
    ));
    let restored = operator.clone();
    boundaries.push((
        4,
        Arc::new(move || restored.bind_session_mob_tool_authority(Some(rebound_authority.clone()))),
    ));
    let model = Arc::new(ScriptedModel {
        requests: Mutex::new(Vec::new()),
        calls: vec![
            ("initial-search", SEARCH, json!({"query":"stock report"})),
            ("load", LOAD, json!({"names":[DEFERRED]})),
            ("removed-search", SEARCH, json!({"query":"stock report"})),
            (
                "absent-operator",
                "member_status",
                json!({"member_id":"nobody"}),
            ),
            ("restored-search", SEARCH, json!({"query":"stock report"})),
            ("host", DEFERRED, json!({})),
        ],
        boundaries,
    });
    let mut agent = stock_agent(
        &stock,
        "live-operator",
        AgentBuildConfig {
            external_tools: Some(external),
            llm_client_override: Some(model.clone()),
            mob_tool_authority_context: Some(authority),
            ..AgentBuildConfig::new(MODEL)
        },
    )
    .await;
    assert!(agent.tool_catalog_view().unwrap().exact_catalog);
    agent
        .run("Discover the host report while operator authority changes.".into())
        .await
        .unwrap();
    assert!(agent.tool_catalog_view().unwrap().exact_catalog);
    let requests = model.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 7);
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    let operator_names = names(&operator.tools());
    assert!(!operator_names.is_empty());
    for (index, request) in requests.iter().enumerate() {
        let offered = names(&request.tools);
        for name in &operator_names {
            assert_eq!(
                offered.contains(name),
                !(2..=4).contains(&index),
                "{name}, request {index}"
            );
        }
        assert!(offered.contains(SEARCH) && offered.contains(LOAD));
        assert!(
            offered.contains("delegate"),
            "separate AgentMob surface stays available"
        );
        assert_eq!(offered.contains(DEFERRED), index >= 2);
        assert!(!offered.contains(OTHER_DEFERRED));
    }
    assert_eq!(
        json_result(&requests[6], "removed-search"),
        json_result(&requests[6], "restored-search")
    );
    assert_eq!(
        json_result(&requests[6], "removed-search")["catalog_exact"],
        true
    );
    assert_eq!(
        json_result(&requests[6], "removed-search")["total_matches"],
        2
    );
    let refused = result_of(&requests[6], "absent-operator");
    assert!(refused.is_error);
    assert!(
        refused
            .text_content()
            .contains("Tool not found: member_status"),
        "{}",
        refused.text_content()
    );
    assert_eq!(
        result_of(&requests[6], "host").text_content(),
        "host report"
    );
    stock.handle.destroy().await.unwrap();
}

/// Durable declarations are saved as data. Ephemeral binding fingerprints are
/// compared in process, never serialized as if they were durable authority.
fn parity_debug_hash(value: &impl std::fmt::Debug) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{value:?}").hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn leaf_snapshot(leaf: &dyn AgentToolDispatcher) -> serde_json::Value {
    let capabilities = leaf.tool_catalog_capabilities();
    let entries: Vec<_> = leaf.tool_catalog().iter().map(|entry| {
        let name = entry.tool.name.as_str();
        assert_eq!(
            leaf.execution_binding_fingerprint(name).unwrap(),
            meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
                .with_live_authority(0, leaf.execution_binding_epoch(name)),
            "the stock leaf advertises its declared binding for {name}",
        );
        json!({
            "tool": entry.tool,
            "plane": format!("{:?}", entry.plane),
            "callability": entry.callability,
            "eligibility": format!("{:?}", entry.deferred_eligibility),
            "execution_contract": format!("{:?}", entry.execution),
            "declaration_digest": meerkat_core::ToolBindingDigest::of_catalog_entry(entry).to_string(),
            "binding_epoch": leaf.execution_binding_epoch(name),
            "binding_fingerprint_debug": format!("{:?}", leaf.execution_binding_fingerprint(name).unwrap()),
            "entry_debug_hash": parity_debug_hash(entry),
            "tool_debug_hash": parity_debug_hash(&entry.tool),
            "mutation_class": format!("{:?}", leaf.tool_mutation_class(name)),
            "effect_kind": format!("{:?}", leaf.live_bridge_effect_kind(name)),
            "review_entry_support": format!("{:?}", leaf.review_entry_support(name)),
        })
    }).collect();
    json!({
        "exact_catalog": capabilities.exact_catalog,
        "may_require_catalog_control_plane": capabilities.may_require_catalog_control_plane,
        "tools": leaf.tools(),
        "catalogue": entries,
        "pending_sources": leaf.pending_catalog_sources(),
    })
}

#[tokio::test]
async fn each_default_leaf_preserves_inline_order_and_suppresses_pending_discovery() {
    let stock = Stock::new().await;
    for (name, leaf) in stock.leaves().await {
        let snapshot_before = leaf_snapshot(leaf.as_ref());
        println!(
            "STOCK_DEFAULT {name} full snapshot {}",
            parity_debug_hash(&snapshot_before)
        );
        compare_baseline(
            &format!("default-leaf-{name}.json"),
            &serde_json::to_vec(&snapshot_before).unwrap(),
        );
        let counts = Arc::new(Counts::default());
        let capture = Arc::new(ModelCapture::default());
        let mut agent = stock_agent_with_mob(
            &stock,
            name,
            AgentBuildConfig {
                external_tools: Some(Arc::new(DynamicToolComposite::new(vec![
                    Arc::new(CountedSource(counts.clone())),
                    Arc::new(DeferredHost {
                        calls: AtomicUsize::new(0),
                        pending: true,
                    }),
                    leaf,
                ]))),
                llm_client_override: Some(Arc::new(CallThenDone {
                    counts: counts.clone(),
                    capture: capture.clone(),
                })),
                ..AgentBuildConfig::new(MODEL)
            },
            false,
        )
        .await;
        assert!(
            !agent.tool_catalog_view().unwrap().exact_catalog,
            "default {name}"
        );
        agent
            .run("Call the inline probe while a source is pending.".into())
            .await
            .unwrap();
        assert_eq!(counts.dispatches.load(Ordering::SeqCst), 1);
        let offerings = capture.offerings.lock().unwrap();
        assert_eq!(offerings.len(), 2);
        assert_eq!(
            offerings[0], offerings[1],
            "{name}: request definition bytes and order stay stable"
        );
        compare_baseline(&format!("default-leaf-request-{name}.json"), &offerings[0]);
        let offered: Vec<Arc<ToolDef>> = serde_json::from_slice(&offerings[0]).unwrap();
        for original in snapshot_before["tools"].as_array().unwrap() {
            let expected: ToolDef = serde_json::from_value(original.clone()).unwrap();
            let actual = offered
                .iter()
                .find(|tool| tool.name == expected.name)
                .unwrap();
            assert_eq!(
                serde_json::to_vec(actual).unwrap(),
                serde_json::to_vec(&expected).unwrap(),
                "{name}: real factory lifecycle binding preserves each leaf definition"
            );
        }
        let offered = names(&offered);
        assert!(
            offered.contains(DEFERRED) && offered.contains(OTHER_DEFERRED),
            "{name}: default sends every host definition"
        );
        assert!(
            !offered.contains(SEARCH) && !offered.contains(LOAD),
            "{name}: default gains no controls"
        );
        for bytes in capture.requests.lock().unwrap().iter() {
            let request: LlmRequest = serde_json::from_slice(bytes).unwrap();
            let messages = serde_json::to_string(&request.messages).unwrap();
            assert!(
                !messages.contains("stock-pending-source"),
                "{name}: no pending source in request text"
            );
            assert!(
                !messages.contains("Deferred catalog changed at turn boundary:"),
                "{name}: no deferred notice in request text"
            );
            for message in request.messages {
                if let meerkat_core::Message::SystemNotice(notice) = message {
                    let serialized = serde_json::to_string(&notice).unwrap();
                    assert!(
                        !serialized.contains("stock-pending-source"),
                        "{name}: no pending-source notice: {serialized}"
                    );
                    for block in &notice.blocks {
                        if let meerkat_core::types::SystemNoticeBlock::ToolConfig { payload } =
                            block
                        {
                            assert!(
                                payload.deferred_catalog_delta.is_none(),
                                "{name}: no typed deferred notice: {serialized}"
                            );
                        }
                    }
                }
            }
        }
        if let Some(path) = std::env::var_os("MEERKAT_STOCK_CATALOGUE_CAPTURE") {
            let path = std::path::PathBuf::from(path);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(
                path.join(format!("default-leaf-request-{name}.json")),
                &offerings[0],
            )
            .unwrap();
            std::fs::write(
                path.join(format!("default-leaf-{name}.json")),
                serde_json::to_vec(&snapshot_before).unwrap(),
            )
            .unwrap();
            for (index, request) in capture.requests.lock().unwrap().iter().enumerate() {
                std::fs::write(
                    path.join(format!("default-leaf-request-{name}-{index}.json")),
                    request,
                )
                .unwrap();
            }
        }
    }
    stock.handle.destroy().await.unwrap();
}
