//! A reserved read can be requested before its server or account is present.
use super::*;
use meerkat::{
    HostAuthService, HostMcpAuthPhase, McpOAuthLoopbackBegin, TokenStoreBackend,
    test_fixtures::mcp_oauth::{
        ECHO_REPLY, ISSUED_SECRET_CANARIES, McpOAuthFixture, SUBJECT, follow_authorize_url,
    },
};
use meerkat_connect::fixed_http_read::FixedHttpRead;
use meerkat_core::mcp_config::{McpServerAccess, McpTransportConfig};

fn descriptor(url: &str) -> McpServerConfig {
    let mut server = McpServerConfig::streamable_http(SERVER, url.to_owned(), Default::default());
    let McpTransportConfig::Http(http) = &mut server.transport else {
        unreachable!()
    };
    http.oauth_account = Some(SUBJECT.into());
    server.access = Some(McpServerAccess::allowing(["echo"]));
    server.tool_names.insert("echo".into(), TODAY.into());

    server
}

fn reviewed(
    server: McpServerConfig,
) -> Result<FixedHttpRead, meerkat_connect::embedded::RegistrationError> {
    let scope = launch_read();
    FixedHttpRead::reviewed(server, scope.access, scope.purpose, scope.duration)
}

#[test]
fn a_fixed_read_requires_an_account_and_one_matching_raw_operation() {
    let source = descriptor("https://tickets.example.org/mcp");
    let read = reviewed(source.clone()).unwrap();
    assert_eq!(read.identity().expected_account(), Some(SUBJECT));
    assert_eq!(read.request().target(), launch_read().target());
    assert_eq!(
        read.tool_mutation_class(&source, "echo"),
        ToolMutationClass::ReadOnly
    );
    assert_eq!(
        read.tool_mutation_class(&source, "other"),
        ToolMutationClass::Unknown
    );
    let mut changed = source.clone();
    let McpTransportConfig::Http(http) = &mut changed.transport else {
        unreachable!()
    };
    http.oauth_account = Some("other".into());
    assert_eq!(
        read.tool_mutation_class(&changed, "echo"),
        ToolMutationClass::Unknown
    );
    let mut missing = source.clone();
    let McpTransportConfig::Http(http) = &mut missing.transport else {
        unreachable!()
    };
    http.oauth_account = None;
    assert!(reviewed(missing).is_err());
    for access in [
        None,
        Some(McpServerAccess::allowing(["other"])),
        Some(McpServerAccess::allowing(["echo", "other"])),
    ] {
        let mut invalid = source.clone();
        invalid.access = access;
        assert!(reviewed(invalid).is_err());
    }
}

async fn onboard(
    fixture: &Fixture<'_>,
    peer: &McpOAuthFixture,
    read: &Arc<FixedHttpRead>,
) -> (DynAgent, StoredDecision, HostAuthService, String) {
    let session = fixture.bindings.session_id();
    let auth = HostAuthService::new(
        TokenStoreBackend::Ephemeral
            .open_with_refresh_authority()
            .unwrap(),
        fixture.machine.provider_auth_runtime_authority(),
    )
    .with_mcp_realm(meerkat_core::RealmId::parse("onboarding").unwrap());
    let target = read.identity();
    assert_eq!(
        auth.mcp_status(target).await.unwrap().phase,
        HostMcpAuthPhase::AuthorizationRequired
    );

    // The first build knows the host's scope mapping and gate only.
    let mut build = fixture.build(Scenario::Approved);
    build.grant_gated_tools = Some(read.gate());
    build.external_tools = Some(Arc::new(
        McpReadRequests::configured(&fixture.bindings, vec![read.request()]).unwrap(),
    ));
    assert!(build.mcp_servers.is_empty());
    let factory = AgentFactory::new(fixture.root);
    let mut agent = factory
        .build_agent(build.clone(), &Config::default())
        .await
        .unwrap();
    let held = fixture.request(&mut agent).await.unwrap();
    assert!(peer.request_paths().is_empty());
    build.resume_session = Some(agent.session().clone());
    drop(agent);

    // Complete a real loopback callback entirely on the host channel.
    let McpOAuthLoopbackBegin::Started(login) =
        auth.mcp_begin_loopback_login(target, None).await.unwrap()
    else {
        panic!("expected a fresh login")
    };
    let url = login.start().authorize_url.clone();
    follow_authorize_url(&url).await.unwrap();
    login.complete(Duration::from_secs(10)).await.unwrap();
    let status = auth.mcp_status(target).await.unwrap();
    assert_eq!(status.phase, HostMcpAuthPhase::Authorized);
    assert_eq!(status.account_id.as_deref(), Some(SUBJECT));
    assert!(
        fixture
            .machine
            .list_tool_grants(&ToolGrantSubject::session(session.clone()), None)
            .await
            .unwrap()
            .grants
            .is_empty()
    );

    fixture.issue(&held).await;
    build.mcp_servers.push(read.server().clone());
    build.mcp_auth_resolver = Some(Arc::new(auth.mcp_oauth_authority().unwrap()));
    build.wait_for_mcp = true;
    let agent = factory
        .mcp_call_context_provider(read.clone())
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    assert_eq!(agent.session().id(), session);
    (agent, held, auth, url)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_http_read_joins_the_requesting_session_after_login_and_approval() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::open(root.path(), SessionId::new()).await;
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let read = Arc::new(reviewed(descriptor(&peer.mcp_url())).unwrap());
    let (mut agent, held, auth, url) = onboard(&fixture, &peer, &read).await;
    let target = read.identity();
    assert_eq!(turn(&mut agent, "Read").await, ECHO_REPLY);
    let transcript = serde_json::to_string(agent.session().messages()).unwrap();
    assert!(!transcript.contains(&url));
    for secret in ISSUED_SECRET_CANARIES {
        assert!(!transcript.contains(secret));
    }

    let after_read = peer.request_paths();
    let outside_scope = agent
        .dispatch_external_tool_call(ToolCall::new(
            "other".into(),
            TODAY.into(),
            json!({"resource": "other"}),
        ))
        .await
        .unwrap();
    assert!(outside_scope.result.is_error);

    fixture.revoke(&held).await;
    assert_read_revoked(&mut agent).await;
    assert_eq!(turn(&mut agent, "Check").await, "closed");
    assert_eq!(peer.request_paths(), after_read);
    assert_eq!(
        auth.mcp_status(target).await.unwrap().phase,
        HostMcpAuthPhase::Authorized
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_exact_reviewed_selectors_reach_the_http_server_under_a_live_grant() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::open(root.path(), SessionId::new()).await;
    let peer = McpOAuthFixture::spawn().await.unwrap();
    let read = Arc::new(
        reviewed(descriptor(&peer.mcp_url()))
            .unwrap()
            .with_public_arguments(
                serde_json::from_value(json!({"project":"launch","ticket":42,"summary":true}))
                    .unwrap(),
            ),
    );
    let (mut agent, held, _auth, _) = onboard(&fixture, &peer, &read).await;
    let before = peer.request_paths();
    for (id, args) in [
        (
            "wrong-type",
            json!({"project":"launch","ticket":"42","summary":true}),
        ),
        (
            "changed",
            json!({"project":"launch","ticket":43,"summary":true}),
        ),
        (
            "extra",
            json!({"project":"launch","ticket":42,"summary":true,"page":1}),
        ),
        ("missing", json!({"project":"launch","ticket":42})),
        ("empty", json!({})),
    ] {
        let outcome = agent
            .dispatch_external_tool_call(ToolCall::new(id.into(), TODAY.into(), args))
            .await
            .unwrap();
        assert!(outcome.result.is_error, "{id}");
        assert_eq!(peer.request_paths(), before, "{id}");
    }

    let valid = |id: &str| {
        ToolCall::new(
            id.into(),
            TODAY.into(),
            json!({"summary":true,"ticket":42,"project":"launch"}),
        )
    };
    let outcome = agent
        .dispatch_external_tool_call(valid("read"))
        .await
        .unwrap();
    assert!(!outcome.result.is_error, "{:?}", outcome.result);
    assert_eq!(outcome.result.text_content(), ECHO_REPLY);
    let mut after = before;
    after.push("/mcp".into());
    assert_eq!(peer.request_paths(), after);

    fixture.revoke(&held).await;
    let revoked = agent
        .dispatch_external_tool_call(valid("revoked"))
        .await
        .unwrap();
    assert!(revoked.result.is_error);
    let refusal: Value = serde_json::from_str(&revoked.result.text_content()).unwrap();
    assert_eq!(
        refusal["data"]["code"],
        meerkat_core::TOOL_GRANT_REVOKED_CODE
    );
    assert_eq!(peer.request_paths(), after);
}
