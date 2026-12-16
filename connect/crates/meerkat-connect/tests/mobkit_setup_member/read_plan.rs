//! Exercise the public read-plan hook through Meta's regular build and
//! console paths. The local adapter and the model are the only fixtures.

use super::*;
use meerkat_connect::{
    embedded::{PlanError, PreparedRead, ReadIntent, ReadPlan, ReadResolver},
    meta::{ReadPlanHook, ReadPlanHookError},
};
use meerkat_core::{
    GrantGatedTools, MobMemberBinding, SessionId, ToolDef, ToolDispatchContext,
    tool_grant::REQUEST_TOOL_GRANT_TOOL,
};
use meerkat_mob::MobId;
use meerkat_mobkit::member_comms_id::roster_member_id_for_identity;

const MOB: &str = "connect-read-plan";
const PROJECT: &str = "launch-brief";
const READ: &str = "Read the channel history.";

fn plan(effect: &str) -> ReadPlan {
    let declaration = json!({
        "schema_version": 1,
        "project": PROJECT,
        "needs": [{"member":SETUP,"role":"service_connector","operation":"messages.history",
            "resource":"launch","purpose":"summary","effect":effect}],
        "may_request": [{"member":SETUP,"role":"service_connector","operation":"documents.read",
            "resource":"decision","purpose":"context","effect":"read","review":"operator"}]
    });
    ReadPlan::parse(PROJECT, &serde_json::to_vec(&declaration).unwrap()).unwrap()
}

struct ProviderReads {
    available: bool,
    resolutions: AtomicUsize,
}

impl ReadResolver for ProviderReads {
    fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.member.as_str(), SETUP);
        assert_eq!(intent.access.operation.as_str(), "messages.history");
        self.resolutions.fetch_add(1, Ordering::Relaxed);
        self.available
            .then(|| Arc::new(Read("history", intent.session.clone())) as _)
    }

    fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.project.as_str(), PROJECT);
        assert_eq!(intent.member.as_str(), SETUP);
        assert_eq!(intent.access.operation.as_str(), "documents.read");
        assert_eq!(intent.access.resource.as_str(), "decision");
        assert_eq!(intent.purpose.as_str(), "context");
        Some(Arc::new(Read("decision", intent.session.clone())))
    }
}

struct Read(&'static str, SessionId);

#[async_trait]
impl PreparedRead for Read {
    fn definition(&self) -> ToolDef {
        ToolDef::new(
            self.0,
            "Read the scoped record",
            json!({
                "type":"object","properties":{},"additionalProperties":false
            }),
        )
    }

    fn current_revision(&self) -> Option<u64> {
        Some(7)
    }

    fn permits(&self, context: &ToolDispatchContext) -> bool {
        context.origin_session_id() == Some(&self.1)
    }

    async fn read(
        &self,
        revision: u64,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        assert!(self.permits(context));
        assert_eq!(revision, 7);
        assert!(context.read_only_execution_required());
        assert_eq!(call.name, "history");
        Ok(json!({"history":"Ready"}))
    }
}

#[tokio::test]
async fn read_plan_checks_roster_and_resolves_again_on_rebuild() {
    let roster = fixture_roster();
    let provider = Arc::new(ProviderReads {
        available: true,
        resolutions: AtomicUsize::new(0),
    });
    let hook = |specs: &[DurableAgentSpec], plan: ReadPlan| {
        ReadPlanHook::new(MobId::from(RESEARCH_MOB), specs, plan, provider.clone())
    };
    assert!(matches!(
        hook(&roster[1..], plan("read")),
        Err(ReadPlanHookError::UnknownMember)
    ));
    let duplicate = [roster[0].clone(), roster[0].clone()];
    assert!(matches!(
        hook(&duplicate, plan("read")),
        Err(ReadPlanHookError::DuplicateIdentity)
    ));
    assert!(matches!(
        hook(&roster, plan("write")),
        Err(ReadPlanHookError::Plan(PlanError::UnsupportedOperation))
    ));
    let missing = ReadPlanHook::new(
        MobId::from(RESEARCH_MOB),
        &roster,
        plan("read"),
        Arc::new(ProviderReads {
            available: false,
            resolutions: AtomicUsize::new(0),
        }),
    )
    .unwrap();
    let hook = hook(&roster, plan("read")).unwrap();
    let binding = MobMemberBinding {
        mob_id: RESEARCH_MOB.into(),
        role: "setup".into(),
        member: roster_member_id_for_identity(SETUP).to_string(),
    };
    // The fixture puts SETUP in a display label even on unrelated builds.
    for other in [
        None,
        Some(MobMemberBinding {
            mob_id: "other".into(),
            ..binding.clone()
        }),
        Some(MobMemberBinding {
            member: roster_member_id_for_identity(OTHER).to_string(),
            ..binding.clone()
        }),
    ] {
        let mut req = research_hook_request(other);
        hook.before_create(&mut req).await.unwrap();
        let build = req.build.unwrap();
        assert!(build.host_tools.is_none());
        assert!(build.grant_gated_tools.is_none());
    }
    for wrong_realm in [false, true] {
        let mut saved = binding.clone();
        if !wrong_realm {
            saved.member = roster_member_id_for_identity(OTHER).to_string();
        }
        let mut carrier = meerkat_core::Session::new();
        carrier
            .set_session_metadata(meerkat_core::SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: RESEARCH_MODEL.into(),
                max_tokens: 512,
                structured_output_retries: 2,
                provider: Provider::OpenAI,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::SessionTooling::default(),
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: Some(
                    meerkat_core::mob_realm_id(if wrong_realm { "other" } else { RESEARCH_MOB })
                        .unwrap(),
                ),
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: Some(saved),
            })
            .unwrap();
        let mut req = research_hook_request(Some(binding.clone()));
        req.build.as_mut().unwrap().resume_existing_session(carrier);
        assert!(hook.before_create(&mut req).await.is_err());
    }
    let mut req = research_hook_request(Some(binding));
    assert!(hook.before_create(&mut req).await.is_err());
    let session = meerkat_core::Session::new();
    req.build
        .as_mut()
        .unwrap()
        .mint_session_with_id(session.id().clone());
    let expected_realm = req.build.as_mut().unwrap().realm_id.take();
    assert!(hook.before_create(&mut req).await.is_err());
    req.build.as_mut().unwrap().realm_id = expected_realm;
    let binding = req
        .build
        .as_mut()
        .unwrap()
        .mob_member_binding
        .as_mut()
        .unwrap();
    binding.role = "another".into();
    assert!(hook.before_create(&mut req).await.is_err());
    req.build
        .as_mut()
        .unwrap()
        .mob_member_binding
        .as_mut()
        .unwrap()
        .role = "setup".into();
    assert_eq!(provider.resolutions.load(Ordering::Relaxed), 0);
    let original_gate = GrantGatedTools::default().with_tool(RECIPE_TOOLS[0]);
    let build = req.build.as_mut().unwrap();
    build.host_tools = Some(Arc::new(RecipeTools::new()));
    build.grant_gated_tools = Some(original_gate.clone());
    assert!(missing.before_create(&mut req).await.is_err());
    assert_eq!(
        req.build.as_ref().unwrap().grant_gated_tools.as_ref(),
        Some(&original_gate)
    );

    // A session-only gate would hide the read without giving the native
    // member grant surface a target. Require the profile's gate instead.
    assert!(hook.before_create(&mut req).await.is_err());
    let expected_gate = original_gate.with_tool("decision");
    req.build.as_mut().unwrap().grant_gated_tools = Some(expected_gate.clone());
    for attempt in 2..=3 {
        hook.before_create(&mut req).await.unwrap();
        let build = req.build.as_mut().unwrap();
        let tools = build.host_tools.as_ref().unwrap().tools();
        for name in ["history", "decision", RECIPE_TOOLS[0]] {
            assert!(tools.iter().any(|tool| tool.name == name));
        }
        assert_eq!(build.grant_gated_tools.as_ref(), Some(&expected_gate));
        assert_eq!(provider.resolutions.load(Ordering::Relaxed), attempt);
        if attempt == 2 {
            build.host_tools = Some(Arc::new(RecipeTools::new()));
            build.resume_existing_session(session.clone());
        }
    }
}

struct Model;

#[async_trait]
impl LlmClient for Model {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_llm_core::LlmStream<'a> {
        let prompt = request
            .messages
            .iter()
            .rev()
            .find_map(|msg| match msg {
                Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .unwrap();
        let offered = |name: &str| request.tools.iter().any(|tool| tool.name == name);
        let result = |id: &str| {
            request.messages.iter().find_map(|msg| match msg {
                Message::ToolResults { results, .. } => {
                    results.iter().find(|r| r.tool_use_id == id)
                }
                _ => None,
            })
        };
        assert!(offered("ask_user"));
        assert!(!offered("tools_request") && !offered("tools_status"));
        assert!(!offered("decision"));
        assert_eq!(offered("history"), offered(REQUEST_TOOL_GRANT_TOOL));
        if prompt == BOOTSTRAP {
            return response_events(request, None, BOOTSTRAP_ANSWER);
        }
        assert!(prompt.contains(READ) && offered("history"));
        if let Some(record) = result("read") {
            assert!(!record.is_error);
            assert_eq!(
                serde_json::from_str::<Value>(&record.text_content()).unwrap()["history"],
                "Ready"
            );
            return response_events(request, None, "Ready");
        }
        response_events(request, Some(("read", "history", json!({}))), "")
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_plan_uses_the_selected_members_native_grant_gate() {
    let directory = tempfile::tempdir().unwrap();
    let mut specs = fixture_roster();
    specs.truncate(1);
    let hook = ReadPlanHook::new(
        MobId::from(MOB),
        &specs,
        plan("read"),
        Arc::new(ProviderReads {
            available: true,
            resolutions: AtomicUsize::new(0),
        }),
    )
    .unwrap();
    let mut definition = roster_definition(MobId::from(MOB), "gpt-5.4", true);
    let profile = definition
        .profiles
        .get_mut(&specs[0].profile)
        .unwrap()
        .as_inline_mut()
        .unwrap();
    profile.tools.grant_gated.tools.insert("decision");
    let builder = roster_builder(MobId::from(MOB), directory.path(), "gpt-5.4")
        .await
        .definition(definition)
        .roster_provider(Arc::new(MutableRosterProvider::new(specs)))
        .session_hook(Arc::new(hook))
        .default_llm_client(Arc::new(Model));
    let runtime = timeout(BOUND, Box::pin(builder.build()))
        .await
        .unwrap()
        .unwrap();
    let roster = runtime.identity_runtime().unwrap();
    let (bootstrap, timed_out) = roster.wait_identity_bootstrap_terminal(BOUND).await;
    assert!(!timed_out && bootstrap.ready, "{bootstrap:?}");
    let service = runtime.mob_runtime().session_service().unwrap();
    let reader = roster
        .status(&AgentIdentity::parse(SETUP).unwrap())
        .await
        .unwrap()
        .session_id
        .unwrap();
    bootstrap_settled(service.as_ref(), &reader).await;
    let app = runtime.build_reference_app_router(decisions());
    let operator = bearer(OPERATOR);
    let mut events =
        meerkat_mob::MobSessionService::subscribe_session_events(service.as_ref(), &reader)
            .await
            .unwrap();
    let (_, accepted) = rpc(
        &app,
        Some(&operator),
        "meta/console/send",
        send(SETUP, READ, "read"),
    )
    .await;
    assert!(accepted.get("error").is_none(), "{accepted}");
    completed(&mut events, "Ready").await;
    assert!(
        timeout(BOUND, Box::pin(runtime.shutdown()))
            .await
            .unwrap()
            .cleanup_completed()
    );
}
