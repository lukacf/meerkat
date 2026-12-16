//! Run the exported team unchanged on two fresh Meta hosts over one state
//! directory. The read-only profile permits in-memory proposals. Session
//! history survives a restart, but those proposals must be made again.

use super::*;
use meerkat_connect::{
    embedded::{PendingRead, PreparedRead, ReadIntent, ReadResolver, ReviewDecision},
    meta::ReadPlanHook,
    portable::PortableTeam,
};
use meerkat_core::{SessionId, ToolDef, ToolDispatchContext};
use std::path::Path;

const TEAM: &[u8] = include_bytes!("../fixtures/portable/team.json");
const PROJECT: &str = "launch-brief";
const MEMBER: &str = "researcher:main";
const ASK: &str = "Check the launch channel and request the decision document.";
const AGAIN: &str = "Request the decision document again.";
const FINISH: &str = "Complete the brief using the approved document.";

#[derive(Clone, Default)]
struct Account {
    reads: Arc<Mutex<Vec<&'static str>>>,
}

impl ReadResolver for Account {
    fn required(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.project.as_str(), PROJECT);
        assert_eq!(intent.member.as_str(), MEMBER);
        assert_eq!(intent.access.operation.as_str(), "messages.history");
        assert_eq!(intent.access.resource.as_str(), "launch-channel");
        assert_eq!(intent.purpose.as_str(), "weekly-summary");
        Some(Arc::new(Read {
            account: self.clone(),
            session: intent.session.clone(),
            name: "launch_history",
        }))
    }

    fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.project.as_str(), PROJECT);
        assert_eq!(intent.member.as_str(), MEMBER);
        assert_eq!(intent.access.operation.as_str(), "documents.read");
        assert_eq!(intent.access.resource.as_str(), "project-documents");
        assert_eq!(intent.purpose.as_str(), "decision-context");
        Some(Arc::new(Read {
            account: self.clone(),
            session: intent.session.clone(),
            name: "launch_decision",
        }))
    }
}

struct Read {
    account: Account,
    session: SessionId,
    name: &'static str,
}

#[async_trait]
impl PreparedRead for Read {
    fn definition(&self) -> ToolDef {
        ToolDef::new(
            self.name,
            "Read this launch record",
            json!({
                "type":"object", "properties":{}, "additionalProperties":false
            }),
        )
    }

    fn current_revision(&self) -> Option<u64> {
        Some(7)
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
        assert!(self.permits(context) && context.read_only_execution_required());
        assert_eq!(revision, 7);
        assert_eq!(call.name, self.name);
        assert_eq!(call.parse_args::<Value>().unwrap(), json!({}));
        self.account.reads.lock().unwrap().push(self.name);
        Ok(match call.name {
            "launch_history" => json!({"message":"See the launch decision."}),
            "launch_decision" => json!({"day":"Friday"}),
            _ => unreachable!(),
        })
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
                    results.iter().find(|r| r.tool_use_id == id).map(|r| {
                        assert!(!r.is_error, "{r:?}");
                        serde_json::from_str::<Value>(&r.text_content()).unwrap()
                    })
                }
                _ => None,
            })
        };
        assert!(offered("launch_history") && offered("tools_request"));
        assert_eq!(offered("launch_decision"), prompt.contains(FINISH));
        if prompt.contains(ASK) && result("history").is_none() {
            return response_events(request, Some(("history", "launch_history", json!({}))), "");
        }
        // The second host still sees the result of the first host's read.
        assert_eq!(
            result("history").unwrap()["message"],
            "See the launch decision."
        );
        if prompt.contains(FINISH) {
            if let Some(doc) = result("document") {
                assert_eq!(doc["day"], "Friday");
                return response_events(request, None, "Launch is Friday.");
            }
            return response_events(
                request,
                Some(("document", "launch_decision", json!({}))),
                "",
            );
        }
        let id = if prompt.contains(AGAIN) {
            assert_eq!(result("first").unwrap()["status"], "pending_review");
            "second"
        } else {
            assert!(prompt.contains(ASK));
            "first"
        };
        if let Some(receipt) = result(id) {
            assert_eq!(receipt["status"], "pending_review");
            return response_events(request, None, "Waiting for review.");
        }
        let args = json!({"operation":"documents.read","resource":"project-documents"});
        response_events(request, Some((id, "tools_request", args)), "")
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

async fn run_host(directory: &Path, previous: Option<PendingRead>) -> PendingRead {
    let team = PortableTeam::parse(PROJECT, TEAM).unwrap();
    assert!(team.edges.is_empty());
    let account = Arc::new(Account::default());
    let observed = Arc::new(Mutex::new(None));
    let seen = observed.clone();
    let hook = ReadPlanHook::new(
        team.definition.id.clone(),
        &team.roster,
        team.plan,
        account.clone(),
        move |identity, session, handle| {
            assert_eq!(identity.as_str(), MEMBER);
            *seen.lock().unwrap() = Some((session.clone(), handle));
        },
    )
    .unwrap();
    let builder = UnifiedRuntime::builder()
        .definition(team.definition)
        .persistent_state(directory)
        .continuity_from_state_dir(directory)
        .await
        .unwrap()
        .roster_provider(Arc::new(MutableRosterProvider::new(team.roster)))
        .session_hook(Arc::new(hook))
        .default_llm_client(Arc::new(Model))
        .module_config(MetaConfig {
            modules: vec![],
            discovery: DiscoverySpec {
                namespace: PROJECT.into(),
                modules: vec![],
            },
            pre_spawn: vec![],
        });
    let runtime = timeout(BOUND, Box::pin(builder.build()))
        .await
        .unwrap()
        .unwrap();
    let identities = runtime.identity_runtime().unwrap();
    let (status, timed_out) = identities.wait_identity_bootstrap_terminal(BOUND).await;
    assert!(!timed_out && status.ready, "{status:?}");
    let entry = team.entrypoint;
    let turn = async |text: &str| {
        let input = meerkat_core::ContentInput::Text(text.to_owned());
        timeout(
            BOUND,
            Box::pin(identities.send_awaiting_commit(&entry, &input)),
        )
        .await
        .unwrap()
        .unwrap();
    };
    turn(if previous.is_some() { AGAIN } else { ASK }).await;
    let (session, handle) = observed.lock().unwrap().clone().unwrap();
    assert_eq!(
        identities.status(&entry).await.unwrap().session_id.as_ref(),
        Some(&session)
    );
    let leaf = handle.upgrade().unwrap();
    let [pending]: [_; 1] = leaf.pending_reviews().try_into().unwrap();
    assert_eq!(pending.session, session);
    if let Some(stale) = previous {
        assert_eq!(pending.session, stale.session);
        assert_ne!(pending.request_id, stale.request_id);
        let decision = ReviewDecision::Approve { revision: 7 };
        assert!(!leaf.settle_review(&stale, decision));
        assert!(leaf.settle_review(&pending, decision));
        turn(FINISH).await;
        assert_eq!(*account.reads.lock().unwrap(), ["launch_decision"]);
    } else {
        assert_eq!(*account.reads.lock().unwrap(), ["launch_history"]);
    }
    drop(leaf);
    drop(identities);
    assert!(
        timeout(BOUND, Box::pin(runtime.shutdown()))
            .await
            .unwrap()
            .cleanup_completed()
    );
    pending
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn portable_team_resumes_the_same_member_and_requires_fresh_review() {
    let directory = tempfile::tempdir().unwrap();
    let first = Box::pin(run_host(directory.path(), None)).await;
    Box::pin(run_host(directory.path(), Some(first))).await;
}
