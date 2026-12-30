// Tests committed source tool ceilings through attached remote-host forks.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "support/mod.rs"]
pub(crate) mod support;

use async_trait::async_trait;
use futures::stream;
use meerkat::{AgentFactory, Config};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::types::{HandlingMode, StopReason, ToolCallView};
use meerkat_core::{
    AgentToolDispatcher, Message, Provider, Session, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolDef, ToolProvenance, ToolResult, ToolSourceKind, Usage,
};
use meerkat_mob::forked_participant::{
    ForkedParticipantAttachmentId, ForkedParticipantOperationScope, ForkedParticipantOwnerRoute,
    ForkedParticipantRequestId, ForkedParticipantReusePolicy,
};
use meerkat_mob::store::{ForkedParticipantStore, SqliteMobStores};
use meerkat_mob::{AgentIdentity, MobControlPrincipal, MobRuntimeMode, SpawnMemberSpec};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use support::{
    ControllingMob, HostFixtureOptions, REAL_COMMS_TEST_LOCK, create_controlling_mob,
    spawn_host_daemon_fixture,
};

pub(crate) const HIDDEN: &str = "private_host_ceiling_probe";
const OTHER: &str = "private_host_other_probe";
pub(crate) struct HostTools {
    tools: Arc<[Arc<ToolDef>]>,
    pub(crate) effects: AtomicUsize,
}
impl HostTools {
    pub(crate) fn new() -> Self {
        let tools = [HIDDEN, OTHER, "private_host_third_probe"]
            .into_iter()
            .map(|name| {
                Arc::new(
                    ToolDef::new(
                        name,
                        "A deterministic host callback",
                        json!({"type":"object","properties":{}}),
                    )
                    .with_provenance(ToolProvenance {
                        kind: ToolSourceKind::Callback,
                        source_id: "private-host-ceiling".into(),
                        artifact: None,
                    }),
                )
            })
            .collect::<Vec<_>>()
            .into();
        Self {
            tools,
            effects: AtomicUsize::new(0),
        }
    }
}
#[async_trait]
impl AgentToolDispatcher for HostTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tools.clone()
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
                ToolCatalogEntry::session_deferred(
                    tool.clone(),
                    true,
                    ToolProvenance {
                        kind: ToolSourceKind::Callback,
                        source_id: "private-host-ceiling".into(),
                        artifact: None,
                    },
                )
            })
            .collect::<Vec<_>>()
            .into()
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        assert_eq!(call.name, HIDDEN);
        self.effects.fetch_add(1, Ordering::SeqCst);
        Ok(ToolResult::new(call.id.to_string(), "host callback executed".into(), false).into())
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Step {
    Call,
    Load,
    End,
}
pub(crate) struct Request {
    pub(crate) tools: Vec<String>,
    pub(crate) messages: Vec<Message>,
}
pub(crate) struct Script {
    pub(crate) steps: Vec<Step>,
    pub(crate) requests: Mutex<Vec<Request>>,
}
#[async_trait]
impl LlmClient for Script {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        let index = {
            let mut rows = self.requests.lock().unwrap();
            let index = rows.len();
            rows.push(Request {
                tools: request.tools.iter().map(|t| t.name.to_string()).collect(),
                messages: request.messages.clone(),
            });
            index
        };
        let step = *self
            .steps
            .get(index)
            .expect("script accounts for every request");
        let mut events = Vec::new();
        let stop = match step {
            Step::Call | Step::Load => {
                let (name, args) = match step {
                    Step::Call => (HIDDEN, json!({})),
                    _ => ("tool_catalog_load", json!({"names":[HIDDEN]})),
                };
                events.push(Ok(LlmEvent::ToolCallComplete {
                    id: format!("host-probe-{index}"),
                    name: name.into(),
                    args,
                    meta: None,
                }));
                StopReason::ToolUse
            }
            Step::End => {
                events.push(Ok(LlmEvent::TextDelta {
                    delta: "completed".into(),
                    meta: None,
                }));
                StopReason::EndTurn
            }
        };
        events.push(Ok(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                Provider::Anthropic,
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
        Provider::Anthropic
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}
struct Empty;
#[async_trait]
impl AgentToolDispatcher for Empty {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::from([])
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}
struct Capture(Arc<Mutex<Option<meerkat_core::service::MobToolSnapshotContext>>>);
#[async_trait]
impl meerkat_core::service::MobToolsFactory for Capture {
    async fn build_mob_tools(
        &self,
        args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        *self.0.lock().unwrap() = Some(args.snapshot_context);
        Ok(Arc::new(Empty))
    }
}
pub(crate) async fn witnessed_ceiling(
    host: Arc<HostTools>,
) -> meerkat_core::InheritedToolVisibilityAuthority {
    let captured = Arc::new(Mutex::new(None));
    let capture = Arc::new(Capture(captured.clone()));
    let dir = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(dir.path())
        .builtins(false)
        .mob(true)
        .mob_tools_factory(capture.clone());
    let mut build = meerkat::AgentBuildConfig::new("claude-haiku-4-5-20251001");
    build.provider = Some(Provider::Anthropic);
    build.llm_client_override = Some(Arc::new(Script {
        steps: vec![],
        requests: Mutex::new(vec![]),
    }));
    build.override_mob = meerkat_core::ToolCategoryOverride::Enable;
    build.mob_tool_authority_context = Some(
        meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority().unwrap(),
    );
    build.mob_tools = Some(capture);
    build.tool_dispatcher_override = Some(host);
    let _parent = factory
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    let meerkat_core::service::MobToolSnapshotContext::ParentOwned(authority) =
        captured.lock().unwrap().take().unwrap()
    else {
        panic!("real factory must mint parent-owned composition");
    };
    authority
        .authorize_inherited_tool_visibility(meerkat_core::tool_scope::ToolFilter::Deny(
            [HIDDEN.to_string()].into_iter().collect(),
        ))
        .unwrap()
}
pub(crate) fn bound(session: &Session) -> Option<Value> {
    session.try_tool_visibility_state().unwrap().map(|state| {
        json!({
        "filter": state.inherited_base_filter, "witnesses": state.filter_witnesses })
    })
}
pub(crate) fn results(request: &Request, index: usize) -> Vec<ToolResult> {
    let id = format!("host-probe-{index}");
    request
        .messages
        .iter()
        .filter_map(|m| match m {
            Message::ToolResults { results, .. } => Some(results),
            _ => None,
        })
        .flatten()
        .filter(|r| r.tool_use_id == id)
        .cloned()
        .collect()
}
pub(crate) fn assert_load_refused(results: &[ToolResult]) {
    assert_eq!(results.len(), 1);
    let reply: Value = serde_json::from_str(&results[0].text_content()).unwrap();
    let rows: Vec<meerkat_core::tool_catalog::ToolCatalogLoadResolution> =
        serde_json::from_value(reply["resolutions"].clone()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, HIDDEN);
    assert!(!rows[0].accepted);
    assert!(!rows[0].accepted_noop);
    assert!(rows[0].rejected_reason.is_some());
    assert_eq!(reply["accepted_names"], json!([]));
}
async fn turn(controlling: &ControllingMob, member: &str) {
    let member = controlling
        .handle
        .member(&AgentIdentity::from(member))
        .await
        .unwrap();
    let spec = meerkat_mob::BoundedResultSpec::new("host-ceiling-control", 1024).unwrap();
    let turn = member
        .start_turn_bounded(
            "Run the scripted callback probe",
            HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
            spec.clone(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(30), turn.wait_bounded(spec))
        .await
        .expect("bounded tracked turn")
        .unwrap();
}
async fn host_control(bound_source: bool) {
    let _lock = REAL_COMMS_TEST_LOCK.lock().await;
    let controlling = create_controlling_mob("private-host-bound").await;
    let tools = Arc::new(HostTools::new());
    let authority = witnessed_ceiling(tools.clone()).await;
    let expected = json!({"filter": authority.filter(), "witnesses": authority.witnesses()});
    let client = Arc::new(Script {
        steps: vec![
            Step::Load,
            Step::Call,
            Step::End,
            Step::Call,
            Step::Load,
            Step::Call,
            Step::End,
        ],
        requests: Mutex::new(vec![]),
    });
    let capdir = tempfile::tempdir().unwrap();
    let stores = SqliteMobStores::open(capdir.path().join("capabilities.sqlite")).unwrap();
    let capstore: Arc<dyn ForkedParticipantStore> = Arc::new(stores.forked_participant_store());
    let realm = meerkat_core::mob_realm_id(controlling.mob_id.as_str()).unwrap();
    let mut opts = HostFixtureOptions::named("private-host-ceiling-owner")
        .with_member_build()
        .with_forked_participant_substrate(capstore, realm);
    opts.record_member_creates = true;
    opts.member_llm_client = Some(client.clone());
    let fixture = spawn_host_daemon_fixture(opts).await.unwrap();
    let build_seen = Arc::new(Mutex::new(Vec::new()));
    let capture = build_seen.clone();
    let host_tools = tools.clone();
    fixture
        .failing_create
        .as_ref()
        .unwrap()
        .set_build_customizer(Arc::new(move |build| {
            let binding = build
                .mob_member_binding
                .as_ref()
                .expect("actual member build identity");
            let is_source = binding.member == "source";
            capture.lock().unwrap().push(json!({"member":binding.member,
            "resume":build.resume_session.as_ref().map(|s| s.id().to_string()),
            "incoming_bound":build.resume_session.as_ref().and_then(bound)}));
            // The host supplies ordinary tools to all builds; only the fresh source
            // receives the opaque parent-factory handoff. The child is NEVER patched.
            assert!(
                build.external_tools.is_none(),
                "fixture does not replace an existing tool surface"
            );
            build.external_tools = Some(host_tools.clone());
            if is_source
                && build.session_build_intent() == meerkat_core::SessionBuildIntent::Mint
                && bound_source
            {
                assert!(build.initial_tool_visibility_state.is_none());
                build.initial_tool_visibility_state = Some(authority.clone());
            } else {
                assert!(
                    build.initial_tool_visibility_state.is_none(),
                    "no synthetic child regrant"
                );
            }
        }));
    let host = controlling.bind_fixture(&fixture).await;
    controlling
        .handle
        .spawn_spec(
            support::placed_spawn_spec("quiet-worker", "source", &host.host_id)
                .with_runtime_mode(MobRuntimeMode::TurnDriven),
        )
        .await
        .unwrap();
    turn(&controlling, "source").await;
    let service = fixture.member_session_service();
    let row = fixture
        .host_binding_record(controlling.mob_id.as_str())
        .await
        .materialized["source"]
        .clone();
    let source_id = meerkat_core::SessionId::parse(&row.session_id).unwrap();
    let source = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let source_bound = bound(&source);
    let source_effects = tools.effects.load(Ordering::SeqCst);
    assert_eq!(
        source_effects,
        usize::from(!bound_source),
        "source is exercised before fork"
    );
    if bound_source {
        assert_eq!(source_bound, Some(expected.clone()));
    }
    let capability = controlling
        .handle
        .create_forked_participant(
            MobControlPrincipal::Owner,
            AgentIdentity::from("source"),
            ForkedParticipantRequestId::new("private-host-ceiling").unwrap(),
            None,
            ForkedParticipantOperationScope::InvokeAndObserve,
            ForkedParticipantReusePolicy::OneShot,
            Duration::from_mins(2),
        )
        .await
        .unwrap();
    assert!(
        matches!(capability.owner_route(), ForkedParticipantOwnerRoute::Host { host_id, .. }
        if host_id.as_str() == host.host_id)
    );
    let child_id = capability.fork_session_id().clone();
    let before = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    let before_bound = bound(&before);
    let seated = controlling
        .handle
        .spawn_attached_forked_participant(
            MobControlPrincipal::Owner,
            &capability,
            ForkedParticipantAttachmentId::new("private-host-ceiling-seat").unwrap(),
            SpawnMemberSpec::new("quiet-worker", "branch")
                .with_runtime_mode(MobRuntimeMode::TurnDriven),
        )
        .await
        .unwrap();
    assert_eq!(seated.lease.host_id().unwrap().as_str(), host.host_id);
    let restored = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    let restored_bound = bound(&restored);
    turn(&controlling, "branch").await;
    let after = service
        .load_persisted_session(&child_id)
        .await
        .unwrap()
        .unwrap();
    let after_bound = bound(&after);
    let source_after = service
        .load_persisted_session(&source_id)
        .await
        .unwrap()
        .unwrap();
    let effects = tools.effects.load(Ordering::SeqCst) - source_effects;
    let observed_builds = build_seen.lock().unwrap().clone();
    controlling.handle.shutdown().await.unwrap();
    fixture.shutdown().await;
    let requests = client.requests.lock().unwrap();
    assert_eq!(
        requests.len(),
        7,
        "source and child each execute their exact script"
    );
    let first_call = results(&requests[4], 3);
    let load = results(&requests[5], 4);
    let last_call = results(&requests[6], 5);
    println!(
        "HOST_CEILING_RECEIPT {}",
        json!({"bound_source":bound_source,
        "source_id":source_id, "child_id":child_id, "owner_host":host.host_id,
        "source_bound":source_bound,"prebuild_child_bound":before_bound,
        "restored_child_bound":restored_bound,"after_turn_child_bound":after_bound,
        "builds":observed_builds,"source_effects":source_effects,"child_effects":effects,
        "source_tools":requests[..3].iter().map(|r| &r.tools).collect::<Vec<_>>(),
        "child_tools":requests[3..].iter().map(|r| &r.tools).collect::<Vec<_>>(),
        "child_direct_before_load":first_call,"child_load":load,"child_direct_after_load":last_call})
    );
    assert_eq!(
        bound(&source_after),
        source_bound,
        "fork does not alter source bound"
    );
    assert_eq!(first_call.len(), 1);
    assert_eq!(last_call.len(), 1);
    assert!(
        first_call[0].is_error,
        "deferred child tool is initially inaccessible"
    );
    if bound_source {
        assert_eq!(
            before_bound,
            Some(expected.clone()),
            "fork commit must already carry source ceiling before build"
        );
        assert_eq!(
            restored_bound,
            Some(expected.clone()),
            "real owner must restore bound and witnesses"
        );
        assert_eq!(
            after_bound,
            Some(expected),
            "real owner must retain bound and witnesses"
        );
        for row in &requests[..] {
            assert!(!row.tools.iter().any(|n| n == HIDDEN));
        }
        assert!(last_call[0].is_error);
        assert_load_refused(&load);
        for result in [&first_call[0], &last_call[0]] {
            assert!(
                result.text_content().contains("access_denied"),
                "typed refusal: {result:?}"
            );
        }
        assert_eq!(effects, 0, "child cannot execute hidden host callback");
    } else {
        assert!(
            !last_call[0].is_error,
            "unbound child loads and executes same host callback"
        );
        assert_eq!(effects, 1);
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_host_attached_fork_keeps_inherited_ceiling() {
    host_control(true).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_host_unbound_attached_fork_can_load_host_callback() {
    host_control(false).await;
}
