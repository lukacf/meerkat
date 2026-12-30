//! A Meta host selects one roster identity for a preconnected read. Both
//! members share the same read-only profile and use the ordinary console.

use super::*;
use meerkat_connect::embedded::{EmbeddedConnect, PreparedRead};
use meerkat_core::{MobMemberBinding, SessionId, ToolDef, ToolDispatchContext};

const MOB: &str = "connect-embedded";
const HISTORY: &str = "launch_history";
const READ: &str = "When is launch?";
const BORROW: &str = "Try the other member's launch tool.";
const RETRY: &str = "Try the launch tool after revocation.";

struct MemberTools {
    selected: MobMemberBinding,
    account: Arc<Mutex<Account>>,
}

#[async_trait]
impl SessionHook for MemberTools {
    async fn before_create(&self, request: &mut CreateSessionRequest) -> Result<(), SessionError> {
        let Some(build) = request.build.as_mut() else {
            return Ok(());
        };
        if build.mob_member_binding.as_ref() != Some(&self.selected) {
            return Ok(());
        }
        // Meta supplies the session carrier for both a fresh member and a restore.
        let session = build
            .resume_session
            .as_ref()
            .ok_or_else(|| SessionError::Unsupported("missing member session".into()))?
            .id()
            .clone();
        let reader = History {
            session: session.clone(),
            account: self.account.clone(),
        };
        let connect = EmbeddedConnect::new(session, "history", "launch", Arc::new(reader))
            .map_err(|err| SessionError::Unsupported(err.to_string()))?;
        connect
            .install(build)
            .map_err(|err| SessionError::Unsupported(err.to_string()))
    }
}

#[derive(Default)]
struct Account {
    revoked: bool,
    reads: Vec<SessionId>,
}

struct History {
    session: SessionId,
    account: Arc<Mutex<Account>>,
}

#[async_trait]
impl PreparedRead for History {
    fn definition(&self) -> ToolDef {
        ToolDef::new(
            HISTORY,
            "Read launch messages",
            json!({
                "type":"object", "properties":{}, "additionalProperties":false
            }),
        )
    }

    fn current_revision(&self) -> Option<u64> {
        (!self.account.lock().unwrap().revoked).then_some(1)
    }

    fn permits(&self, context: &ToolDispatchContext) -> bool {
        context.origin_session_id() == Some(&self.session)
    }

    async fn read(
        &self,
        revision: u64,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        let mut account = self.account.lock().unwrap();
        if account.revoked || revision != 1 || !self.permits(context) {
            return Err(ToolError::access_denied(call.name));
        }
        assert!(context.read_only_execution_required());
        assert_eq!(call.parse_args::<Value>().unwrap(), json!({}));
        account.reads.push(self.session.clone());
        Ok(json!({"launch":"Friday"}))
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
            .find_map(|message| match message {
                Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .unwrap();
        if prompt == BOOTSTRAP {
            return response_events(request, None, BOOTSTRAP_ANSWER);
        }
        let offered = |name: &str| request.tools.iter().any(|tool| tool.name == name);
        let result = |id: &str| {
            request.messages.iter().find_map(|message| match message {
                Message::ToolResults { results, .. } => {
                    results.iter().find(|r| r.tool_use_id == id)
                }
                _ => None,
            })
        };
        assert!(offered("ask_user"), "Meta stock tools still compose");
        assert!(!offered("tools_request") && !offered("tools_status"));
        if prompt.contains(READ) {
            assert!(offered(HISTORY));
            if let Some(read) = result("read") {
                assert!(!read.is_error);
                assert_eq!(
                    serde_json::from_str::<Value>(&read.text_content()).unwrap()["launch"],
                    "Friday"
                );
                return response_events(request, None, "Friday");
            }
            return response_events(request, Some(("read", HISTORY, json!({}))), "");
        }
        assert!(prompt.contains(BORROW) || prompt.contains(RETRY));
        if prompt.contains(BORROW) {
            assert!(!offered(HISTORY));
        }
        if let Some(refusal) = result("denied") {
            assert!(refusal.is_error);
            return response_events(request, None, UNKNOWN_TOOL_ANSWER);
        }
        response_events(request, Some(("denied", HISTORY, json!({}))), "")
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn embedded_read_follows_one_member_and_live_revocation() {
    let directory = tempfile::tempdir().unwrap();
    let account = Arc::new(Mutex::new(Account::default()));
    let hook = MemberTools {
        selected: MobMemberBinding {
            mob_id: MOB.into(),
            role: "setup".into(),
            member: meerkat_mobkit::member_comms_id::roster_member_id_for_identity(SETUP)
                .to_string(),
        },
        account: account.clone(),
    };
    let builder = roster_builder(meerkat_mob::MobId::from(MOB), directory.path(), "gpt-5.4")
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
    let member = async |name: &str| {
        let id = roster
            .status(&AgentIdentity::parse(name).unwrap())
            .await
            .unwrap()
            .session_id
            .unwrap();
        bootstrap_settled(service.as_ref(), &id).await;
        let events =
            meerkat_mob::MobSessionService::subscribe_session_events(service.as_ref(), &id)
                .await
                .unwrap();
        (id, events)
    };
    let (reader, mut events) = member(SETUP).await;
    let (sibling, mut other) = member(OTHER).await;
    assert_ne!(reader, sibling);
    let app = runtime.build_reference_app_router(decisions());
    let operator = bearer(OPERATOR);
    let turn =
        async |name: &str, prompt: &str, key: &str, events: &mut EventStream, answer: &str| {
            let (_, accepted) = rpc(
                &app,
                Some(&operator),
                "meta/console/send",
                send(name, prompt, key),
            )
            .await;
            assert!(accepted.get("error").is_none(), "{accepted}");
            completed(events, answer).await;
        };
    turn(SETUP, READ, "read", &mut events, "Friday").await;
    turn(OTHER, BORROW, "borrow", &mut other, UNKNOWN_TOOL_ANSWER).await;
    account.lock().unwrap().revoked = true;
    turn(SETUP, RETRY, "retry", &mut events, UNKNOWN_TOOL_ANSWER).await;
    assert_eq!(account.lock().unwrap().reads, [reader]);
    assert!(
        timeout(BOUND, Box::pin(runtime.shutdown()))
            .await
            .unwrap()
            .cleanup_completed()
    );
}
