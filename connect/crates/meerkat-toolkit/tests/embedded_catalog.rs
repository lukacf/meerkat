#![cfg(not(target_arch = "wasm32"))]

use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, SessionId, ToolCallView, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolDef, ToolDispatchContext, ToolDispatchOutcome, ToolError, ToolGatewayBuilder,
    ToolProvenance, ToolSourceKind,
};
use meerkat_toolkit::embedded::{EmbeddedConnect, PreparedRead};
use serde_json::{Value, json, value::RawValue};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

struct Source(&'static str, AtomicU64);

#[async_trait]
impl PreparedRead for Source {
    fn definition(&self) -> ToolDef {
        ToolDef::new(self.0, "Read only", json!({"type":"object"}))
    }

    fn current_revision(&self) -> Option<u64> {
        Some(self.1.load(Ordering::SeqCst))
    }

    fn permits(&self, _: &ToolDispatchContext) -> bool {
        true
    }

    async fn read(
        &self,
        revision: u64,
        _: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Value, ToolError> {
        assert_eq!(Some(revision), self.current_revision());
        Ok(json!({"revision":revision}))
    }
}

fn call<'a>(name: &'a str, args: &'a RawValue) -> ToolCallView<'a> {
    ToolCallView {
        name,
        id: "example",
        args,
    }
}

#[test]
fn refuses_ambiguous_and_reserved_names() {
    for name in [
        "",
        "a b",
        "tools_request",
        "tools_status",
        "tool_catalog_load",
        "tool_catalog_search",
    ] {
        let source = Arc::new(Source(name, 1.into()));
        assert!(EmbeddedConnect::new(SessionId::new(), "read", "launch", source).is_err());
    }
}

#[tokio::test]
async fn only_a_new_request_after_rotation_publishes_the_new_revision() {
    let session = SessionId::new();
    let owner = Arc::new(Source("history", 1.into()));
    let leaf = EmbeddedConnect::new(session.clone(), "read", "launch", owner.clone()).unwrap();
    let context = ToolDispatchContext::default().with_runtime_identity(session, None);
    let scope =
        RawValue::from_string(json!({"operation":"read","resource":"launch"}).to_string()).unwrap();
    let request = call("tools_request", &scope);
    let read = call("history", RawValue::NULL);
    assert!(leaf.dispatch(request).await.is_err());
    for invalid in [
        json!({"operation":"read","resource":"other"}),
        json!({"operation":"read","resource":"launch","approved":true}),
    ] {
        let args = RawValue::from_string(invalid.to_string()).unwrap();
        assert!(
            leaf.dispatch_with_context(call("tools_request", &args), &context)
                .await
                .is_err()
        );
    }
    let acquire = || async {
        let outcome = leaf.dispatch_with_context(request, &context).await.unwrap();
        serde_json::from_str::<Value>(&outcome.result.text_content()).unwrap()
    };
    let (first, retry) = tokio::join!(acquire(), acquire());
    assert_eq!(first, retry);
    assert_eq!(first["status"], "staged");
    assert!(leaf.dispatch_with_context(read, &context).await.is_err());
    leaf.poll_external_updates().await;
    assert_eq!(leaf.execution_binding_epoch("history"), 1);
    assert_eq!(acquire().await["request_id"], first["request_id"]);
    assert!(leaf.dispatch_with_context(read, &context).await.is_ok());
    owner.1.store(2, Ordering::SeqCst);
    assert!(leaf.dispatch_with_context(read, &context).await.is_err());
    let old = RawValue::from_string(json!({"request_id":first["request_id"]}).to_string()).unwrap();
    assert!(
        leaf.dispatch_with_context(call("tools_status", &old), &context)
            .await
            .is_err()
    );
    let second = acquire().await;
    assert_ne!(first["request_id"], second["request_id"]);
    assert_eq!(second["status"], "staged");
    leaf.poll_external_updates().await;
    assert_eq!(leaf.execution_binding_epoch("history"), 2);
}

struct Deferred;

#[async_trait]
impl AgentToolDispatcher for Deferred {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::new([Arc::new(ToolDef::new("external", "external", json!({})))])
    }
    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        Arc::new([ToolCatalogEntry::session_deferred(
            self.tools()[0].clone(),
            true,
            ToolProvenance::new(ToolSourceKind::Callback, "existing"),
        )])
    }
    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: true,
        }
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::access_denied(call.name))
    }
}

#[test]
fn composing_connect_preserves_a_siblings_deferred_tools() {
    let owner = Arc::new(Source("history", 1.into()));
    let leaf = EmbeddedConnect::new(SessionId::new(), "read", "launch", owner).unwrap();
    let gateway = ToolGatewayBuilder::new()
        .add_dispatcher(Arc::new(Deferred))
        .add_dispatcher(Arc::new(leaf))
        .build()
        .unwrap();
    let catalog = gateway.tool_catalog_capabilities();
    assert!(catalog.exact_catalog && catalog.may_require_catalog_control_plane);
    let combined = gateway.tool_catalog();
    assert_eq!(
        combined
            .iter()
            .find(|e| e.tool.name == "external")
            .unwrap()
            .deferred_eligibility,
        Deferred.tool_catalog()[0].deferred_eligibility
    );
}
