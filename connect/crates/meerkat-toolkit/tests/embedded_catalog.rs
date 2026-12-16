#![cfg(not(target_arch = "wasm32"))]

use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, SessionId, ToolCallView, ToolCatalogCapabilities, ToolCatalogEntry,
    ToolDef, ToolDispatchContext, ToolDispatchOutcome, ToolError, ToolGatewayBuilder,
    ToolProvenance, ToolSourceKind,
};
use meerkat_toolkit::embedded::{EmbeddedConnect, PreparedRead, ReviewDecision};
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

// Output of compile_requirements() for Forge's launch-brief blueprint. The
// consumer uses a fixed artifact so a Rust build needs neither Python nor Forge.
const PLAN: &[u8] = include_bytes!("data/launch-brief.json");
const MEMBER: &str = "researcher:main";

struct Host {
    approved: Arc<Source>,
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
            Some(self.approved.clone())
        } else {
            None
        }
    }
}

#[tokio::test]
async fn host_projects_needs_but_requires_operator_authority_for_later_reads() {
    let session = SessionId::new();
    let host = Host {
        approved: Arc::new(Source("project_document", 0.into())),
    };
    let leaf =
        EmbeddedConnect::from_requirements(session.clone(), "launch-brief", MEMBER, PLAN, &host)
            .unwrap()
            .unwrap();
    let context = ToolDispatchContext::default().with_runtime_identity(session, None);
    let visible = |name: &str| leaf.tools().iter().any(|def| def.name.as_str() == name);
    assert!(visible("channel_history"));
    assert!(!visible("project_document"));
    let read = call("channel_history", RawValue::NULL);
    assert!(leaf.dispatch_with_context(read, &context).await.is_ok());
    let scope = RawValue::from_string(
        json!({"operation":"documents.read","resource":"project-documents"}).to_string(),
    )
    .unwrap();
    let request = call("tools_request", &scope);
    let issue = || async {
        let result = leaf.dispatch_with_context(request, &context).await.unwrap();
        serde_json::from_str::<Value>(&result.result.text_content()).unwrap()
    };
    let response = issue().await;
    assert_eq!(response["status"], "pending_review");
    assert!(response.get("tool").is_none());
    assert_eq!(response, issue().await);
    let [pending] = leaf.pending_reviews().try_into().unwrap();
    let principal = meerkat_core::PrincipalRef::in_domain(
        meerkat_core::PrincipalKind::Human,
        "another",
        meerkat_core::TrustDomainId::new("oidc-issuer:https://issuer.example").unwrap(),
    )
    .unwrap();
    let other = context
        .clone()
        .with_requester(Some(meerkat_core::TurnRequester::direct(principal)));
    assert!(leaf.dispatch_with_context(request, &other).await.is_err());
    assert_eq!(pending.purpose.as_str(), "decision-context");
    assert_eq!(response["request_id"], pending.request_id.to_string());
    let args = RawValue::from_string(json!({"request_id":pending.request_id}).to_string()).unwrap();
    let status = || async {
        let result = leaf
            .dispatch_with_context(call("tools_status", &args), &context)
            .await
            .unwrap();
        serde_json::from_str::<Value>(&result.result.text_content()).unwrap()
    };
    assert_eq!(status().await, response);
    assert!(
        leaf.dispatch_with_context(call("tools_status", &args), &other)
            .await
            .is_err()
    );
    assert!(!leaf.settle_review(&pending, ReviewDecision::Approve { revision: 5 }));
    host.approved.1.store(5, Ordering::SeqCst);
    leaf.poll_external_updates().await;
    assert_eq!(issue().await, response);
    assert!(!visible("project_document"));
    let mut wrong = pending.clone();
    wrong.session = SessionId::new();
    assert!(!leaf.settle_review(&wrong, ReviewDecision::Deny));
    assert!(!leaf.settle_review(&pending, ReviewDecision::Approve { revision: 4 }));
    assert!(leaf.settle_review(&pending, ReviewDecision::Approve { revision: 5 }));
    assert!(!leaf.settle_review(&pending, ReviewDecision::Deny));
    assert!(leaf.pending_reviews().is_empty());
    assert_eq!(status().await["status"], "staged");
    assert!(!visible("project_document"));
    leaf.poll_external_updates().await;
    assert!(visible("project_document"));
    assert_eq!(status().await["status"], "published");
    let document = call("project_document", RawValue::NULL);
    assert!(leaf.dispatch_with_context(document, &other).await.is_err());
    assert!(leaf.dispatch_with_context(document, &context).await.is_ok());
    host.approved.1.store(0, Ordering::SeqCst);
    let replacement = issue().await;
    assert_eq!(replacement["status"], "pending_review");
    assert_ne!(replacement["request_id"], response["request_id"]);
    let [next] = leaf.pending_reviews().try_into().unwrap();
    host.approved.1.store(6, Ordering::SeqCst);
    assert!(!leaf.settle_review(&pending, ReviewDecision::Approve { revision: 6 }));
    assert!(leaf.settle_review(&next, ReviewDecision::Deny));
    assert_eq!(issue().await["status"], "denied");
    assert!(!leaf.settle_review(&next, ReviewDecision::Approve { revision: 6 }));
    leaf.poll_external_updates().await;
    assert!(!visible("project_document"));
    host.approved.1.store(0, Ordering::SeqCst);
    assert!(!visible("project_document"));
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
fn the_document_cannot_change_the_approved_service_contract() {
    let host = Host {
        approved: Arc::new(Source("project_document", 2.into())),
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
    let leaf = build(&serde_json::to_vec(&needs_only).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(leaf.tools().len(), 1);
    assert_eq!(leaf.tools()[0].name, "channel_history");
}
