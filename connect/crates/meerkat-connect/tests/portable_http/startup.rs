//! The host authorizes a required, fixed read before the first member turn.

use super::*;

const OTHER: &str = "Try to read the meeting notes instead.";
const DENIED: &str = "The requested document is unavailable.";

struct StartupModel {
    signed_in: bool,
}

#[async_trait]
impl LlmClient for StartupModel {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_llm_core::LlmStream<'a> {
        let offered = |name: &str| request.tools.iter().any(|tool| tool.name == name);
        assert_eq!(offered(DECISION), self.signed_in);
        assert!(!offered("echo") && !offered(REQUEST_TOOL_GRANT_TOOL));
        let prompt = request
            .messages
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .unwrap();
        let (id, document) = if prompt.contains(OTHER) {
            ("wrong-document", "notes")
        } else {
            assert!(prompt.contains(OPEN));
            ("reviewed-document", "launch")
        };
        let result = request.messages.iter().find_map(|message| match message {
            Message::ToolResults { results, .. } => results.iter().find(|r| r.tool_use_id == id),
            _ => None,
        });
        let (event, stop) = if let Some(record) = result {
            let permitted = self.signed_in && document == "launch";
            assert_eq!(record.is_error, !permitted);
            assert_eq!(record.text_content().contains(ECHO_REPLY), permitted);
            let reply = if permitted { ECHO_REPLY } else { DENIED };
            (
                LlmEvent::TextDelta {
                    delta: reply.into(),
                    meta: None,
                },
                meerkat::StopReason::EndTurn,
            )
        } else {
            // Also try the published name when no account is available.
            (
                LlmEvent::ToolCallComplete {
                    id: id.into(),
                    name: DECISION.into(),
                    args: json!({"document":document}),
                    meta: None,
                },
                meerkat::StopReason::ToolUse,
            )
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_read_uses_the_authorized_account_and_exact_arguments_without_a_grant() {
    run_startup("launch-startup", true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_startup_declaration_cannot_replace_account_authorization() {
    run_startup("launch-signed-out", false).await;
}

async fn run_startup(project: &str, signed_in: bool) {
    let mut export: Value = serde_json::from_str(
        &include_str!("../fixtures/portable/team.json").replace(PROJECT, project),
    )
    .unwrap();
    let requirements = &mut export["requirements"];
    let mut document = requirements["may_request"][0].take();
    document.as_object_mut().unwrap().remove("review");
    requirements["needs"] = json!([document]);
    requirements["may_request"] = json!([]);
    let team = PortableTeam::parse(project, &serde_json::to_vec(&export).unwrap()).unwrap();

    let peer = McpOAuthFixture::spawn().await.unwrap();
    let base = json!({
        "project": project,
        "startup_http_reads": [{
            "member": MEMBER, "operation": "documents.read", "purpose": "decision-context",
            "resource": "project-documents", "server": SERVER, "url": peer.mcp_url(),
            "account": SUBJECT, "raw_operation": "echo", "tool": DECISION,
            "public_arguments": {"document": "launch"}
        }]
    });
    let destination = DestinationReads::parse(
        &team,
        Some(&serde_json::to_vec(&base).unwrap()),
        [],
        |_, _| false,
    )
    .unwrap();
    assert!(matches!(
        destination.host_reads(None),
        Err(DestinationError::MissingResolver)
    ));
    let requirement = team.plan.requirements().unwrap().next().unwrap();
    let read = &destination.startup_http_read(&requirement).unwrap().read;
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
    if signed_in {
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
    }
    if signed_in {
        let egress = meerkat_mcp::HttpEgressProfile::trusted_host();
        let resolver = Arc::new(auth.mcp_oauth_authority().unwrap());
        destination
            .verify_startup_http(resolver.clone(), &egress)
            .await
            .unwrap();
        let mut other = base.clone();
        other["startup_http_reads"][0]["raw_operation"] = json!("absent_operation");
        let missing = DestinationReads::parse(
            &team,
            Some(&serde_json::to_vec(&other).unwrap()),
            [],
            |_, _| false,
        )
        .unwrap();
        assert!(matches!(
            missing.verify_startup_http(resolver, &egress).await,
            Err(DestinationError::StartupUnavailable(_))
        ));
    }
    let before_startup = peer.request_paths();
    let reads = destination
        .host_reads(Some(Arc::new(auth.mcp_oauth_authority().unwrap())))
        .unwrap();
    let prepared = team.prepare_meta(Some(reads)).unwrap();
    assert!(prepared.optional_reads.is_empty() && prepared.unconfigured_reads.is_empty());
    let dir = tempfile::tempdir().unwrap();
    let builder = prepared
        .builder
        .session_identity_config_root(dir.path())
        .persistent_state(dir.path())
        .continuity_from_state_dir(dir.path())
        .await
        .unwrap()
        .default_llm_client(Arc::new(StartupModel { signed_in }))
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
    drop(identities);
    assert!(!timed_out && status.complete, "{status:?}");
    if signed_in {
        assert!(status.ready, "{status:?}");
        turn(&runtime, OPEN, ECHO_REPLY).await;
        let after_read = peer.request_paths();
        assert!(
            after_read[before_startup.len()..]
                .iter()
                .any(|p| p == "/mcp")
        );
        turn(&runtime, OTHER, DENIED).await;
        assert_eq!(
            peer.request_paths(),
            after_read,
            "wrong arguments reached the server"
        );
        let listing = rpc(
            &runtime,
            "meta/tool_grants/list",
            json!({"identity":MEMBER,"include_ended":true}),
        )
        .await;
        assert_eq!(listing["grants"], json!([]));
        assert!(listing["gate"]["next_build"]["gated"]["mcp_servers"].is_null());
    } else {
        // The native host may refuse to start an unavailable member outright.
        if status.ready {
            turn(&runtime, OPEN, DENIED).await;
        }
        assert_eq!(
            auth.mcp_status(read.identity()).await.unwrap().phase,
            HostMcpAuthPhase::AuthorizationRequired
        );
    }
    stop(runtime).await;
}
