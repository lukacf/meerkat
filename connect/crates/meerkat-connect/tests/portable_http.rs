//! Run the unmodified Forge team with a required local snapshot and a
//! grant-gated HTTP read. Only the model and loopback service are scripted.
#![cfg(unix)]

#[path = "portable_http/preparation.rs"]
mod preparation;

#[path = "portable_http/startup.rs"]
mod startup;

#[path = "portable_http/flow.rs"]
mod flow;

#[path = "portable_http/local.rs"]
mod local;

use async_trait::async_trait;
use meerkat::{
    HostAuthService, HostMcpAuthPhase, LlmClient, LlmError, LlmEvent, LlmRequest,
    McpOAuthLoopbackBegin, TokenStoreBackend,
    test_fixtures::mcp_oauth::{
        ECHO_REPLY, ISSUED_SECRET_CANARIES, McpOAuthFixture, SUBJECT, follow_authorize_url,
    },
};
use meerkat_connect::{
    embedded::{Id, ServiceAccess, SnapshotCatalog, SnapshotScope},
    fixed_http_read::FixedHttpRead,
    portable::{
        PortableTeam,
        destination::{DestinationError, DestinationReads, HttpBinding},
        host::HostReads,
    },
};
use meerkat_core::{
    McpServerConfig, Message, Provider, TOOL_GRANT_REVOKED_CODE,
    mcp_config::{McpServerAccess, McpTransportConfig},
    tool_grant::{REQUEST_TOOL_GRANT_TOOL, ToolGrantTarget},
};
use meerkat_mobkit::{DiscoverySpec, MetaConfig, UnifiedRuntime, rpc::IdentityFirstContext};
use serde_json::{Value, json};
use std::{collections::BTreeSet, num::NonZeroU64, sync::Arc, time::Duration};
use tokio::time::timeout;

const PROJECT: &str = "launch-brief";
const MEMBER: &str = "researcher:main";
const SERVER: &str = "documents";
const DECISION: &str = "launch_decision";
const HISTORY: &str = "launch_history";
const ASK: &str = "What access is missing?";
const REQUEST: &str = "Please review documents.read on project-documents for decision-context.";
const OPEN: &str = "Read the launch discussion and decision.";
const CLOSED: &str = "Try the decision again after revocation.";
const BOUND: Duration = Duration::from_secs(45);

#[tokio::test]
async fn embedded_snapshots_apply_the_hosts_policy_to_each_scope_and_session() {
    use meerkat_connect::embedded::{ReadIntent, ReadResolver};
    use meerkat_core::{SessionId, ToolCallView, ToolDispatchContext};

    let team = PortableTeam::parse(PROJECT, include_bytes!("fixtures/portable/team.json")).unwrap();
    let approved = SessionId::new();
    let caller = approved.clone();
    let destination = DestinationReads::parse(
        &team,
        Some(include_bytes!(
            "../examples/portable_team/launch-brief.history.json"
        )),
        [include_bytes!("../examples/portable_team/launch-brief.decision.json").as_slice()],
        move |scope, context| {
            scope.purpose.as_str() == "weekly-summary"
                && context.origin_session_id() == Some(&caller)
        },
    )
    .unwrap();
    let catalog = destination.snapshots();
    let mut retained = None;
    let args = serde_json::value::to_raw_value(&json!({})).unwrap();
    for session in [approved.clone(), SessionId::new()] {
        let context = ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
        for row in team.plan.requirements().unwrap() {
            let intent = ReadIntent {
                session: &session,
                project: row.project,
                member: row.member,
                access: row.access,
                purpose: row.purpose,
            };
            let read = if row.operator_reviewed {
                catalog.operator_reviewed(intent)
            } else {
                catalog.required(intent)
            }
            .unwrap();
            let allowed = session == approved && !row.operator_reviewed;
            assert_eq!(read.permits(&context), allowed);
            let name = read.definition().name;
            let revision = read.current_revision().unwrap();
            let call = ToolCallView {
                id: "local",
                name: name.as_str(),
                args: &args,
            };
            let result = read.read(revision, call, &context).await;
            if allowed {
                assert_eq!(result.unwrap()["messages"].as_array().unwrap().len(), 2);
                let scope = SnapshotScope {
                    project: row.project.clone(),
                    member: row.member.clone(),
                    access: row.access.clone(),
                    purpose: row.purpose.clone(),
                    operator_reviewed: row.operator_reviewed,
                };
                retained = Some((scope, read, revision));
            } else {
                assert!(result.is_err());
            }
        }
    }

    let reads = destination.host_reads(None).unwrap();
    let prepared = team.prepare_meta(Some(reads)).unwrap();
    assert_eq!(prepared.optional_reads.len(), 1);
    assert_eq!(
        prepared.optional_reads[0].target(),
        ToolGrantTarget::Tool {
            name: DECISION.into()
        }
    );

    // The prepared member still uses this catalog. Even a handle resolved
    // before withdrawal cannot return the local record again.
    let (scope, read, revision) = retained.unwrap();
    assert!(catalog.revoke(&scope));
    let context = ToolDispatchContext::default().with_runtime_identity(approved, None);
    let call = ToolCallView {
        id: "after",
        name: "launch_history",
        args: &args,
    };
    assert!(read.read(revision, call, &context).await.is_err());
}

#[tokio::test]
async fn embedded_http_destination_requires_a_resolver_and_preserves_the_reviewed_route() {
    let team = PortableTeam::parse(PROJECT, include_bytes!("fixtures/portable/team.json")).unwrap();
    let destination = DestinationReads::parse(
        &team,
        Some(include_bytes!(
            "../examples/portable_team/launch-brief.destination.json"
        )),
        [],
        |_, context| context.read_only_execution_required(),
    )
    .unwrap();
    assert!(matches!(
        destination.host_reads(None),
        Err(DestinationError::MissingResolver)
    ));
    let server = Id::new("launch-documents").unwrap();
    let HttpBinding { member, read } = &destination.http_reads()[&server];
    assert_eq!(member.as_str(), MEMBER);
    assert_eq!(read.server().tool_names["read_launch_decision"], DECISION);

    let auth = HostAuthService::new(
        TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .unwrap(),
        meerkat_runtime::MeerkatMachine::ephemeral().provider_auth_runtime_authority(),
    )
    .with_mcp_realm(meerkat_core::mob_realm_id(PROJECT).unwrap());
    let resolver = Arc::new(auth.mcp_oauth_authority().unwrap());
    let reads = destination.host_reads(Some(resolver)).unwrap();
    let prepared = team.prepare_meta(Some(reads)).unwrap();
    assert!(prepared.unconfigured_reads.is_empty());
    assert_eq!(prepared.optional_reads.len(), 1);
    let row = &prepared.optional_reads[0];
    assert_eq!(row.identity.as_str(), MEMBER);
    assert_eq!(row.operation.as_str(), "documents.read");
    assert_eq!(row.resource.as_str(), "project-documents");
    assert_eq!(row.purpose.as_str(), "decision-context");
    assert_eq!(
        row.target(),
        ToolGrantTarget::McpServer {
            server: server.to_string(),
            tools: Some(BTreeSet::from([DECISION.into()])),
        }
    );
}

fn history(project: &str) -> SnapshotCatalog {
    let mut catalog = SnapshotCatalog::default();
    catalog
        .insert(
            SnapshotScope {
                project: Id::new(project).unwrap(),
                member: Id::new(MEMBER).unwrap(),
                access: ServiceAccess {
                    operation: Id::new("messages.history").unwrap(),
                    resource: Id::new("launch-channel").unwrap(),
                },
                purpose: Id::new("weekly-summary").unwrap(),
                operator_reviewed: false,
            },
            HISTORY,
            "Read the launch channel",
            NonZeroU64::MIN,
            json!({"message": "Check the launch decision."}),
            |context| context.read_only_execution_required(),
        )
        .unwrap();
    catalog
}

fn document(peer: &McpOAuthFixture) -> FixedHttpRead {
    scoped_document(peer, SERVER, DECISION, "project-documents")
}

fn scoped_document(
    peer: &McpOAuthFixture,
    name: &str,
    alias: &str,
    resource: &str,
) -> FixedHttpRead {
    let mut server = McpServerConfig::streamable_http(name, peer.mcp_url(), Default::default());
    let McpTransportConfig::Http(http) = &mut server.transport else {
        unreachable!()
    };
    http.oauth_account = Some(SUBJECT.into());
    server.access = Some(McpServerAccess::allowing(["echo"]));
    server.tool_names.insert("echo".into(), alias.into());
    FixedHttpRead::reviewed(
        server,
        ServiceAccess {
            operation: Id::new("documents.read").unwrap(),
            resource: Id::new(resource).unwrap(),
        },
        Id::new("decision-context").unwrap(),
        Duration::from_secs(600),
    )
    .unwrap()
}

struct Model {
    expect_prior_turn: bool,
    has_history: bool,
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
            .find_map(|m| match m {
                Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .unwrap();
        let open = prompt.contains(OPEN);
        let asking = prompt.contains(ASK);
        assert!(open || asking || prompt.contains(CLOSED));
        let offered = |name: &str| request.tools.iter().any(|t| t.name == name);
        assert_eq!(offered(HISTORY), self.has_history);
        assert_eq!(offered(DECISION), open);
        assert!(!offered("meeting_notes"));
        assert!(!offered("echo") && !offered(REQUEST_TOOL_GRANT_TOOL));
        let transcript = serde_json::to_string(&request.messages).unwrap();
        if open && self.expect_prior_turn {
            assert!(
                transcript.contains(REQUEST),
                "missing original request on resume"
            );
        }
        for secret in ISSUED_SECRET_CANARIES {
            assert!(!transcript.contains(secret));
        }
        let result = |id: &str| {
            request.messages.iter().find_map(|msg| match msg {
                Message::ToolResults { results, .. } => {
                    results.iter().find(|r| r.tool_use_id == id)
                }
                _ => None,
            })
        };
        let call = |id: &str, name: &str| LlmEvent::ToolCallComplete {
            id: id.into(),
            name: name.into(),
            args: json!({}),
            meta: None,
        };
        // Reuse the published name after revocation even though the tool is
        // hidden, so the dispatch check and the model's tool list are both tested.
        let id = if open {
            "read-document"
        } else {
            "revoked-document"
        };
        let event = if asking {
            assert!(
                transcript.contains("documents.read on project-documents for decision-context")
            );
            LlmEvent::TextDelta {
                delta: REQUEST.into(),
                meta: None,
            }
        } else if let Some(record) = result(id) {
            let text = record.text_content();
            let reply = if open {
                assert!(!record.is_error, "{text}");
                assert!(text.contains(ECHO_REPLY), "{text}");
                ECHO_REPLY
            } else {
                assert!(record.is_error);
                let refusal: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(refusal["data"]["code"], TOOL_GRANT_REVOKED_CODE);
                "Revoked"
            };
            LlmEvent::TextDelta {
                delta: reply.into(),
                meta: None,
            }
        } else if !self.has_history {
            call(id, DECISION)
        } else if let Some(record) = result("read-channel") {
            assert!(!record.is_error);
            assert!(record.text_content().contains("Check the launch decision."));
            call(id, DECISION)
        } else {
            call("read-channel", HISTORY)
        };
        let stop = if matches!(event, LlmEvent::ToolCallComplete { .. }) {
            meerkat::StopReason::ToolUse
        } else {
            meerkat::StopReason::EndTurn
        };
        Box::pin(futures_util::stream::iter([
            Ok(event),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: meerkat::LlmDoneOutcome::success(stop),
            }),
        ]))
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

async fn rpc(runtime: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let live = runtime.identity_first_context().unwrap();
    let context = IdentityFirstContext {
        runtime: live.runtime(),
        roster_provider: live.roster_provider.clone(),
        topology_provider: live.topology_provider.clone(),
        customizer: live.customizer.clone(),
        agent_memory_provider: None,
        mob_definition: Some(runtime.mob_handle().definition().clone()),
        transcript_edit_service: None,
        compaction_floors: None,
    };
    let raw = meerkat_mobkit::handle_unified_rpc_json(
        runtime,
        &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
        BOUND,
        None,
        Some(&context),
    )
    .await;
    let answer: Value = serde_json::from_str(&raw).unwrap();
    assert!(answer["error"].is_null(), "{answer:#?}");
    answer["result"].clone()
}

async fn turn(runtime: &UnifiedRuntime, prompt: &str, expected: &str) {
    let sent = rpc(
        runtime,
        "meta/send",
        json!({
            "identity":MEMBER, "content":prompt, "track_turn":true
        }),
    )
    .await;
    let turn = rpc(
        runtime,
        "meta/wait_for_turn",
        json!({
            "identity":MEMBER, "ticket":sent["turn"]["ticket"], "timeout_ms":30000
        }),
    )
    .await;
    assert_eq!(turn["state"], "completed", "{turn:#?}");
    assert_eq!(turn["identity"], MEMBER);
    assert_eq!(turn["output"], expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn portable_member_uses_reviewed_http_read_only_while_granted() {
    run_team(Timing::BeforeDelivery).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_member_can_request_a_read_and_resume_after_the_native_rebuild() {
    run_team(Timing::Running).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_only_member_resumes_with_the_original_session_and_grant() {
    run_team(Timing::Restart).await;
}

enum Timing {
    BeforeDelivery,
    Running,
    Restart,
}

// Drop the old runtime to release its topology lock before opening the same directory.
async fn stop(runtime: UnifiedRuntime) {
    assert!(
        timeout(BOUND, Box::pin(runtime.shutdown()))
            .await
            .unwrap()
            .cleanup_completed()
    );
}

async fn run_team(timing: Timing) {
    // The process-wide comms registry addresses the supervisor by project.
    // Give concurrently running teams different identities.
    let project = match timing {
        Timing::BeforeDelivery => PROJECT,
        Timing::Running => "launch-live",
        Timing::Restart => "launch-restart",
    };
    let already_running = !matches!(timing, Timing::BeforeDelivery);
    let has_history = !matches!(timing, Timing::Restart);
    let sibling = if matches!(timing, Timing::Running) {
        Some(McpOAuthFixture::spawn().await.unwrap())
    } else {
        None
    };
    let mut export = include_str!("fixtures/portable/team.json").replace(PROJECT, project);
    if !has_history || sibling.is_some() {
        let mut team: Value = serde_json::from_str(&export).unwrap();
        if !has_history {
            team["requirements"]["needs"] = json!([]);
        }
        if sibling.is_some() {
            let rows = team["requirements"]["may_request"].as_array_mut().unwrap();
            let mut extra = rows[0].clone();
            extra["resource"] = json!("meeting-notes");
            rows.push(extra);
        }
        export = team.to_string();
    }
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let read = Arc::new(document(&peer));
    let machine = meerkat_runtime::MeerkatMachine::ephemeral();
    let auth = HostAuthService::new(
        TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .unwrap(),
        machine.provider_auth_runtime_authority(),
    )
    .with_mcp_realm(meerkat_core::mob_realm_id(project).unwrap());
    assert_eq!(
        auth.mcp_status(read.identity()).await.unwrap().phase,
        HostMcpAuthPhase::AuthorizationRequired
    );
    let before_login = peer.request_paths();

    let dir = tempfile::tempdir().unwrap();
    let boot = async || {
        let team = PortableTeam::parse(project, export.as_bytes()).unwrap();
        let local = if has_history {
            history(project)
        } else {
            SnapshotCatalog::default()
        };
        let resolver = Arc::new(auth.mcp_oauth_authority().unwrap());
        let mut reads = HostReads::new(Arc::new(local)).with_http_read(
            Id::new(project).unwrap(),
            Id::new(MEMBER).unwrap(),
            read.clone(),
            resolver.clone(),
        );
        if let Some(peer) = &sibling {
            reads = reads.with_http_read(
                Id::new(project).unwrap(),
                Id::new(MEMBER).unwrap(),
                Arc::new(scoped_document(
                    peer,
                    "notes",
                    "meeting_notes",
                    "meeting-notes",
                )),
                resolver,
            );
        }
        let prepared = team.prepare_meta(Some(reads)).unwrap();
        assert_eq!(prepared.entrypoint.as_str(), MEMBER);
        assert_eq!(
            prepared.optional_reads.len(),
            1 + usize::from(sibling.is_some())
        );
        let row = prepared
            .optional_reads
            .iter()
            .find(|r| r.name.as_str() == DECISION)
            .unwrap();
        assert_eq!(row.identity.as_str(), MEMBER);
        assert_eq!(row.operation.as_str(), "documents.read");
        assert_eq!(row.resource.as_str(), "project-documents");
        assert_eq!(row.purpose.as_str(), "decision-context");
        let target = row.target();
        assert_eq!(
            target,
            ToolGrantTarget::McpServer {
                server: SERVER.into(),
                tools: Some(BTreeSet::from([DECISION.into()])),
            }
        );

        let builder = prepared
            .builder
            .session_identity_config_root(dir.path())
            .persistent_state(dir.path())
            .continuity_from_state_dir(dir.path())
            .await
            .unwrap()
            .default_llm_client(Arc::new(Model {
                expect_prior_turn: already_running,
                has_history,
            }))
            .module_config(MetaConfig {
                modules: vec![],
                discovery: DiscoverySpec {
                    namespace: project.into(),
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
        drop(identities);
        (runtime, target)
    };
    let (mut runtime, target) = Box::pin(boot()).await;

    let identity = json!({"identity":MEMBER});
    let previous = if already_running {
        turn(&runtime, ASK, REQUEST).await;
        let status = rpc(&runtime, "meta/status_identity", identity.clone()).await;
        let listed = rpc(&runtime, "meta/tool_grants/list", identity.clone()).await;
        assert_eq!(listed["grants"], json!([]));
        assert!(status["session_id"].is_string());
        assert_eq!(peer.request_paths(), before_login);
        assert_eq!(
            listed["gate"]["next_build"]["gated"]["mcp_servers"],
            if sibling.is_some() {
                json!([SERVER, "notes"])
            } else {
                json!([SERVER])
            }
        );
        Some(status)
    } else {
        None
    };
    let McpOAuthLoopbackBegin::Started(login) = auth
        .mcp_begin_loopback_login(read.identity(), None)
        .await
        .unwrap()
    else {
        panic!("expected a fresh fixture login")
    };
    follow_authorize_url(&login.start().authorize_url)
        .await
        .unwrap();
    login.complete(Duration::from_secs(10)).await.unwrap();
    assert_eq!(
        auth.mcp_status(read.identity()).await.unwrap().phase,
        HostMcpAuthPhase::Authorized
    );
    let after_login = peer.request_paths();

    assert_eq!(
        rpc(&runtime, "meta/tool_grants/list", identity.clone()).await["grants"],
        json!([])
    );
    // Only an operator action on Meta issues the reviewed grant.
    let receipt = rpc(
        &runtime,
        "meta/tool_grants/grant",
        json!({
            "identity":MEMBER, "target":target, "duration_ms":600000,
            "reason":"Check the launch decision"
        }),
    )
    .await;
    assert_eq!(receipt["grant"]["status"], "active");
    assert_eq!(receipt["grant"]["target"], json!(target));
    assert_eq!(receipt["applies"], "at_next_build");
    assert_eq!(peer.request_paths(), after_login);
    match timing {
        Timing::BeforeDelivery => (),
        Timing::Running => {
            let rebuilt = rpc(&runtime, "meta/respawn", identity.clone()).await;
            assert_eq!(
                rebuilt["session_id"],
                previous.as_ref().unwrap()["session_id"]
            );
        }
        Timing::Restart => {
            stop(runtime).await;
            let (fresh, recovered) = Box::pin(boot()).await;
            assert_eq!(recovered, target);
            runtime = fresh;
            let list = rpc(&runtime, "meta/tool_grants/list", identity.clone()).await;
            let grants = list["grants"].as_array().unwrap();
            assert_eq!(grants.len(), 1);
            assert!(receipt["grant"]["grant_id"].is_string());
            assert_eq!(grants[0]["grant_id"], receipt["grant"]["grant_id"]);
            assert_eq!(grants[0]["status"], "active");
        }
    }
    turn(&runtime, OPEN, ECHO_REPLY).await;
    if let Some(status) = &previous {
        let current = rpc(&runtime, "meta/status_identity", identity.clone()).await;
        assert_eq!(current["session_id"], status["session_id"]);
    }
    let after_read = peer.request_paths();
    assert!(after_read.len() > after_login.len());

    let revoked = rpc(
        &runtime,
        "meta/tool_grants/revoke",
        json!({
            "grant_id":receipt["grant"]["grant_id"], "reason":"Review complete"
        }),
    )
    .await;
    assert_eq!(revoked["grant"]["status"], "revoked");
    turn(&runtime, CLOSED, "Revoked").await;
    assert_eq!(peer.request_paths(), after_read);
    if let Some(peer) = &sibling {
        assert!(
            peer.request_paths().is_empty(),
            "ungranted server was contacted"
        );
    }
    assert_eq!(
        auth.mcp_status(read.identity()).await.unwrap().phase,
        HostMcpAuthPhase::Authorized
    );
    stop(runtime).await;
    if matches!(timing, Timing::Restart) {
        // A saved transcript with a successful read cannot reopen the server.
        let (fresh, _) = Box::pin(boot()).await;
        let listed = rpc(&fresh, "meta/tool_grants/list", identity.clone()).await;
        assert!(
            !listed["grants"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["status"] == "active")
        );
        turn(&fresh, ASK, REQUEST).await;
        let status = rpc(&fresh, "meta/status_identity", identity).await;
        assert_eq!(status["session_id"], previous.unwrap()["session_id"]);
        assert_eq!(peer.request_paths(), after_read);
        stop(fresh).await;
    }
}

#[tokio::test]
async fn a_dormant_server_reserves_its_name_even_before_login() {
    use meerkat_connect::embedded::RegistrationError;
    use meerkat_core::service::SessionBuildOptions;
    let team = PortableTeam::parse(PROJECT, include_bytes!("fixtures/portable/team.json")).unwrap();
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let read = document(&peer);
    let mut plan = team.plan;
    let member = Id::new(MEMBER).unwrap();
    plan.take_mcp_read(&Id::new(PROJECT).unwrap(), &member, &read.request())
        .unwrap();
    let mut server = read.server().clone();
    server.tool_names.insert("echo".into(), HISTORY.into());
    let mut build = SessionBuildOptions {
        mcp_servers: vec![server],
        ..Default::default()
    };
    let local = plan
        .for_member(meerkat_core::SessionId::new(), MEMBER, &history(PROJECT))
        .unwrap()
        .unwrap();
    assert!(matches!(
        local.install(&mut build),
        Err(RegistrationError::InvalidCatalog)
    ));
    assert!(build.host_tools.is_none());
    assert!(peer.request_paths().is_empty());
}
