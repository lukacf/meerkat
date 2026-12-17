//! Run the exported team unchanged on two fresh Meta hosts over one state
//! directory. The resumed session retains its history and needs a Core
//! grant to read the optional document on either host.

use super::*;
use meerkat_connect::{
    embedded::{Id, ServiceAccess, SnapshotCatalog, SnapshotScope},
    portable::{
        PortableTeam,
        host::HostReads,
        selection::{ContentDigest, TeamSelector},
    },
};
use meerkat_core::{SessionId, TOOL_GRANT_REQUIRED_CODE, tool_grant::TOOL_GRANT_REVOKED_CODE};
use std::{num::NonZeroU64, path::Path, sync::atomic::AtomicBool};

const TEAM: &[u8] = include_bytes!("../fixtures/portable/team.json");
const PROJECT: &str = "launch-brief";
const MEMBER: &str = "researcher:main";
const ASK: &str = "Check the launch channel and decision document.";
const OPEN: &str = "Read the decision after the operator grants access.";
const CLOSED: &str = "Read the decision after the operator withdraws access.";
const AGAIN: &str = "Check the channel and document again.";

// The destination selects these records independently of the exported team.
// This single-user host checks that the runtime enforces read-only execution.
fn destination() -> SnapshotCatalog {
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
            document,
            "launch_decision",
            "Read the launch decision",
            NonZeroU64::new(7).unwrap(),
            json!({"day":"Friday"}),
            |context| context.read_only_execution_required(),
        )
        .unwrap();
    catalog
}

#[derive(Default)]
struct Model {
    observed_refusal: AtomicBool,
    observed_read: AtomicBool,
    observed_revocation: AtomicBool,
}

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
        assert!(offered("launch_history"));
        assert_eq!(offered("launch_decision"), prompt.contains(OPEN));
        assert!(!offered(meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL));
        assert!(request.messages.iter().any(|msg| matches!(msg,
            Message::System(system)
                if system.content.contains("documents.read on project-documents for decision-context")
        )));
        assert!(!offered("tools_request") && !offered("tools_status"));
        let result = |id: &str| {
            request.messages.iter().find_map(|msg| match msg {
                Message::ToolResults { results, .. } => {
                    results.iter().find(|r| r.tool_use_id == id)
                }
                _ => None,
            })
        };
        if prompt.contains(OPEN) || prompt.contains(CLOSED) {
            let allowed = prompt.contains(OPEN);
            let id = if allowed {
                "approved-read"
            } else {
                "revoked-read"
            };
            let Some(record) = result(id) else {
                return response_events(request, Some((id, "launch_decision", json!({}))), "");
            };
            let value: Value = serde_json::from_str(&record.text_content()).unwrap();
            if allowed {
                assert!(!record.is_error);
                assert_eq!(value["day"], "Friday");
                self.observed_read.store(true, Ordering::Relaxed);
            } else {
                assert!(record.is_error);
                assert_eq!(value["data"]["code"], TOOL_GRANT_REVOKED_CODE);
                self.observed_revocation.store(true, Ordering::Relaxed);
            }
            return response_events(request, None, if allowed { "Friday" } else { "Revoked" });
        }
        let check_history = |record: &ToolResult| {
            assert!(!record.is_error);
            assert_eq!(
                serde_json::from_str::<Value>(&record.text_content()).unwrap()["message"],
                "See the launch decision."
            );
        };
        let (history, decision) = if prompt.contains(AGAIN) {
            // This result came from the first host. Use fresh call IDs to
            // ensure that the resumed host also performs both dispatches.
            check_history(result("history").unwrap());
            ("history-again", "decision-again")
        } else {
            assert!(prompt.contains(ASK));
            ("history", "decision")
        };
        let Some(record) = result(history) else {
            return response_events(request, Some((history, "launch_history", json!({}))), "");
        };
        check_history(record);
        // Even a model that guesses the hidden name must hit Core's gate.
        let Some(refusal) = result(decision) else {
            return response_events(request, Some((decision, "launch_decision", json!({}))), "");
        };
        assert!(refusal.is_error);
        let error: Value = serde_json::from_str(&refusal.text_content()).unwrap();
        assert_eq!(error["error"], "policy_denied");
        assert_eq!(error["data"]["code"], TOOL_GRANT_REQUIRED_CODE);
        self.observed_refusal.store(true, Ordering::Relaxed);
        response_events(request, None, "The decision document requires a grant.")
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

// Use the same roster and session owner that booted the imported team.
async fn operator(runtime: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let live = runtime.identity_first_context().unwrap();
    let ctx = meerkat_mobkit::rpc::IdentityFirstContext {
        runtime: live.runtime(),
        roster_provider: live.roster_provider.clone(),
        topology_provider: live.topology_provider.clone(),
        customizer: live.customizer.clone(),
        agent_memory_provider: None,
        mob_definition: None,
        transcript_edit_service: None,
        compaction_floors: None,
    };
    let raw = meerkat_mobkit::handle_unified_rpc_json(
        runtime,
        &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
        BOUND,
        None,
        Some(&ctx),
    )
    .await;
    let answer: Value = serde_json::from_str(&raw).unwrap();
    assert!(answer["error"].is_null(), "{answer:#?}");
    answer["result"].clone()
}

async fn run_host(directory: &Path, previous: Option<&SessionId>) -> SessionId {
    let catalog = destination();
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
    let reads = HostReads::new(Arc::new(catalog));
    let (builder, entry) = team.into_meta_builder(Some(reads)).unwrap();
    let model = Arc::new(Model::default());
    let builder = builder
        .persistent_state(directory)
        .continuity_from_state_dir(directory)
        .await
        .unwrap()
        .default_llm_client(model.clone())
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
    let session = identities.status(&entry).await.unwrap().session_id.unwrap();
    let prompt = if let Some(first) = previous {
        assert_eq!(&session, first);
        AGAIN
    } else {
        ASK
    };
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
    turn(prompt).await;
    assert!(model.observed_refusal.load(Ordering::Relaxed));
    if previous.is_some() {
        let granted = operator(
            &runtime,
            "meta/tool_grants/grant",
            json!({
                "identity":MEMBER,
                "target":{"kind":"tool","name":"launch_decision"},
                "duration_ms":600000,
                "reason":"Review the launch decision"
            }),
        )
        .await;
        assert_eq!(granted["grant"]["status"], "active");
        turn(OPEN).await;
        assert!(model.observed_read.load(Ordering::Relaxed));
        let revoked = operator(
            &runtime,
            "meta/tool_grants/revoke",
            json!({
                "grant_id":granted["grant"]["grant_id"],"reason":"Review complete"
            }),
        )
        .await;
        assert_eq!(revoked["grant"]["status"], "revoked");
        turn(CLOSED).await;
        assert!(model.observed_revocation.load(Ordering::Relaxed));
    }
    drop(identities);
    assert!(
        timeout(BOUND, Box::pin(runtime.shutdown()))
            .await
            .unwrap()
            .cleanup_completed()
    );
    session
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn portable_team_resumes_gated_and_obeys_live_operator_grant_and_revocation() {
    let directory = tempfile::tempdir().unwrap();
    let first = Box::pin(run_host(directory.path(), None)).await;
    Box::pin(run_host(directory.path(), Some(&first))).await;
}
