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

fn public_destination() -> Value {
    json!({
        "project":PROJECT,
        "startup_http_reads":[{
            "member":MEMBER,"operation":"messages.history","resource":"launch-channel",
            "purpose":"weekly-summary","tool":HISTORY,"server":"history",
            "url":"https://history.example.invalid/mcp","raw_operation":"channel_history",
            "public_arguments":{"channel":"launch"},"public_definition_sha256":"a".repeat(64)
        }],
        "http_reads":[{
            "member":MEMBER,"operation":"documents.read","resource":"project-documents",
            "purpose":"decision-context","tool":DECISION,"server":SERVER,
            "url":"https://documents.example.invalid/mcp","raw_operation":"read_decision",
            "public_arguments":{"issue":12},"public_definition_sha256":"b".repeat(64)
        }]
    })
}

#[test]
fn public_routes_require_explicit_opt_in_and_unambiguous_pins() {
    use meerkat_connect::portable::destination::StartupCatalog;
    use toolkit_package::ContentDigest;

    let team = PortableTeam::parse(PROJECT, include_bytes!("fixtures/portable/team.json")).unwrap();
    let file = public_destination();
    let bytes = serde_json::to_vec(&file).unwrap();
    assert!(DestinationReads::parse(&team, Some(&bytes), [], |_, _| true).is_err());
    assert!(
        DestinationReads::parse_with_reports(&team, Some(&bytes), [], |_, _| true, None).is_err()
    );
    assert!(StartupCatalog::parse(&bytes, &ContentDigest::of_bytes(&bytes)).is_err());
    let parse = |doc: &Value| {
        DestinationReads::parse_with_public_reads(
            &team,
            Some(&serde_json::to_vec(doc).unwrap()),
            [],
            |_, _| true,
            None,
        )
    };
    let legacy = parse(&file).unwrap();
    let mut expanded = file.clone();
    for (group, name) in [("startup_http_reads", HISTORY), ("http_reads", DECISION)] {
        assert!(
            legacy
                .public_read(name)
                .unwrap()
                .get("public_result_kib")
                .is_none()
        );
        let search = json!({"parameter":"query","phrases":["Launch schedule","Release notes"]});
        expanded[group][0]["public_search"] = search.clone();
        assert_eq!(
            parse(&expanded).unwrap().public_read(name).unwrap()["public_search"],
            search
        );
        expanded[group][0]["public_result_kib"] = json!(64);
        assert_eq!(
            parse(&expanded).unwrap().public_read(name).unwrap()["public_result_kib"],
            64
        );
    }
    for (key, value) in [
        ("public_search", Value::Null),
        (
            "public_search",
            json!({"parameter":"channel","phrases":["launch"]}),
        ),
        (
            "public_search",
            json!({"parameter":"query","phrases":["A","A"]}),
        ),
        ("public_result_kib", Value::Null),
        ("public_result_kib", json!("64")),
        ("public_result_kib", json!(32)),
        ("public_result_kib", json!(65)),
        ("public_result_kib", json!(0)),
        ("account", json!("reader")),
        ("account", Value::Null),
        ("public_definition_sha256", Value::Null),
        ("public_definition_sha256", json!("A".repeat(64))),
        ("public_definition_sha256", json!("abc")),
        ("url", Value::Null),
        ("url", json!("http://127.0.0.1:8123/mcp")),
        ("url", json!("https://reader@example.org/mcp")),
        ("url", json!("https://example.org:0/mcp")),
        ("url", json!("https://example.org/other/../mcp")),
        ("url", json!("https://example.org/mcp?query")),
        ("url", json!("https://example.org/mcp#fragment")),
        (
            "hosted",
            json!(meerkat_connect::hosted_read::candidates().unwrap()[0]),
        ),
        ("raw_operation", json!("invalid operation")),
        ("public_arguments", json!({"channel":null})),
        ("member", json!("other:main")),
        ("tool", json!(DECISION)),
        ("server", json!(SERVER)),
    ] {
        let mut wrong = file.clone();
        wrong["startup_http_reads"][0][key] = value;
        assert!(parse(&wrong).is_err(), "{key}");
    }
    for key in ["public_definition_sha256", "url"] {
        let mut wrong = file.clone();
        wrong["startup_http_reads"][0]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(parse(&wrong).is_err(), "missing {key}");
    }

    // Public and account-backed rows share server and tool reservations.
    let mut mixed = file;
    let row = &mut mixed["http_reads"][0];
    row.as_object_mut()
        .unwrap()
        .remove("public_definition_sha256");
    row["account"] = json!("reader");
    assert!(parse(&mixed).is_ok());
    let mut with_search = mixed.clone();
    with_search["http_reads"][0]["public_search"] =
        json!({"parameter":"query","phrases":["Release notes"]});
    assert!(parse(&with_search).is_err());
    for kib in [16, 64] {
        let mut invalid = mixed.clone();
        invalid["http_reads"][0]["public_result_kib"] = json!(kib);
        assert!(parse(&invalid).is_err());
    }
    mixed["http_reads"][0]["server"] = json!("history");
    assert!(matches!(
        parse(&mixed),
        Err(DestinationError::ServerConflict)
    ));
}

#[tokio::test]
async fn public_reads_keep_scoped_permits_and_only_gate_the_optional_tool() {
    use meerkat_connect::embedded::{ReadIntent, ReadResolver};
    use meerkat_core::{SessionId, ToolCallView, ToolDispatchContext, ToolError};

    let team = PortableTeam::parse(PROJECT, include_bytes!("fixtures/portable/team.json")).unwrap();
    let mut base = public_destination();
    let optional = base.as_object_mut().unwrap().remove("http_reads").unwrap();
    let additional = json!({"project":PROJECT,"http_reads":optional});
    let records = DestinationReads::parse_with_public_reads(
        &team,
        Some(&serde_json::to_vec(&base).unwrap()),
        [serde_json::to_vec(&additional).unwrap().as_slice()],
        |scope, _| scope.member.as_str() == MEMBER && !scope.operator_reviewed,
        None,
    )
    .unwrap();
    assert!(records.has_public_reads());
    assert!(records.http_reads().is_empty() && records.startup_servers().is_empty());
    assert_eq!(
        records.public_read(HISTORY).unwrap(),
        json!({
            "server":"history","url":"https://history.example.invalid/mcp",
            "raw_operation":"channel_history","public_arguments":{"channel":"launch"},
            "public_definition_sha256":"a".repeat(64)
        })
    );
    assert_eq!(
        records.public_read(DECISION).unwrap()["public_arguments"],
        json!({"issue":12})
    );
    assert!(records.public_read("unknown").is_none());
    let session = SessionId::new();
    let context = ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
    let other = ToolDispatchContext::default().with_runtime_identity(SessionId::new(), None);
    for row in team.plan.requirements().unwrap() {
        assert!(records.contains(&row));
        let intent = || ReadIntent {
            session: &session,
            project: row.project,
            member: row.member,
            access: row.access,
            purpose: row.purpose,
        };
        let catalog = records.snapshots();
        let (read, name, args) = if row.operator_reviewed {
            assert!(catalog.required(intent()).is_none());
            (
                catalog.operator_reviewed(intent()).unwrap(),
                DECISION,
                json!({}),
            )
        } else {
            assert!(catalog.operator_reviewed(intent()).is_none());
            (
                catalog.required(intent()).unwrap(),
                HISTORY,
                json!({"channel":"elsewhere"}),
            )
        };
        assert!(!read.permits(&other));
        assert_eq!(read.permits(&context), !row.operator_reviewed);
        let definition = read.definition();
        assert_eq!(definition.name.as_str(), name);
        assert_eq!(
            definition.input_schema,
            json!({"type":"object","properties":{},"additionalProperties":false})
        );
        let args = serde_json::value::to_raw_value(&args).unwrap();
        let call = ToolCallView {
            id: "check",
            name,
            args: &args,
        };
        let error = read
            .read(read.current_revision().unwrap(), call, &context)
            .await
            .unwrap_err();
        if row.operator_reviewed {
            assert!(matches!(error, ToolError::AccessDenied { .. }));
        } else {
            assert!(matches!(error, ToolError::InvalidArguments { .. }));
        }
    }
    let prepared = team
        .prepare_meta(Some(records.host_reads(None).unwrap()))
        .unwrap();
    assert_eq!(prepared.optional_reads.len(), 1);
    assert_eq!(
        prepared.optional_reads[0].target(),
        ToolGrantTarget::Tool {
            name: DECISION.into()
        }
    );
    let tools = &prepared
        .definition
        .profiles
        .values()
        .next()
        .unwrap()
        .as_inline()
        .unwrap()
        .tools;
    assert!(tools.mcp_servers.is_empty() && tools.grant_gated.mcp_servers.is_empty());
    assert_eq!(tools.grant_gated.tools.len(), 1);
    assert!(tools.grant_gated.tools.contains(DECISION));
}

#[tokio::test]
async fn public_startup_checks_skip_optional_reads_and_fail_closed_on_required_reads() {
    let team = PortableTeam::parse(PROJECT, include_bytes!("fixtures/portable/team.json")).unwrap();
    let mut file = public_destination();
    // Close any connection before TLS negotiation. No operation is available.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}/mcp", listener.local_addr().unwrap());
    file["startup_http_reads"][0]["url"] = json!(url);
    file["http_reads"][0]["url"] = json!(url);
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            drop(stream);
        }
    });
    let parse = |doc: &Value| {
        DestinationReads::parse_with_public_reads(
            &team,
            Some(&serde_json::to_vec(doc).unwrap()),
            [],
            |_, _| true,
            None,
        )
        .unwrap()
    };
    let result = parse(&file).verify_startup_public().await;
    assert!(
        matches!(result, Err(DestinationError::StartupUnavailable(id)) if id.as_str() == "history")
    );
    file.as_object_mut().unwrap().remove("startup_http_reads");
    file["snapshots"] = serde_json::from_str::<Value>(include_str!(
        "../examples/portable_team/launch-brief.history.json"
    ))
    .unwrap()["snapshots"]
        .clone();
    let optional = parse(&file);
    assert!(optional.has_public_reads());
    optional.verify_startup_public().await.unwrap();
    server.abort();
}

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
