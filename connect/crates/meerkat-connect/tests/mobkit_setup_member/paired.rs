//! Run the unmodified two-member Forge export. Topology is symmetric,
//! while each member sees and uses its own destination-approved read.

use super::*;
use meerkat_connect::{
    embedded::{Id, ServiceAccess, SnapshotCatalog, SnapshotScope},
    portable::{PortableTeam, host::HostReads},
};
use meerkat_mobkit::member_comms_id::roster_member_id_for_identity;
use std::num::NonZeroU64;

const PROJECT: &str = "launch-desk";
const RESEARCH: &str = "research:main";
const EDITOR: &str = "editor:main";
const HISTORY: &str = "launch_history";
const CALENDAR: &str = "release_calendar";

fn destination() -> SnapshotCatalog {
    let mut catalog = SnapshotCatalog::default();
    for (member, operation, resource, purpose, name, value) in [
        (
            RESEARCH,
            "messages.history",
            "launch-channel",
            "collect-updates",
            HISTORY,
            "Go ahead",
        ),
        (
            EDITOR,
            "documents.read",
            "release-calendar",
            "check-dates",
            CALENDAR,
            "Friday",
        ),
    ] {
        let scope = SnapshotScope {
            project: Id::new(PROJECT).unwrap(),
            member: Id::new(member).unwrap(),
            access: ServiceAccess {
                operation: Id::new(operation).unwrap(),
                resource: Id::new(resource).unwrap(),
            },
            purpose: Id::new(purpose).unwrap(),
            operator_reviewed: false,
        };
        catalog
            .insert(
                scope,
                name,
                resource,
                NonZeroU64::MIN,
                json!({"value":value}),
                |context| context.read_only_execution_required(),
            )
            .unwrap();
    }
    catalog
}

#[derive(Default)]
struct Model(Mutex<BTreeSet<&'static str>>);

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
        let (own, other, expected) = if prompt.contains("discussion") {
            (HISTORY, CALENDAR, "Go ahead")
        } else {
            assert!(prompt.contains("calendar"));
            (CALENDAR, HISTORY, "Friday")
        };
        let offered = |name: &str| request.tools.iter().any(|tool| tool.name == name);
        assert!(offered(own) && !offered(other) && !offered("tools_request"));
        for message in &request.messages {
            if let Message::ToolResults { results, .. } = message {
                let result = results.iter().find(|r| r.tool_use_id == own).unwrap();
                assert!(!result.is_error);
                assert_eq!(
                    serde_json::from_str::<Value>(&result.text_content()).unwrap()["value"],
                    expected
                );
                self.0.lock().unwrap().insert(own);
                return response_events(request, None, expected);
            }
        }
        response_events(request, Some((own, own, json!({}))), "")
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paired_team_wires_peers_without_sharing_their_reads() {
    let team =
        PortableTeam::parse(PROJECT, include_bytes!("../fixtures/portable/paired.json")).unwrap();
    let model = Arc::new(Model::default());
    let reads = HostReads::new(Arc::new(destination()), |_, _, _| {});
    let (builder, entry) = team.into_meta_builder(Some(reads)).unwrap();
    assert_eq!(entry.as_str(), RESEARCH);
    let directory = tempfile::tempdir().unwrap();
    let builder = builder
        .persistent_state(directory.path())
        .continuity_from_state_dir(directory.path())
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

    let members = runtime.mob_handle().list_members().await;
    assert_eq!(members.len(), 2);
    for (id, peer) in [(RESEARCH, EDITOR), (EDITOR, RESEARCH)] {
        let member = members
            .iter()
            .find(|m| m.agent_identity == roster_member_id_for_identity(id))
            .unwrap();
        assert_eq!(
            member.wired_to,
            BTreeSet::from([roster_member_id_for_identity(peer)])
        );
    }
    for (member, prompt) in [
        (entry, "Check the discussion."),
        (AgentIdentity::parse(EDITOR).unwrap(), "Check the calendar."),
    ] {
        let input = meerkat_core::ContentInput::Text(prompt.to_owned());
        timeout(
            BOUND,
            Box::pin(identities.send_awaiting_commit(&member, &input)),
        )
        .await
        .unwrap()
        .unwrap();
    }
    assert_eq!(
        *model.0.lock().unwrap(),
        BTreeSet::from([HISTORY, CALENDAR])
    );
    drop(identities);
    assert!(
        timeout(BOUND, Box::pin(runtime.shutdown()))
            .await
            .unwrap()
            .cleanup_completed()
    );
}
