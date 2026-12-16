//! Exercise the public read-plan hook through Meta's regular build and
//! console paths. The local adapter and the model are the only fixtures.

use super::*;
use meerkat_connect::{
    embedded::{PlanError, PreparedRead, ReadIntent, ReadPlan, ReadResolver, ReviewDecision},
    meta::{ReadPlanHook, ReadPlanHookError},
};
use meerkat_core::{MobMemberBinding, SessionId, ToolDef, ToolDispatchContext};
use meerkat_mob::MobId;
use meerkat_mobkit::member_comms_id::roster_member_id_for_identity;

const MOB: &str = "connect-read-plan";
const PROJECT: &str = "launch-brief";
const REQUEST: &str = "Request access to the decision.";
const READ: &str = "Read the approved decision.";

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
}

impl ReadResolver for ProviderReads {
    fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.member.as_str(), SETUP);
        assert_eq!(intent.access.operation.as_str(), "messages.history");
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
        assert_eq!(call.name, "decision");
        Ok(json!({"decision":"go"}))
    }
}

#[tokio::test]
async fn read_plan_checks_roster_and_resolves_again_on_rebuild() {
    let roster = fixture_roster();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let hook = |specs: &[DurableAgentSpec], plan: ReadPlan, available| {
        let seen = observed.clone();
        ReadPlanHook::new(
            MobId::from(RESEARCH_MOB),
            specs,
            plan,
            Arc::new(ProviderReads { available }),
            move |_, _, handle| seen.lock().unwrap().push(handle),
        )
    };
    assert!(matches!(
        hook(&roster[1..], plan("read"), true),
        Err(ReadPlanHookError::UnknownMember)
    ));
    let duplicate = [roster[0].clone(), roster[0].clone()];
    assert!(matches!(
        hook(&duplicate, plan("read"), true),
        Err(ReadPlanHookError::DuplicateIdentity)
    ));
    assert!(matches!(
        hook(&roster, plan("write"), true),
        Err(ReadPlanHookError::Plan(PlanError::UnsupportedOperation))
    ));
    let missing = hook(&roster, plan("read"), false).unwrap();
    let hook = hook(&roster, plan("read"), true).unwrap();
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
        assert!(req.build.unwrap().host_tools.is_none());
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
        assert!(observed.lock().unwrap().is_empty());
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
    req.build.as_mut().unwrap().host_tools = Some(Arc::new(RecipeTools::new()));
    assert!(missing.before_create(&mut req).await.is_err());
    assert!(observed.lock().unwrap().is_empty());

    hook.before_create(&mut req).await.unwrap();
    let tools = req.build.as_mut().unwrap().host_tools.take().unwrap();
    for name in ["history", "tools_request", RECIPE_TOOLS[0]] {
        assert!(tools.tools().iter().any(|tool| tool.name == name));
    }
    drop(tools);
    assert!(observed.lock().unwrap()[0].upgrade().is_none());
    req.build.as_mut().unwrap().resume_existing_session(session);
    hook.before_create(&mut req).await.unwrap();
    assert!(observed.lock().unwrap()[1].upgrade().is_some());
    drop(req);
    assert!(observed.lock().unwrap()[1].upgrade().is_none());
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
        assert_eq!(offered("history"), offered("tools_request"));
        if prompt == BOOTSTRAP {
            assert!(!offered("decision"));
            return response_events(request, None, BOOTSTRAP_ANSWER);
        }
        assert!(offered("history"));
        if prompt.contains(REQUEST) {
            assert!(!offered("decision"));
            if let Some(receipt) = result("proposal") {
                assert_eq!(
                    serde_json::from_str::<Value>(&receipt.text_content()).unwrap()["status"],
                    "pending_review"
                );
                return response_events(request, None, "Waiting for approval");
            }
            let args = json!({"operation":"documents.read","resource":"decision"});
            return response_events(request, Some(("proposal", "tools_request", args)), "");
        }
        assert!(prompt.contains(READ) && offered("decision"));
        if let Some(record) = result("approved") {
            assert_eq!(
                serde_json::from_str::<Value>(&record.text_content()).unwrap()["decision"],
                "go"
            );
            return response_events(request, None, "Go");
        }
        response_events(request, Some(("approved", "decision", json!({}))), "")
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_plan_review_reaches_the_selected_live_meta_session() {
    let directory = tempfile::tempdir().unwrap();
    let observed = Arc::new(Mutex::new(None));
    let seen = observed.clone();
    let hook = ReadPlanHook::new(
        MobId::from(MOB),
        &fixture_roster(),
        plan("read"),
        Arc::new(ProviderReads { available: true }),
        move |identity, session, handle| {
            assert_eq!(identity.as_str(), SETUP);
            *seen.lock().unwrap() = Some((session.clone(), handle));
        },
    )
    .unwrap()
    .with_review_store(
        Arc::new(toolkit_store::SqliteStore::open(directory.path().join("review.sqlite")).unwrap()),
        uuid::Uuid::new_v4(),
    );
    // This fixture explicitly allows writing review receipts to SQLite.
    // The portable-team fixture uses the strict read-only policy.
    let builder = roster_with_policy(MobId::from(MOB), directory.path(), "gpt-5.4", false)
        .await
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
    let (session, handle) = observed.lock().unwrap().clone().unwrap();
    assert_eq!(reader, session);
    let app = runtime.build_reference_app_router(decisions());
    let operator = bearer(OPERATOR);
    let mut events =
        meerkat_mob::MobSessionService::subscribe_session_events(service.as_ref(), &session)
            .await
            .unwrap();
    let mut turn = async |prompt: &str, key: &str, answer: &str| {
        let (_, accepted) = rpc(
            &app,
            Some(&operator),
            "meta/console/send",
            send(SETUP, prompt, key),
        )
        .await;
        assert!(accepted.get("error").is_none(), "{accepted}");
        completed(&mut events, answer).await;
    };
    turn(REQUEST, "propose", "Waiting for approval").await;
    {
        let leaf = handle.upgrade().unwrap();
        let pending = leaf.pending_reviews();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].session, session);
        assert_eq!(pending[0].purpose.as_str(), "context");
        assert!(
            leaf.settle_persisted_review(&pending[0], ReviewDecision::Approve { revision: 7 })
                .await
                .unwrap()
        );
    }
    turn(READ, "read", "Go").await;
    assert!(
        timeout(BOUND, Box::pin(runtime.shutdown()))
            .await
            .unwrap()
            .cleanup_completed()
    );
}
