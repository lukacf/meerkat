#![cfg(not(target_arch = "wasm32"))]

use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, SessionId, ToolCallView, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolDef, ToolDispatchContext, ToolDispatchOutcome, ToolError, ToolProvenance, ToolSourceKind,
    service::SessionBuildOptions, tool_grant::GrantGatedTools,
};
use meerkat_toolkit::embedded::{
    EmbeddedConnect, Id, PreparedRead, RegistrationError, ServiceAccess,
};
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
        let revision = self.1.load(Ordering::SeqCst);
        (revision != 0).then_some(revision)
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
        "request_tool_grant",
        "request_connected_read",
        "tool_catalog_load",
        "tool_catalog_search",
    ] {
        let source = Arc::new(Source(name, 1.into()));
        assert!(EmbeddedConnect::new(SessionId::new(), "read", "launch", source).is_err());
    }
}

#[test]
fn registering_a_shortlist_requires_distinct_names_scopes_and_live_bindings() {
    let read = |resource: &str, name: &'static str, revision| {
        let access = ServiceAccess {
            operation: Id::new("messages.history").unwrap(),
            resource: Id::new(resource).unwrap(),
        };
        let adapter: Arc<dyn PreparedRead> = Arc::new(Source(name, AtomicU64::new(revision)));
        (access, adapter)
    };
    let bind = |second| {
        EmbeddedConnect::from_operations(
            SessionId::new(),
            [read("launch", "launch_history", 1), second],
        )
    };
    assert!(matches!(
        bind(read("archive", "archive_history", 0)),
        Err(RegistrationError::UnavailableRead)
    ));
    for ambiguous in [
        read("archive", "launch_history", 2),
        read("launch", "archive_history", 2),
    ] {
        assert!(matches!(
            bind(ambiguous),
            Err(RegistrationError::InvalidCatalog)
        ));
    }
    let build = install(bind(read("archive", "archive_history", 2)).unwrap());
    assert!(build.grant_gated_tools.is_none());
    let tools = build.host_tools.unwrap();
    assert_eq!(tools.execution_binding_epoch("launch_history"), 1);
    assert_eq!(tools.execution_binding_epoch("archive_history"), 2);
}

fn install(connect: EmbeddedConnect) -> SessionBuildOptions {
    let mut build = SessionBuildOptions::default();
    connect.install(&mut build).unwrap();
    build
}

#[tokio::test]
async fn only_a_fresh_binding_can_use_a_rotated_account() {
    let session = SessionId::new();
    let owner = Arc::new(Source("history", 1.into()));
    let bind = || EmbeddedConnect::new(session.clone(), "read", "launch", owner.clone());
    let context = ToolDispatchContext::default().with_runtime_identity(session.clone(), None);
    let build = install(bind().unwrap());
    assert!(build.grant_gated_tools.is_none());
    let leaf = build.host_tools.unwrap();
    let read = call("history", RawValue::NULL);
    assert!(leaf.dispatch(read).await.is_err());
    assert_eq!(leaf.execution_binding_epoch("history"), 1);
    assert!(leaf.dispatch_with_context(read, &context).await.is_ok());
    owner.1.store(0, Ordering::SeqCst);
    assert!(matches!(bind(), Err(RegistrationError::UnavailableRead)));
    assert!(leaf.tools().is_empty());
    assert!(leaf.dispatch_with_context(read, &context).await.is_err());
    owner.1.store(2, Ordering::SeqCst);
    leaf.poll_external_updates().await;
    assert!(leaf.tools().is_empty());
    assert!(leaf.dispatch_with_context(read, &context).await.is_err());
    assert_eq!(leaf.execution_binding_epoch("history"), 0);
    let fresh = install(bind().unwrap()).host_tools.unwrap();
    assert_eq!(fresh.execution_binding_epoch("history"), 2);
    let result = fresh.dispatch_with_context(read, &context).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&result.result.text_content()).unwrap(),
        json!({"revision":2})
    );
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
    let mut build = SessionBuildOptions {
        host_tools: Some(Arc::new(Deferred)),
        ..Default::default()
    };
    leaf.install(&mut build).unwrap();
    let gateway = build.host_tools.unwrap();
    let catalog = gateway.tool_catalog_capabilities();
    assert!(catalog.exact_catalog && catalog.may_require_catalog_control_plane);
    let combined = gateway.tool_catalog();
    assert!(combined.iter().any(|entry| entry.tool.name == "history"));
    assert_eq!(
        combined
            .iter()
            .find(|e| e.tool.name == "external")
            .unwrap()
            .deferred_eligibility,
        Deferred.tool_catalog()[0].deferred_eligibility
    );
}

// Output of compile_requirements() for Forge's launch-brief blueprint. The
// consumer uses a fixed artifact so a Rust build needs neither Python nor Forge.
const PLAN: &[u8] = include_bytes!("data/launch-brief.json");
const MEMBER: &str = "researcher:main";

struct Host {
    document: Arc<Source>,
}

impl meerkat_toolkit::embedded::ReadResolver for Host {
    fn required(
        &self,
        intent: meerkat_toolkit::embedded::ReadIntent<'_>,
    ) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.project.as_str(), "launch-brief");
        assert_eq!(intent.member.as_str(), MEMBER);
        if intent.access.operation.as_str() == "messages.history"
            && intent.access.resource.as_str() == "launch-channel"
            && intent.purpose.as_str() == "weekly-summary"
        {
            Some(Arc::new(Source("channel_history", 1.into())))
        } else {
            None
        }
    }

    fn operator_reviewed(
        &self,
        intent: meerkat_toolkit::embedded::ReadIntent<'_>,
    ) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.member.as_str(), MEMBER);
        if intent.access.operation.as_str() == "documents.read"
            && intent.access.resource.as_str() == "project-documents"
            && intent.purpose.as_str() == "decision-context"
        {
            Some(self.document.clone())
        } else {
            None
        }
    }
}

#[tokio::test]
async fn only_the_reviewed_operation_is_added_to_the_core_gate() {
    let session = SessionId::new();
    let host = Host {
        document: Arc::new(Source("project_document", 5.into())),
    };
    let connect =
        EmbeddedConnect::from_requirements(session.clone(), "launch-brief", MEMBER, PLAN, &host)
            .unwrap()
            .unwrap();
    let build = install(connect);
    assert_eq!(
        build.grant_gated_tools,
        Some(GrantGatedTools::default().with_tool("project_document"))
    );
    let leaf = build.host_tools.unwrap();
    let mut names = leaf
        .tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, ["channel_history", "project_document"]);
    let context = ToolDispatchContext::default().with_runtime_identity(session, None);
    let read = call("channel_history", RawValue::NULL);
    assert!(leaf.dispatch_with_context(read, &context).await.is_ok());
    assert!(
        EmbeddedConnect::from_requirements(
            SessionId::new(),
            "launch-brief",
            "outsider:main",
            PLAN,
            &host
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn a_name_collision_neither_replaces_the_existing_tool_nor_changes_its_gate() {
    let host = Host {
        document: Arc::new(Source("external", 5.into())),
    };
    for is_host_tool in [true, false] {
        let existing: Arc<dyn AgentToolDispatcher> = Arc::new(Deferred);
        let gate = GrantGatedTools::default().with_family("shell");
        let mut build = SessionBuildOptions {
            host_tools: is_host_tool.then(|| existing.clone()),
            external_tools: (!is_host_tool).then(|| existing.clone()),
            grant_gated_tools: Some(gate.clone()),
            ..Default::default()
        };
        let connect = EmbeddedConnect::from_requirements(
            SessionId::new(),
            "launch-brief",
            MEMBER,
            PLAN,
            &host,
        )
        .unwrap()
        .unwrap();
        assert!(matches!(
            connect.install(&mut build),
            Err(RegistrationError::InvalidCatalog)
        ));
        assert_eq!(build.grant_gated_tools, Some(gate));
        assert_eq!(build.host_tools.is_some(), is_host_tool);
        assert_eq!(build.external_tools.is_some(), !is_host_tool);
        let unchanged = build.host_tools.or(build.external_tools).unwrap();
        assert!(Arc::ptr_eq(&unchanged, &existing));
    }
}

#[test]
fn the_document_cannot_change_the_approved_service_contract() {
    let host = Host {
        document: Arc::new(Source("project_document", 2.into())),
    };
    let build = |bytes: &[u8]| {
        EmbeddedConnect::from_requirements(SessionId::new(), "launch-brief", MEMBER, bytes, &host)
    };
    for (pointer, value) in [
        ("/schema_version", json!(2)),
        ("/project", json!("other")),
        ("/needs/0/purpose", json!("other")),
        ("/needs/0/resource", json!("other")),
        ("/needs/0/effect", json!("write")),
        ("/needs/0/role", json!("agent_frontend")),
        ("/may_request/0/review", Value::Null),
        ("/may_request/0/review", json!("self")),
    ] {
        let mut modified: Value = serde_json::from_slice(PLAN).unwrap();
        *modified.pointer_mut(pointer).unwrap() = value;
        assert!(
            build(&serde_json::to_vec(&modified).unwrap()).is_err(),
            "{pointer}"
        );
    }
    let mut needs_only: Value = serde_json::from_slice(PLAN).unwrap();
    needs_only["may_request"] = json!([]);
    let connect = build(&serde_json::to_vec(&needs_only).unwrap())
        .unwrap()
        .unwrap();
    let options = install(connect);
    assert!(options.grant_gated_tools.is_none());
    let leaf = options.host_tools.unwrap();
    assert_eq!(leaf.tools().len(), 1);
    assert_eq!(leaf.tools()[0].name, "channel_history");
}
