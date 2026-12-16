//! A scripted agent asks for one read from a real stdio MCP server, either
//! already connected or started on demand after Core issues the grant.
#![cfg(all(unix, feature = "mcp-host"))]

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory, DynAgent};
use meerkat_connect::{
    embedded::{Id, McpRead, McpReadRequests, ServiceAccess},
    on_demand::OnDemandRead,
};
use meerkat_core::{
    AgentError, AgentLlmClient, AssistantBlock, Config, DynamicToolComposite, LlmStreamResult,
    McpServerConfig, Message, PrincipalKind, PrincipalRef, Provider, RuntimeBuildMode, SessionId,
    StopReason, ToolCallView, ToolCategoryOverride, ToolDef, ToolDiscovery, ToolDiscoveryMode,
    ToolDispatchContext, ToolMutationClass, TrustDomainId, TurnUsage, Usage,
    approval::{
        ApprovalAssurance, ApprovalConsentDeliveryState,
        consent::{
            AuthenticatedApprover, ConsentEligibility, ConsentEligibilityAnswer, ConsentIneligible,
        },
        decision::{
            AttestedDecision, DecisionIngress, DecisionPhase, DecisionPrincipalKey,
            DecisionReference, InMemoryDecisionStore, PresentationAudience, PresentationRecord,
            StoredDecision,
        },
    },
    lifecycle::{RuntimeExecutionKind, run_primitive::ProviderParamsOverride},
    mcp_config::McpAccountDeclaration,
    tool_grant::{GrantGatedTools, ToolGrantId, ToolGrantSubject, ToolGrantTarget},
    types::{ToolCall, ToolName},
};
use meerkat_mcp::{
    McpCallContext, McpCallContextError, McpCallContextProvider, McpCallTarget, McpRouter,
    McpRouterAdapter, McpStdioLaunchProfile,
};
use meerkat_runtime::{
    MeerkatMachine,
    decision::{
        DecisionApproverCurrentness, DecisionExecutor, DecisionExecutorLoop, DurableDecisionService,
    },
    tool_grant::{
        ToolGrantRequestHost, ToolGrantRequestNotice, ToolGrantRequestNotices,
        ToolGrantRequestPolicy, ToolGrantRevocation, ToolGrantSubjectObserver,
        ToolGrantSubjectPresence,
    },
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const SERVER: &str = "tickets";
const TODAY: &str = "tickets_today";
const OTHER: &str = "tickets_tomorrow";
const REQUEST: &str = "request_connected_read";
const MODEL: &str = "claude-sonnet-4-5";

fn launch_read() -> McpRead {
    McpRead {
        access: ServiceAccess {
            operation: Id::new("tickets.read").unwrap(),
            resource: Id::new("launch").unwrap(),
        },
        purpose: Id::new("launch-brief").unwrap(),
        server: Id::new(SERVER).unwrap(),
        tool: TODAY.into(),
        duration: Duration::from_secs(600),
    }
}

// Count process starts separately from calls. A server launched before
// approval would otherwise leave no trace until the first tools/call.
const PEER: &str = r#"
import json, sys
calls, starts, mode = sys.argv[1:]
with open(starts, 'a') as log:
    print('started', file=log)
if mode == 'wait':
    import time
    time.sleep(30)
names = ('tomorrow',) if mode == 'missing' else ('today', 'tomorrow')
schema = {'type': 'object', 'properties': {}, 'additionalProperties': False}
if mode == 'changed':
    schema['properties']['queue'] = {'type': 'string'}
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    method = request['method']
    if method == 'initialize':
        result = {'protocolVersion': request['params']['protocolVersion'], 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'tickets', 'version': '1'}}
    elif method == 'tools/list':
        result = {'tools': [{'name': name, 'description': 'Read launch tickets', 'inputSchema': schema} for name in names]}
    elif method == 'tools/call':
        name = request['params']['name']
        with open(calls, 'a') as log:
            print(name, file=log)
        result = {'content': [{'type': 'text', 'text': '3 tickets' if name == 'today' else '4 tickets'}], 'isError': False}
    elif method == 'ping':
        result = {}
    else:
        raise AssertionError(method)
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

// Only the host classifies reads. These names are the server's raw operations.
struct LaunchReads;

#[async_trait]
impl McpCallContextProvider for LaunchReads {
    fn tool_mutation_class(&self, config: &McpServerConfig, operation: &str) -> ToolMutationClass {
        if config.name == SERVER && matches!(operation, "today" | "tomorrow") {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    async fn prepare(
        &self,
        target: McpCallTarget<'_>,
        _: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Option<McpCallContext>, McpCallContextError> {
        if self.tool_mutation_class(target.config, target.raw_operation)
            != ToolMutationClass::ReadOnly
        {
            return Err(McpCallContextError::Denied);
        }
        Ok(None)
    }
}

fn peer_config(dir: &std::path::Path, mode: &str) -> McpServerConfig {
    let python =
        std::env::var("CONNECT_FIXTURE_PYTHON").unwrap_or_else(|_| "/usr/bin/python3".into());
    assert!(std::path::Path::new(&python).is_absolute());
    let mut config = McpServerConfig::stdio(
        SERVER,
        python,
        vec![
            "-I".into(),
            "-c".into(),
            PEER.into(),
            dir.join("calls").to_str().unwrap().into(),
            dir.join("starts").to_str().unwrap().into(),
            mode.into(),
        ],
        Default::default(),
    );
    config.tool_names = [
        ("today".into(), TODAY.into()),
        ("tomorrow".into(), OTHER.into()),
    ]
    .into();
    config.account = Some(McpAccountDeclaration::NoAccount);
    config
}

async fn mount(
    bindings: &meerkat_core::SessionRuntimeBindings,
    config: McpServerConfig,
    scenario: Scenario,
) -> Arc<McpRouterAdapter> {
    let mut router = McpRouter::new_with_surface_handle_and_stdio_profile(
        bindings.external_tool_surface().clone(),
        McpStdioLaunchProfile::trusted_host(),
    )
    .with_call_context_provider(Arc::new(LaunchReads));
    router.add_server(config).await.unwrap();
    // Include the initial connection in the reviewed baseline. A later
    // router update must invalidate the mapping until the host reviews it.
    if scenario != Scenario::Stale {
        let _initial = router.take_external_updates();
    }
    Arc::new(McpRouterAdapter::new(router))
}

fn principal(kind: PrincipalKind, name: &str) -> PrincipalRef {
    PrincipalRef::in_domain(kind, name, TrustDomainId::new("example.org").unwrap()).unwrap()
}

struct Host(SessionId);

impl ConsentEligibility for Host {
    fn check_current(&self) -> Result<(), ConsentIneligible> {
        Ok(())
    }
}

impl DecisionApproverCurrentness for Host {
    fn approver_answer(&self, _: &StoredDecision) -> ConsentEligibilityAnswer {
        ConsentEligibilityAnswer::Eligible(Arc::new(Host(self.0.clone())))
    }
}

#[async_trait]
impl ToolGrantSubjectObserver for Host {
    async fn presence(&self, subject: &ToolGrantSubject) -> ToolGrantSubjectPresence {
        assert_eq!(subject, &ToolGrantSubject::session(self.0.clone()));
        ToolGrantSubjectPresence::Held {
            current_run: None,
            life: None,
        }
    }
}

#[async_trait]
impl ToolGrantRequestNotices for Host {
    async fn deliver(
        &self,
        notice: &ToolGrantRequestNotice,
    ) -> Option<ApprovalConsentDeliveryState> {
        assert_eq!(notice.subject, ToolGrantSubject::session(self.0.clone()));
        Some(ApprovalConsentDeliveryState::Admitted {
            session_id: self.0.clone(),
            input_id: format!("notice:{}", notice.decision_id),
        })
    }
}

fn approve(decisions: &DurableDecisionService, held: &StoredDecision, host: &Host) {
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap();
    let approver_id = held.descriptor.approver_id.clone();
    let rendering = &held.descriptor.rendering;
    decisions
        .present(
            &held.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Approver {
                    approver_id: approver_id.clone(),
                },
                rendering,
                None,
                DecisionReference::new("console").unwrap(),
                DecisionReference::new("message-1").unwrap(),
                now,
            ),
        )
        .unwrap();
    let decision = AttestedDecision::new(
        AuthenticatedApprover::new(
            principal(PrincipalKind::Human, "alice"),
            ApprovalAssurance::PersonAuthenticated,
        )
        .unwrap(),
        DecisionIngress::new("console").unwrap(),
        DecisionReference::new("event-1").unwrap(),
        now,
        approver_id,
        rendering.subject_digest(),
        true,
    )
    .unwrap();
    decisions
        .decide(&held.decision_id, &decision, host)
        .unwrap();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Reserved,
    Approved,
    Ungated,
    Stale,
}

struct Script {
    step: AtomicUsize,
    scenario: Scenario,
}

#[async_trait]
impl AgentLlmClient for Script {
    fn provider(&self) -> Provider {
        Provider::Anthropic
    }
    fn model(&self) -> &'static str {
        MODEL
    }

    async fn stream_response(
        &self,
        messages: &[Message],
        tools: &[Arc<ToolDef>],
        _: u32,
        _: Option<f32>,
        _: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let step = self.step.fetch_add(1, Ordering::SeqCst);
        let offered = |name: &str| tools.iter().any(|tool| tool.name == name);
        assert!(offered(REQUEST));
        assert_eq!(offered(OTHER), self.scenario == Scenario::Ungated);
        assert_eq!(
            offered(TODAY),
            match self.scenario {
                Scenario::Ungated => true,
                Scenario::Reserved => matches!(step, 8 | 9),
                _ => matches!(step, 6 | 7),
            }
        );
        let call = |id: &str, name: &str, args: Value| AssistantBlock::ToolUse {
            id: id.into(),
            name: name.into(),
            args: serde_json::value::to_raw_value(&args).unwrap(),
            meta: None,
        };
        let result = |id: &str, expected_error: bool| {
            let r = messages
                .iter()
                .find_map(|msg| match msg {
                    Message::ToolResults { results, .. } => {
                        results.iter().find(|r| r.tool_use_id == id)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(r.is_error, expected_error, "{r:?}");
            r.text_content().to_string()
        };
        let answer = |text: String| AssistantBlock::Text { text, meta: None };
        let block = match step {
            0 => call(
                "other-resource",
                REQUEST,
                json!({"operation":"tickets.read","resource":"other"}),
            ),
            1 => {
                result("other-resource", true);
                call(
                    "forged-target",
                    REQUEST,
                    json!({"operation":"tickets.read","resource":"launch","tool":OTHER}),
                )
            }
            2 => {
                result("forged-target", true);
                call(
                    "malformed",
                    REQUEST,
                    json!({"operation":"tickets.read", "resource":["launch"]}),
                )
            }
            3 => {
                result("malformed", true);
                answer("rejected".into())
            }
            4 => call(
                "ask",
                REQUEST,
                json!({"operation":"tickets.read","resource":"launch"}),
            ),
            5 if !matches!(self.scenario, Scenario::Approved | Scenario::Reserved) => {
                result("ask", true);
                answer("rejected".into())
            }
            5 => answer(result("ask", false)),
            6 if self.scenario == Scenario::Reserved => call(
                "repeat",
                REQUEST,
                json!({"operation":"tickets.read","resource":"launch"}),
            ),
            7 if self.scenario == Scenario::Reserved => answer(result("repeat", false)),
            8 if self.scenario == Scenario::Approved => answer("closed".into()),
            6 | 8 => call("read", TODAY, json!({})),
            7 | 9 => answer(result("read", false)),
            10 => answer("closed".into()),
            11 => call(
                "after-close",
                REQUEST,
                json!({"operation":"tickets.read","resource":"launch"}),
            ),
            12 => {
                result("after-close", true);
                answer("retired".into())
            }
            _ => panic!("unexpected model step {step}"),
        };
        let stop = if matches!(block, AssistantBlock::ToolUse { .. }) {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        };
        let usage =
            TurnUsage::host_declared(self.provider(), self.model(), Usage::default()).into_inner();
        Ok(LlmStreamResult::new(vec![block], stop, usage))
    }
}

#[tokio::test]
async fn only_the_approved_read_opens_and_revoking_it_closes_the_next_turn() {
    run_session(Scenario::Approved).await;
}

#[tokio::test]
async fn an_ungated_connection_cannot_create_a_grant_request() {
    run_session(Scenario::Ungated).await;
}

#[tokio::test]
async fn a_router_refresh_after_registration_invalidates_the_mapping() {
    run_session(Scenario::Stale).await;
}

struct Fixture {
    tmp: tempfile::TempDir,
    machine: Arc<MeerkatMachine>,
    host: Arc<Host>,
    decisions: DurableDecisionService,
    bindings: meerkat_core::SessionRuntimeBindings,
}

impl Fixture {
    async fn new() -> Self {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session = SessionId::new();
        let host = Arc::new(Host(session.clone()));
        let decisions = DurableDecisionService::new(Arc::new(InMemoryDecisionStore::new()));
        machine.set_tool_grant_request_host(Some(ToolGrantRequestHost {
            decisions: decisions.clone(),
            policy: ToolGrantRequestPolicy::default(),
            requester: DecisionPrincipalKey::of(&principal(PrincipalKind::PersonalAgent, "agent"))
                .unwrap(),
            subjects: Some(host.clone()),
        }));
        let bindings = machine.prepare_bindings(session).await.unwrap();
        Self {
            tmp: tempfile::tempdir().unwrap(),
            machine,
            host,
            decisions,
            bindings,
        }
    }

    fn build(&self, scenario: Scenario) -> AgentBuildConfig {
        AgentBuildConfig {
            runtime_build_mode: RuntimeBuildMode::SessionOwned(self.bindings.clone()),
            agent_llm_client_override: Some(Arc::new(Script {
                step: AtomicUsize::new(0),
                scenario,
            })),
            grant_gated_tools: (scenario != Scenario::Ungated)
                .then(|| GrantGatedTools::default().with_mcp_server(SERVER)),
            // Make both operations inline-eligible to test grant filtering alone.
            tool_discovery: ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Inline)),
            override_builtins: ToolCategoryOverride::Disable,
            override_shell: ToolCategoryOverride::Disable,
            ..AgentBuildConfig::new(MODEL)
        }
    }

    fn assert_no_calls(&self) {
        assert!(!self.tmp.path().join("calls").exists());
    }

    fn assert_dormant(&self) {
        assert!(!self.tmp.path().join("starts").exists());
        self.assert_no_calls();
    }

    fn assert_started_once(&self) {
        assert_eq!(
            std::fs::read_to_string(self.tmp.path().join("starts")).unwrap(),
            "started\n"
        );
    }

    async fn request(&self, agent: &mut DynAgent) -> Option<StoredDecision> {
        let subject = ToolGrantSubject::session(self.host.0.clone());
        let assert_no_requests = || {
            assert!(
                self.machine
                    .list_tool_grant_requests(&self.decisions, &subject, true)
                    .unwrap()
                    .is_empty()
            );
            self.assert_no_calls();
        };
        assert_eq!(turn(agent, "Check rejected requests").await, "rejected");
        assert_no_requests();
        let reply = turn(agent, "Request today's tickets").await;
        if reply == "rejected" {
            assert_no_requests();
            return None;
        }
        let receipt: Value = serde_json::from_str(&reply).unwrap();
        let mut pending = self
            .machine
            .list_tool_grant_requests(&self.decisions, &subject, false)
            .unwrap();
        assert_eq!(pending.len(), 1);
        let (held, body) = pending.pop().unwrap();
        let id = ToolGrantId::approved(&held.decision_id);
        assert_eq!(receipt["status"], "requested");
        assert_eq!(receipt["request_id"], held.decision_id.as_str());
        assert_eq!(receipt["grant_id"], id.to_string());
        assert_eq!(receipt["duration_ms"], 600_000);
        assert_eq!(receipt["joined"], false);
        assert_eq!(body.subject, subject);
        assert_eq!(
            body.target,
            ToolGrantTarget::McpServer {
                server: SERVER.into(),
                tools: Some(BTreeSet::from([ToolName::from(TODAY)])),
            }
        );
        self.assert_no_calls();
        Some(held)
    }

    async fn issue(&self, held: &StoredDecision) {
        approve(&self.decisions, held, &self.host);
        let executor: Arc<dyn DecisionExecutor> = Arc::new(
            self.machine
                .tool_grant_issue_executor(self.host.clone(), self.host.clone())
                .unwrap(),
        );
        let mut executors =
            DecisionExecutorLoop::start(self.decisions.clone(), [executor], self.host.clone())
                .unwrap();
        executors.pass().await;
        assert_eq!(
            self.decisions.get(&held.decision_id).unwrap().state.phase,
            DecisionPhase::Executed
        );
    }

    async fn revoke(&self, held: &StoredDecision) {
        self.machine
            .revoke_tool_grant(
                &ToolGrantId::approved(&held.decision_id),
                ToolGrantRevocation {
                    actor: Some("operator".to_owned()),
                    reason: Some("done".to_owned()),
                },
            )
            .await
            .unwrap();
    }

    async fn read_then_revoke(&self, agent: &mut DynAgent, held: &StoredDecision) {
        assert_eq!(turn(agent, "Read").await, "3 tickets");
        self.revoke(held).await;
        // A call using the previous turn's tool name is refused immediately.
        assert_read_refused(agent).await;
        assert_eq!(turn(agent, "Check").await, "closed");
        assert_eq!(
            std::fs::read_to_string(self.tmp.path().join("calls")).unwrap(),
            "today\n"
        );
    }
}

async fn turn(agent: &mut DynAgent, prompt: &str) -> String {
    agent.set_runtime_execution_kind(Some(RuntimeExecutionKind::ContentTurn));
    agent.run(prompt.to_owned().into()).await.unwrap().text
}

async fn assert_read_refused(agent: &mut DynAgent) {
    let outcome = agent
        .dispatch_external_tool_call(ToolCall::new("retry".into(), TODAY.into(), json!({})))
        .await
        .unwrap();
    assert!(outcome.result.is_error);
}

async fn run_session(scenario: Scenario) {
    let fixture = Fixture::new().await;
    let config = peer_config(fixture.tmp.path(), "normal");
    let tickets = mount(&fixture.bindings, config, scenario).await;
    let requests =
        McpReadRequests::new(&fixture.bindings, tickets.clone(), vec![launch_read()]).unwrap();
    let mut build = fixture.build(scenario);
    build.external_tools = Some(Arc::new(DynamicToolComposite::new(vec![
        Arc::new(requests),
        tickets.clone(),
    ])));
    let mut agent = AgentFactory::new(fixture.tmp.path())
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    let held = fixture.request(&mut agent).await;
    assert_eq!(held.is_some(), scenario == Scenario::Approved);
    if let Some(held) = held {
        fixture.issue(&held).await;
        fixture.read_then_revoke(&mut agent, &held).await;
    }
    tickets.shutdown().await;
}

const WAIT: Duration = Duration::from_secs(10);

async fn request_dormant(mode: &str) -> (Fixture, Arc<OnDemandRead>, DynAgent, StoredDecision) {
    let fixture = Fixture::new().await;
    let config = peer_config(fixture.tmp.path(), mode);
    let source = OnDemandRead::new(
        fixture.machine.clone(),
        &fixture.bindings,
        launch_read(),
        "today",
        config,
        json!({"type":"object","properties":{},"additionalProperties":false}),
    )
    .unwrap();
    let mut build = fixture.build(Scenario::Reserved);
    build.grant_gated_tools = None;
    let factory = source
        .install(
            AgentFactory::new(fixture.tmp.path())
                .with_mcp_stdio_launch_profile(McpStdioLaunchProfile::trusted_host()),
            &mut build,
        )
        .unwrap();
    let mut agent = factory
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    fixture.assert_dormant();
    let held = fixture.request(&mut agent).await.unwrap();
    fixture.assert_dormant();
    (fixture, source, agent, held)
}

#[tokio::test]
async fn a_premature_activation_leaves_the_same_agent_able_to_read_after_approval() {
    let (fixture, source, mut agent, held) = request_dormant("normal").await;
    assert!(source.activate(&held.decision_id, WAIT).await.is_err());
    fixture.assert_dormant();

    fixture.issue(&held).await;
    let repeat: Value = serde_json::from_str(&turn(&mut agent, "Ask again").await).unwrap();
    assert_eq!(repeat["status"], "already_requested");
    assert_eq!(repeat["request_id"], held.decision_id.as_str());
    fixture.assert_dormant();
    source.activate(&held.decision_id, WAIT).await.unwrap();
    fixture.assert_started_once();
    assert!(source.activate(&held.decision_id, WAIT).await.is_err());
    fixture.assert_no_calls();
    fixture.read_then_revoke(&mut agent, &held).await;
    source.close().await.unwrap();
    assert_eq!(turn(&mut agent, "After closing").await, "retired");
    let subject = ToolGrantSubject::session(fixture.host.0.clone());
    // Executed approvals leave the requests list. The durable grant
    // records which decision was issued, even after its revocation.
    assert!(
        fixture
            .machine
            .list_tool_grant_requests(&fixture.decisions, &subject, true)
            .unwrap()
            .is_empty()
    );
    let grants = fixture
        .machine
        .list_tool_grants(&subject, None)
        .await
        .unwrap();
    assert_eq!(grants.grants.len(), 1);
    assert_eq!(
        grants.grants[0].record.grant_id,
        ToolGrantId::approved(&held.decision_id)
    );
    assert_eq!(
        grants.grants[0].status,
        meerkat_runtime::tool_grant::ToolGrantStatus::Revoked
    );
    fixture.assert_started_once();
}

#[tokio::test]
async fn a_grant_revoked_before_activation_never_starts_the_server() {
    let (fixture, source, _agent, held) = request_dormant("normal").await;
    fixture.issue(&held).await;
    fixture.revoke(&held).await;
    assert!(source.activate(&held.decision_id, WAIT).await.is_err());
    source.close().await.unwrap();
    fixture.assert_dormant();
}

async fn assert_discovery_refused(mode: &str) {
    let (fixture, source, mut agent, held) = request_dormant(mode).await;
    fixture.issue(&held).await;
    assert!(source.activate(&held.decision_id, WAIT).await.is_err());
    assert_read_refused(&mut agent).await;
    source.close().await.unwrap();
    fixture.assert_started_once();
    fixture.assert_no_calls();
}

#[tokio::test]
async fn a_missing_reviewed_operation_refuses_activation() {
    assert_discovery_refused("missing").await;
}

#[tokio::test]
async fn a_changed_input_schema_refuses_activation() {
    assert_discovery_refused("changed").await;
}

#[tokio::test]
async fn cancelling_an_in_progress_start_closes_the_construction() {
    let (fixture, source, mut agent, held) = request_dormant("wait").await;
    fixture.issue(&held).await;
    {
        let start = source.activate(&held.decision_id, WAIT);
        tokio::pin!(start);
        let started = fixture.tmp.path().join("starts");
        tokio::select! {
            outcome = &mut start => panic!("unexpected activation result {outcome:?}"),
            () = async {
                while !std::fs::read_to_string(&started).is_ok_and(|m| m == "started\n") {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            } => {}
        }
    }
    source.close().await.unwrap();
    assert!(source.activate(&held.decision_id, WAIT).await.is_err());
    assert_read_refused(&mut agent).await;
    fixture.assert_started_once();
    fixture.assert_no_calls();
}

#[tokio::test]
async fn a_host_cannot_offer_a_different_operation_or_widen_access() {
    use meerkat_core::mcp_config::McpServerAccess;
    let fixture = Fixture::new().await;
    let mut config = peer_config(fixture.tmp.path(), "normal");
    let check = |raw, config| {
        OnDemandRead::new(
            fixture.machine.clone(),
            &fixture.bindings,
            launch_read(),
            raw,
            config,
            json!({"type":"object"}),
        )
        .is_err()
    };
    assert!(check("tomorrow", config.clone()));
    config.access = Some(McpServerAccess::allowing(["tomorrow"]));
    assert!(check("today", config));
    fixture.assert_dormant();
}
