//! Only an unambiguous, model-visible read from the expected server is eligible.
#![cfg(not(target_arch = "wasm32"))]

use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, SessionId, ToolCallView, ToolCatalogCapabilities, ToolDef,
    ToolDispatchOutcome, ToolError, ToolMutationClass, ToolProvenance, ToolSourceKind,
};
use meerkat_runtime::MeerkatMachine;
use meerkat_toolkit::embedded::{Id, McpRead, McpReadRequests, ServiceAccess};
use serde_json::json;
use std::{sync::Arc, time::Duration};

const SERVER: &str = "tickets";
const TODAY: &str = "tickets_today";

fn launch_read() -> McpRead {
    McpRead {
        access: ServiceAccess {
            operation: Id::new("tickets.read").unwrap(),
            resource: Id::new("launch").unwrap(),
        },
        purpose: Id::new("launch-brief").unwrap(),
        server: Id::new(SERVER).unwrap(),
        tool: TODAY.into(),
        duration: Duration::from_secs(600),
    }
}

#[tokio::test]
async fn refuses_hidden_unavailable_or_ambiguous_catalog_entries() {
    use meerkat_core::{ToolAudience, ToolCatalogEntry};

    struct Catalog(Vec<ToolCatalogEntry>);
    #[async_trait]
    impl AgentToolDispatcher for Catalog {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0
                .iter()
                .map(|e| e.tool.clone())
                .collect::<Vec<_>>()
                .into()
        }
        fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
            ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: true,
            }
        }
        fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
            self.0.clone().into()
        }
        fn tool_mutation_class(&self, _: &str) -> ToolMutationClass {
            ToolMutationClass::ReadOnly
        }
        async fn dispatch(&self, _: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            panic!("registration cannot execute a tool")
        }
    }

    let machine = MeerkatMachine::ephemeral();
    let bindings = machine.prepare_bindings(SessionId::new()).await.unwrap();
    let tool = Arc::new(
        ToolDef::new(TODAY, "Read the launch queue", json!({"type":"object"})).with_provenance(
            ToolProvenance {
                kind: ToolSourceKind::Mcp,
                source_id: SERVER.into(),
                artifact: None,
            },
        ),
    );
    let mut other = (*tool).clone();
    other.provenance.as_mut().unwrap().source_id = "unrelated".into();
    let visible = ToolCatalogEntry::session_inline(tool.clone(), true);
    let hidden = Arc::new((*tool).clone().with_audience(ToolAudience::Hidden));
    for entries in [
        vec![],
        vec![visible.clone(), visible.clone()],
        vec![ToolCatalogEntry::control_inline(tool.clone(), true)],
        vec![ToolCatalogEntry::session_inline(tool.clone(), false)],
        vec![ToolCatalogEntry::session_inline(hidden, true)],
        vec![ToolCatalogEntry::session_inline(
            Arc::new(other.clone()),
            true,
        )],
        vec![ToolCatalogEntry::session_deferred(
            tool.clone(),
            true,
            other.provenance.unwrap(),
        )],
    ] {
        assert!(
            McpReadRequests::new(&bindings, Arc::new(Catalog(entries)), vec![launch_read()])
                .is_err()
        );
    }
    assert!(
        McpReadRequests::new(
            &bindings,
            Arc::new(Catalog(vec![visible])),
            vec![launch_read()]
        )
        .is_ok()
    );
}
