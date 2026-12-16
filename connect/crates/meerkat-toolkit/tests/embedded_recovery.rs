//! Each build resolves its own host binding. Core owns grant recovery.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use async_trait::async_trait;
use meerkat_core::{
    SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolError, ToolMutationClass,
    service::SessionBuildOptions, tool_grant::GrantGatedTools,
};
use meerkat_toolkit::embedded::{
    PlanError, PreparedRead, ReadIntent, ReadPlan, ReadResolver, RegistrationError,
};
use serde_json::{Value, json};

const TOOL: &str = "project_document";
const MEMBER: &str = "researcher:main";

struct Account(AtomicU64);

#[async_trait]
impl PreparedRead for Account {
    fn definition(&self) -> ToolDef {
        ToolDef::new(TOOL, "Read the project document", json!({"type":"object"}))
    }

    fn current_revision(&self) -> Option<u64> {
        let revision = self.0.load(Ordering::SeqCst);
        (revision != 0).then_some(revision)
    }

    fn permits(&self, _: &ToolDispatchContext) -> bool {
        panic!("rebuilding must not consult a caller policy")
    }

    async fn read(
        &self,
        _: u64,
        _: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        panic!("rebuilding must not perform a read")
    }
}

struct Host {
    account: Arc<Account>,
    session: SessionId,
    plan: ReadPlan,
}

impl ReadResolver for Host {
    fn required(&self, _: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        panic!("a reviewed operation must never be promoted to a required read")
    }

    fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.session, &self.session);
        assert_eq!(intent.access.operation.as_str(), "documents.read");
        assert_eq!(intent.access.resource.as_str(), "project-documents");
        assert_eq!(intent.purpose.as_str(), "decision-context");
        Some(self.account.clone())
    }
}

impl Host {
    fn new() -> Self {
        let mut doc: Value =
            serde_json::from_slice(include_bytes!("data/launch-brief.json")).unwrap();
        doc["needs"] = json!([]);
        Self {
            account: Arc::new(Account(3.into())),
            session: SessionId::new(),
            plan: ReadPlan::parse("launch-brief", &serde_json::to_vec(&doc).unwrap()).unwrap(),
        }
    }

    fn install(&self, build: &mut SessionBuildOptions) -> Result<(), PlanError> {
        self.plan
            .for_member(self.session.clone(), MEMBER, self)?
            .unwrap()
            .install(build)?;
        Ok(())
    }
}

#[test]
fn rebuilding_the_same_session_requires_a_current_binding_and_always_installs_the_gate() {
    let host = Host::new();
    let expected = GrantGatedTools::default().with_tool(TOOL);
    for revision in [3, 3, 0, 4] {
        host.account.0.store(revision, Ordering::SeqCst);
        let mut build = SessionBuildOptions::default();
        let installed = host.install(&mut build);
        if revision == 0 {
            assert!(matches!(
                installed,
                Err(PlanError::Registration(RegistrationError::UnavailableRead))
            ));
            assert!(build.host_tools.is_none());
            assert!(build.grant_gated_tools.is_none());
            continue;
        }
        installed.unwrap();
        assert_eq!(build.grant_gated_tools.as_ref(), Some(&expected));
        let tools = build.host_tools.unwrap();
        assert_eq!(tools.tools().len(), 1);
        assert_eq!(tools.tools()[0].name, TOOL);
        assert_eq!(tools.tool_mutation_class(TOOL), ToolMutationClass::ReadOnly);
        assert_eq!(tools.execution_binding_epoch(TOOL), revision);
    }
}

#[test]
fn a_rebuilt_member_preserves_all_existing_host_gates() {
    let host = Host::new();
    let existing = GrantGatedTools::default()
        .with_family("shell")
        .with_tool("another_read")
        .with_mcp_server("tickets")
        .with_unconfigured_mcp_servers();
    let mounted = GrantGatedTools::default().with_tool("optional_read");
    let mut build = SessionBuildOptions {
        grant_gated_tools: Some(existing.clone()),
        grant_gated_tools_where_mounted: Some(mounted.clone()),
        ..Default::default()
    };
    host.install(&mut build).unwrap();
    assert_eq!(build.grant_gated_tools, Some(existing.with_tool(TOOL)));
    assert_eq!(build.grant_gated_tools_where_mounted, Some(mounted));
}
