//! Run the exported team unchanged on two fresh Meta hosts over one state
//! directory. The read-only profile permits in-memory proposals. Session
//! history survives a restart, but those proposals must be made again.

use super::*;
use meerkat_connect::{
    embedded::{Id, PendingRead, ReviewDecision, ServiceAccess, SnapshotCatalog, SnapshotScope},
    meta::ReadPlanHook,
    portable::{
        PortableTeam,
        selection::{ContentDigest, TeamSelector},
    },
};
use std::{num::NonZeroU64, path::Path};

const TEAM: &[u8] = include_bytes!("../fixtures/portable/team.json");
const PROJECT: &str = "launch-brief";
const MEMBER: &str = "researcher:main";
const ASK: &str = "Check the launch channel and request the decision document.";
const AGAIN: &str = "Request the decision document again.";
const FINISH: &str = "Complete the brief using the approved document.";

// The destination selects these records independently of the exported team.
// This single-user host checks that the runtime enforces read-only execution.
fn destination() -> (SnapshotCatalog, SnapshotScope) {
    let mut catalog = SnapshotCatalog::default();
    let scope = |operation: &str, resource: &str, purpose: &str, operator_reviewed| SnapshotScope {
        project: Id::new(PROJECT).unwrap(),
        member: Id::new(MEMBER).unwrap(),
        access: ServiceAccess {
            operation: Id::new(operation).unwrap(),
            resource: Id::new(resource).unwrap(),
        },
        purpose: Id::new(purpose).unwrap(),
        operator_reviewed,
    };
    catalog
        .insert(
            scope(
                "messages.history",
                "launch-channel",
                "weekly-summary",
                false,
            ),
            "launch_history",
            "Read the launch channel",
            NonZeroU64::new(3).unwrap(),
            json!({"message":"See the launch decision."}),
            |context| context.read_only_execution_required(),
        )
        .unwrap();
    let document = scope(
        "documents.read",
        "project-documents",
        "decision-context",
        true,
    );
    catalog
        .insert(
            document.clone(),
            "launch_decision",
            "Read the launch decision",
            NonZeroU64::new(7).unwrap(),
            json!({"day":"Friday"}),
            |context| context.read_only_execution_required(),
        )
        .unwrap();
    (catalog, document)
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
    let (catalog, document) = destination();
    let store = toolkit_store::SqliteStore::open(directory.join("selection.sqlite")).unwrap();
    let selector = TeamSelector::new(&store, "demo", PROJECT).unwrap();
    // Supplied by the destination's review, independently of the incoming bytes.
    let digest =
        ContentDigest::parse("705e7373d5bc8b44ca96e5112e65637e036187ec03d062d28ddc3bad10a477d9")
            .unwrap();
    let ready = async |team: &PortableTeam| {
        team.edges.is_empty()
            && team.roster.len() == 1
            && team.entrypoint.as_str() == MEMBER
            && team
                .plan
                .requirements()
                .unwrap()
                .all(|row| catalog.contains(&row))
    };
    if previous.is_none() {
        selector.activate(None, &digest, TEAM, ready).await.unwrap();
    }
    // First boot and restart both revalidate the selected bytes and current bindings.
    let (_, team) = selector.recover(1, &digest, TEAM, ready).await.unwrap();
    let account = Arc::new(catalog);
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
        assert!(account.revoke(&document));
        assert!(
            leaf.tools()
                .iter()
                .all(|tool| tool.name != "launch_decision")
        );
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
