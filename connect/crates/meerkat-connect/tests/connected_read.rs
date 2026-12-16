//! A real stdio MCP server is already connected when a scripted agent asks
//! for one read. Core owns the decision, grant, visibility and dispatch.
#![cfg(all(unix, feature = "setup"))]

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory};
use meerkat_connect::embedded::{Id, McpRead, McpReadRequests, ServiceAccess};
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
    tool_grant::{GrantGatedTools, ToolGrantId, ToolGrantSubject, ToolGrantTarget},
    types::ToolName,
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

// The peer only serves the launch queue. Record every tools/call before
// responding so an extra call or a leaked sibling cannot pass unnoticed.
const PEER: &str = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    method = request['method']
    if method == 'initialize':
        result = {'protocolVersion': request['params']['protocolVersion'], 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'tickets', 'version': '1'}}
    elif method == 'tools/list':
        result = {'tools': [{'name': name, 'description': 'Read launch tickets', 'inputSchema': {'type': 'object', 'properties': {}, 'additionalProperties': False}} for name in ('today', 'tomorrow')]}
    elif method == 'tools/call':
        name = request['params']['name']
        with open(sys.argv[1], 'a') as log:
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

async fn mount(
    bindings: &meerkat_core::SessionRuntimeBindings,
    log: &std::path::Path,
    scenario: Scenario,
) -> Arc<McpRouterAdapter> {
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
            log.to_str().unwrap().into(),
        ],
        Default::default(),
    );
    config.tool_names = [
        ("today".into(), TODAY.into()),
        ("tomorrow".into(), OTHER.into()),
    ]
    .into();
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
            self.scenario == Scenario::Ungated || matches!(step, 6 | 7)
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
            5 if self.scenario != Scenario::Approved => {
                result("ask", true);
                answer("rejected".into())
            }
            5 => answer(result("ask", false)),
            6 => call("read", TODAY, json!({})),
            7 => answer(result("read", false)),
            8 => answer("closed".into()),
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

async fn run_session(scenario: Scenario) {
    let tmp = tempfile::tempdir().unwrap();
    let machine = MeerkatMachine::ephemeral();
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
    let bindings = machine.prepare_bindings(session.clone()).await.unwrap();
    let log = tmp.path().join("calls");
    let tickets = mount(&bindings, &log, scenario).await;
    let requests = McpReadRequests::new(&bindings, tickets.clone(), vec![launch_read()]).unwrap();
    let tools = DynamicToolComposite::new(vec![Arc::new(requests), tickets.clone()]);
    let build = AgentBuildConfig {
        runtime_build_mode: RuntimeBuildMode::SessionOwned(bindings),
        agent_llm_client_override: Some(Arc::new(Script {
            step: AtomicUsize::new(0),
            scenario,
        })),
        grant_gated_tools: (scenario != Scenario::Ungated)
            .then(|| GrantGatedTools::default().with_mcp_server(SERVER)),
        // Make both operations inline-eligible to test grant filtering alone.
        tool_discovery: ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Inline)),
        external_tools: Some(Arc::new(tools)),
        override_builtins: ToolCategoryOverride::Disable,
        override_shell: ToolCategoryOverride::Disable,
        ..AgentBuildConfig::new(MODEL)
    };
    let mut agent = AgentFactory::new(tmp.path())
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    agent.set_runtime_execution_kind(Some(RuntimeExecutionKind::ContentTurn));
    let subject = ToolGrantSubject::session(session);
    assert_eq!(
        agent
            .run("Check rejected requests".to_owned().into())
            .await
            .unwrap()
            .text,
        "rejected"
    );
    assert!(
        machine
            .list_tool_grant_requests(&decisions, &subject, true)
            .unwrap()
            .is_empty()
    );
    assert!(!log.exists());
    agent.set_runtime_execution_kind(Some(RuntimeExecutionKind::ContentTurn));
    let reply = agent
        .run("Request today's tickets".to_owned().into())
        .await
        .unwrap();
    if scenario != Scenario::Approved {
        assert_eq!(reply.text, "rejected");
        assert!(
            machine
                .list_tool_grant_requests(&decisions, &subject, true)
                .unwrap()
                .is_empty()
        );
        tickets.shutdown().await;
        assert!(!log.exists());
        return;
    }
    let receipt: Value = serde_json::from_str(&reply.text).unwrap();
    let mut pending = machine
        .list_tool_grant_requests(&decisions, &subject, false)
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
    assert!(!log.exists());
    approve(&decisions, &held, &host);
    let executor: Arc<dyn DecisionExecutor> = Arc::new(
        machine
            .tool_grant_issue_executor(host.clone(), host.clone())
            .unwrap(),
    );
    let mut executors = DecisionExecutorLoop::start(decisions.clone(), [executor], host).unwrap();
    executors.pass().await;
    assert_eq!(
        decisions.get(&held.decision_id).unwrap().state.phase,
        DecisionPhase::Executed
    );
    agent.set_runtime_execution_kind(Some(RuntimeExecutionKind::ContentTurn));
    assert_eq!(
        agent.run("Read".to_owned().into()).await.unwrap().text,
        "3 tickets"
    );
    machine
        .revoke_tool_grant(
            &id,
            ToolGrantRevocation {
                actor: Some("operator".to_owned()),
                reason: Some("done".to_owned()),
            },
        )
        .await
        .unwrap();
    agent.set_runtime_execution_kind(Some(RuntimeExecutionKind::ContentTurn));
    assert_eq!(
        agent.run("Check".to_owned().into()).await.unwrap().text,
        "closed"
    );
    tickets.shutdown().await;
    assert_eq!(std::fs::read_to_string(log).unwrap(), "today\n");
}
