//! Add the first MCP server to the requesting agent between ordinary turns.
use super::*;
use meerkat::{McpAdapterComposeRefusal, McpAdapterComposer};
use meerkat_core::{
    AgentToolDispatcher, McpOperationObservation, MobMemberBinding, tool_grant::ToolGrantIssuer,
};
use meerkat_runtime::tool_grant::ToolGrantStatus;
use std::sync::{OnceLock, Weak};

// Keep Core's dispatcher and ownership intact. A second construction fails
// this test even if a rebuild happens to reuse the same session ID.
#[derive(Default)]
pub(super) struct LiveRouter(OnceLock<(SessionId, Weak<McpRouterAdapter>)>);

impl McpAdapterComposer for LiveRouter {
    fn compose(
        &self,
        adapter: &Arc<McpRouterAdapter>,
        session: &SessionId,
        member: Option<&MobMemberBinding>,
    ) -> Result<Arc<dyn AgentToolDispatcher>, McpAdapterComposeRefusal> {
        assert!(member.is_none());
        assert!(
            self.0
                .set((session.clone(), Arc::downgrade(adapter)))
                .is_ok()
        );
        Ok(adapter.clone())
    }
}

impl LiveRouter {
    pub(super) fn adapter(&self, expected: &SessionId) -> Arc<McpRouterAdapter> {
        let (session, router) = self.0.get().unwrap();
        assert_eq!(session, expected);
        router.upgrade().unwrap()
    }

    // The host trusts exactly its own fixture program. No model arguments
    // select an executable. Governed attachments require a separate control.
    async fn attach_tickets(&self, fixture: &Fixture<'_>, held: &StoredDecision) -> bool {
        let (session, router) = self.0.get().unwrap();
        assert_eq!(session, fixture.bindings.session_id());
        assert!(!fixture.machine.has_native_work_authorization_host());
        assert!(fixture.bindings.configured_mcp_attachment().is_none());
        let subject = ToolGrantSubject::session(session.clone());
        // The listing settles expiry. The gated stage itself checks only
        // whether this server is gated, not whether the grant was issued.
        let listing = fixture
            .machine
            .list_tool_grants(&subject, None)
            .await
            .unwrap();
        assert!(listing.unreadable.is_empty());
        if !listing.grants.iter().any(|grant| {
            grant.status == ToolGrantStatus::Active
                && grant.run_scope.is_none()
                && grant.record.subject == subject
                && grant.record.grant_id == ToolGrantId::approved(&held.decision_id)
                && matches!(&grant.record.issuer, ToolGrantIssuer::Approval { approval_id }
                    if approval_id == held.decision_id.as_str())
                && grant.record.target == launch_read().target()
        }) {
            return false;
        }
        let router = router.upgrade().unwrap();
        router
            .stage_add_gated(peer_config(fixture.root))
            .await
            .unwrap();
        let applied = router.apply_staged().await.unwrap();
        assert!(applied.delta.rejected_boundaries.is_empty());
        router
            .wait_until_ready(Duration::from_secs(10))
            .await
            .unwrap();
        assert!(matches!(
            router.observe_operation(SERVER, "today").await,
            McpOperationObservation::Callable { .. }
        ));
        true
    }
}

#[tokio::test]
async fn first_server_joins_the_running_agent_only_after_approval() {
    let root = tempfile::tempdir().unwrap();
    let fixture = Fixture::open(root.path(), SessionId::new()).await;
    let live = Arc::new(LiveRouter::default());
    let mut build = fixture.build(Scenario::Approved);
    build.grant_gated_tools = Some(GrantGatedTools::default().with_unconfigured_mcp_servers());
    build.external_tools = Some(Arc::new(
        McpReadRequests::configured(&fixture.bindings, vec![launch_read()]).unwrap(),
    ));
    assert!(build.mcp_servers.is_empty());
    let mut agent = AgentFactory::new(root.path())
        .with_mcp_adapter_composer(live.clone())
        .mcp_call_context_provider(Arc::new(LaunchReads))
        .build_agent(build, &Config::default())
        .await
        .unwrap();
    let session = fixture.bindings.session_id();
    assert_eq!(agent.session().id(), session);
    let router = live.adapter(session);
    assert!(router.active_server_names().await.is_empty());
    assert!(router.tool_catalog().is_empty());

    let held = fixture.request(&mut agent).await.unwrap();
    assert!(!live.attach_tickets(&fixture, &held).await);
    fixture.assert_dormant();
    fixture.issue(&held).await;
    fixture.assert_dormant();
    assert!(live.attach_tickets(&fixture, &held).await);
    fixture.assert_started_once();
    fixture.assert_no_calls();

    // Both operations are mounted. Only today's read reaches the model.
    assert!(
        router
            .tools()
            .iter()
            .any(|tool| tool.name.as_str() == OTHER)
    );
    fixture.read_then_revoke(&mut agent, &held).await;
    assert_eq!(agent.session().id(), session);
    router.stage_remove(SERVER).await.unwrap();
    let removed = router.apply_staged().await.unwrap();
    assert!(removed.delta.rejected_boundaries.is_empty());
    assert!(router.active_server_names().await.is_empty());
    assert!(router.tool_catalog().is_empty());
    assert!(!live.attach_tickets(&fixture, &held).await);
    fixture.assert_started_once();
}
