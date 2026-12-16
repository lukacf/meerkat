//! One preconnected account, two real Core agents, and a scripted model.
//! Only the model and the read adapter are fixtures. Core owns every catalog
//! boundary, policy check, dispatch and transcript result.

#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use meerkat::{AgentBuildConfig, AgentFactory, DynAgent};
use meerkat_core::lifecycle::{RuntimeExecutionKind, run_primitive::ProviderParamsOverride};
use meerkat_core::{
    AgentError, AgentLlmClient, AssistantBlock, Config, LlmStreamResult, Message, Provider,
    RunResult, RuntimeBuildMode, SessionId, StopReason, ToolAccessConstraint, ToolAccessPolicy,
    ToolCallView, ToolCatalogVisibility, ToolCategoryOverride, ToolDef, ToolDispatchContext,
    ToolError, ToolResult, TurnUsage, Usage,
};
use meerkat_runtime::MeerkatMachine;
use meerkat_toolkit::embedded::{EmbeddedConnect, PreparedRead};
use serde_json::{Value, json};

const MODEL: &str = "claude-sonnet-4-5";
const HISTORY: &str = "launch_history";

struct Account {
    reader: SessionId,
    revoked: AtomicBool,
    reads: AtomicUsize,
}

impl Account {
    fn for_reader(session: &SessionId) -> Arc<Self> {
        Arc::new(Self {
            reader: session.clone(),
            revoked: AtomicBool::new(false),
            reads: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl PreparedRead for Account {
    fn definition(&self) -> ToolDef {
        ToolDef::new(
            HISTORY,
            "Read recent messages from the launch channel",
            json!({
                "type": "object",
                "properties": {"limit": {"type": "integer", "minimum": 1, "maximum": 10}},
                "required": ["limit"],
                "additionalProperties": false
            }),
        )
    }

    fn current_revision(&self) -> Option<u64> {
        (!self.revoked.load(Ordering::SeqCst)).then_some(7)
    }

    fn permits(&self, context: &ToolDispatchContext) -> bool {
        context.origin_session_id() == Some(&self.reader)
    }

    async fn read(
        &self,
        revision: u64,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        assert_eq!(Some(revision), self.current_revision());
        assert!(self.permits(context));
        assert!(context.read_only_execution_required());
        assert!(context.run_id().is_some());
        assert_eq!(call.name, HISTORY);
        assert_eq!(call.parse_args::<Value>().unwrap(), json!({"limit": 1}));
        Ok(json!({"message": "Launch on Friday"}))
    }
}

struct Script<F> {
    step: AtomicUsize,
    respond: F,
}

#[async_trait]
impl<F> AgentLlmClient for Script<F>
where
    F: Fn(usize, &[Message], &[Arc<ToolDef>]) -> AssistantBlock + Send + Sync,
{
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
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        let block = (self.respond)(self.step.fetch_add(1, Ordering::SeqCst), messages, tools);
        let stop = match block {
            AssistantBlock::ToolUse { .. } => StopReason::ToolUse,
            _ => StopReason::EndTurn,
        };
        let usage =
            TurnUsage::host_declared(self.provider(), self.model(), Usage::default()).into_inner();
        Ok(LlmStreamResult::new(vec![block], stop, usage))
    }
}

async fn agent(
    factory: &AgentFactory,
    machine: &MeerkatMachine,
    session: SessionId,
    policy: ToolAccessPolicy,
    account: Arc<Account>,
    respond: impl Fn(usize, &[Message], &[Arc<ToolDef>]) -> AssistantBlock + Send + Sync + 'static,
) -> DynAgent {
    let connect = EmbeddedConnect::new(session.clone(), "history", "launch", account).unwrap();
    agent_with_tools(
        factory,
        machine,
        session,
        policy,
        Arc::new(connect),
        respond,
    )
    .await
}

async fn agent_with_tools(
    factory: &AgentFactory,
    machine: &MeerkatMachine,
    session: SessionId,
    policy: ToolAccessPolicy,
    connect: Arc<EmbeddedConnect>,
    respond: impl Fn(usize, &[Message], &[Arc<ToolDef>]) -> AssistantBlock + Send + Sync + 'static,
) -> DynAgent {
    let bindings = machine.prepare_bindings(session).await.unwrap();
    let build = AgentBuildConfig {
        runtime_build_mode: RuntimeBuildMode::SessionOwned(bindings),
        agent_llm_client_override: Some(Arc::new(Script {
            step: AtomicUsize::new(0),
            respond,
        })),
        external_tools: Some(connect),
        override_builtins: ToolCategoryOverride::Disable,
        override_shell: ToolCategoryOverride::Disable,
        tool_access_policy: Some(policy),
        ..AgentBuildConfig::new(MODEL)
    };
    factory
        .build_agent(build, &Config::default())
        .await
        .unwrap()
}

// The test drives the agent directly. Supply the same turn kind the runtime
// sets on a registered agent before each ordinary content turn.
async fn turn(agent: &mut DynAgent, input: &str) -> RunResult {
    agent.set_runtime_execution_kind(Some(RuntimeExecutionKind::ContentTurn));
    agent.run(input.to_owned().into()).await.unwrap()
}

fn call(id: &str, name: &str, args: Value) -> AssistantBlock {
    AssistantBlock::ToolUse {
        id: id.into(),
        name: name.into(),
        args: serde_json::value::to_raw_value(&args).unwrap(),
        meta: None,
    }
}

fn request() -> AssistantBlock {
    call(
        "acquire",
        "tools_request",
        json!({"operation": "history", "resource": "launch"}),
    )
}

fn answer(text: &str) -> AssistantBlock {
    AssistantBlock::Text {
        text: text.into(),
        meta: None,
    }
}

fn result<'a>(messages: &'a [Message], id: &str) -> &'a ToolResult {
    messages
        .iter()
        .find_map(|message| match message {
            Message::ToolResults { results, .. } => results.iter().find(|r| r.tool_use_id == id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no result for {id}"))
}

fn success(messages: &[Message], id: &str) -> Value {
    let result = result(messages, id);
    assert!(!result.is_error, "{result:?}");
    serde_json::from_str(&result.text_content()).unwrap()
}

fn check_history_visibility(agent: &DynAgent, expected: ToolCatalogVisibility) {
    let catalog = agent.tool_catalog_view().unwrap();
    assert!(catalog.exact_catalog);
    let entry = catalog
        .entries
        .iter()
        .find(|entry| entry.name == HISTORY)
        .unwrap();
    assert_eq!(entry.visibility, expected);
}

#[tokio::test]
async fn a_preconnected_read_is_scoped_to_one_session_and_rechecked_at_dispatch() {
    let temp = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(temp.path());
    let machine = MeerkatMachine::ephemeral();
    let session = SessionId::new();
    let account = Account::for_reader(&session);
    let owner = account.clone();
    let mut reader = agent(
        &factory,
        &machine,
        session,
        ToolAccessPolicy::ReadOnly,
        account.clone(),
        move |step, messages, tools| {
            let history = tools.iter().find(|tool| tool.name == HISTORY);
            match step {
                0 => {
                    assert!(tools.iter().any(|tool| tool.name == "tools_request"));
                    assert!(history.is_none());
                    request()
                }
                1 => {
                    let receipt = success(messages, "acquire");
                    assert_eq!(receipt["status"], "staged");
                    assert_eq!(receipt["tool"], HISTORY);
                    assert!(receipt["request_id"].is_string());
                    assert_eq!(
                        history.unwrap().input_schema,
                        owner.definition().input_schema
                    );
                    call("read", HISTORY, json!({"limit": 1}))
                }
                2 => {
                    let data = success(messages, "read");
                    answer(data["message"].as_str().unwrap())
                }
                3 => {
                    // Revoke *after* the next prompt was formed, while its advertised
                    // schema is still available to the model.
                    assert!(history.is_some());
                    owner.revoked.store(true, Ordering::SeqCst);
                    call("stale", HISTORY, json!({"limit": 1}))
                }
                4 => {
                    assert!(result(messages, "stale").is_error);
                    assert!(history.is_none());
                    answer("Revoked")
                }
                _ => panic!("unexpected model call"),
            }
        },
    )
    .await;

    let run = turn(&mut reader, "When do we launch?").await;
    assert_eq!(run.session_id, account.reader);
    assert_eq!(run.text, "Launch on Friday");
    assert_eq!((run.turns, run.tool_calls), (3, 2));
    assert_eq!(account.reads.load(Ordering::SeqCst), 1);
    check_history_visibility(&reader, ToolCatalogVisibility::Visible);

    // Even a sibling that knows both the request ID and the name cannot
    // inspect the reader's projection or execute the operation.
    let receipt = success(reader.session().messages(), "acquire");
    let mut sibling = agent(
        &factory,
        &machine,
        SessionId::new(),
        ToolAccessPolicy::ReadOnly,
        account.clone(),
        move |step, messages, tools| {
            assert!(!tools.iter().any(|tool| tool.name == HISTORY));
            match step {
                0 => call(
                    "inspect",
                    "tools_status",
                    json!({"request_id": receipt["request_id"]}),
                ),
                1 => {
                    assert!(result(messages, "inspect").is_error);
                    request()
                }
                2 => {
                    assert!(result(messages, "acquire").is_error);
                    call("guess", HISTORY, json!({"limit": 1}))
                }
                3 => {
                    assert!(result(messages, "guess").is_error);
                    answer("Denied")
                }
                _ => panic!("unexpected sibling model call"),
            }
        },
    )
    .await;
    let denied = turn(&mut sibling, "Try the same channel").await;
    assert_ne!(denied.session_id, account.reader);
    assert_eq!(denied.text, "Denied");

    let revoked = turn(&mut reader, "Check again").await;
    assert_eq!(revoked.session_id, account.reader);
    assert_eq!(revoked.text, "Revoked");
    assert_eq!(account.reads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_published_operation_remains_hidden_when_the_session_excludes_it() {
    let temp = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(temp.path());
    let machine = MeerkatMachine::ephemeral();
    let session = SessionId::new();
    let account = Account::for_reader(&session);
    let mut reader = agent(
        &factory,
        &machine,
        session,
        ToolAccessPolicy::Constraints(vec![
            ToolAccessConstraint::ReadOnly,
            ToolAccessConstraint::DenyNames([HISTORY].into_iter().collect()),
        ]),
        account.clone(),
        |step, messages, tools| {
            assert!(!tools.iter().any(|tool| tool.name == HISTORY));
            match step {
                0 => request(),
                1 => {
                    let receipt = success(messages, "acquire");
                    assert_eq!(receipt["status"], "staged");
                    call(
                        "inspect",
                        "tools_status",
                        json!({"request_id": receipt["request_id"]}),
                    )
                }
                2 => {
                    // The dispatcher reports publication only. The host's
                    // final model-facing filter still governs the name.
                    assert_eq!(success(messages, "inspect")["status"], "published");
                    call("filtered", HISTORY, json!({"limit": 1}))
                }
                3 => {
                    assert!(result(messages, "filtered").is_error);
                    answer("Filtered")
                }
                _ => panic!("unexpected model call"),
            }
        },
    )
    .await;
    let run = turn(&mut reader, "Read the launch channel").await;
    assert_eq!(run.text, "Filtered");
    check_history_visibility(&reader, ToolCatalogVisibility::Hidden);
    assert_eq!(account.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_reviewed_request_continues_in_the_same_live_agent() {
    use meerkat_toolkit::embedded::{ReadIntent, ReadResolver, ReviewDecision};
    struct Registry(Arc<Account>);
    impl ReadResolver for Registry {
        fn required(&self, _: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
            None
        }

        fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
            assert_eq!(intent.session, &self.0.reader);
            assert_eq!(intent.purpose.as_str(), "weekly-summary");
            assert_eq!(intent.access.operation.as_str(), "messages.history");
            assert_eq!(intent.access.resource.as_str(), "launch-channel");
            Some(self.0.clone())
        }
    }

    let session = SessionId::new();
    let account = Account::for_reader(&session);
    let mut plan: Value = serde_json::from_slice(include_bytes!("data/launch-brief.json")).unwrap();
    let mut scope = plan["needs"][0].take();
    scope["review"] = json!("operator");
    plan["needs"] = json!([]);
    plan["may_request"] = json!([scope]);
    let tools = Arc::new(
        EmbeddedConnect::from_requirements(
            session.clone(),
            "launch-brief",
            "researcher:main",
            &serde_json::to_vec(&plan).unwrap(),
            &Registry(account.clone()),
        )
        .unwrap()
        .unwrap(),
    );
    let temp = tempfile::tempdir().unwrap();
    let factory = AgentFactory::new(temp.path());
    let machine = MeerkatMachine::ephemeral();
    let mut reader = agent_with_tools(
        &factory,
        &machine,
        session.clone(),
        ToolAccessPolicy::ReadOnly,
        tools.clone(),
        |step, messages, tools| {
            let visible = tools.iter().any(|tool| tool.name == HISTORY);
            match step {
                0 => {
                    assert!(!visible);
                    call(
                        "review",
                        "tools_request",
                        json!({"operation":"messages.history","resource":"launch-channel"}),
                    )
                }
                1 => {
                    assert!(!visible);
                    assert_eq!(success(messages, "review")["status"], "pending_review");
                    answer("Waiting for review")
                }
                2 => {
                    assert!(visible);
                    call("approved", HISTORY, json!({"limit":1}))
                }
                3 => answer(success(messages, "approved")["message"].as_str().unwrap()),
                _ => panic!("unexpected model call"),
            }
        },
    )
    .await;
    assert_eq!(
        turn(&mut reader, "Read the launch channel").await.text,
        "Waiting for review"
    );
    assert_eq!(account.reads.load(Ordering::SeqCst), 0);
    let [pending] = tools.pending_reviews().try_into().unwrap();
    assert!(pending.run_id.is_some() && pending.round.is_some());
    assert_eq!(pending.session, session);
    assert!(tools.settle_review(&pending, ReviewDecision::Approve { revision: 7 }));
    let result = turn(&mut reader, "Continue").await;
    assert_eq!(result.session_id, session);
    assert_eq!(result.text, "Launch on Friday");
    assert_eq!(account.reads.load(Ordering::SeqCst), 1);
}
