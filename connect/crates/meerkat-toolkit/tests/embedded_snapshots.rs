#![cfg(not(target_arch = "wasm32"))]

use std::{
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use meerkat_core::{
    AgentToolDispatcher, SessionId, ToolCallView, ToolDispatchContext, ToolError,
    service::SessionBuildOptions, tool_grant::GrantGatedTools,
};
use meerkat_toolkit::embedded::{
    Id, PlanError, ReadPlan, RegistrationError, SnapshotCatalog, SnapshotScope,
};
use serde_json::{Value, json};

const MEMBER: &str = "researcher:main";

fn fixture(reviewed: bool) -> (ReadPlan, SnapshotScope) {
    let mut doc: Value = serde_json::from_slice(include_bytes!("data/launch-brief.json")).unwrap();
    doc[if reviewed { "needs" } else { "may_request" }] = json!([]);
    let plan = ReadPlan::parse("launch-brief", &serde_json::to_vec(&doc).unwrap()).unwrap();
    let row = plan.requirements().unwrap().next().unwrap();
    let scope = SnapshotScope {
        project: row.project.clone(),
        member: row.member.clone(),
        access: row.access.clone(),
        purpose: row.purpose.clone(),
        operator_reviewed: reviewed,
    };
    (plan, scope)
}

fn register(
    catalog: &mut SnapshotCatalog,
    scope: SnapshotScope,
    permits: impl Fn(&ToolDispatchContext) -> bool + Send + Sync + 'static,
) -> Result<(), RegistrationError> {
    catalog.insert(
        scope,
        "snapshot",
        "Read the snapshot",
        NonZeroU64::new(7).unwrap(),
        json!({"launch":"Friday"}),
        permits,
    )
}

fn bind_required(
    plan: &ReadPlan,
    catalog: &SnapshotCatalog,
) -> (Arc<dyn AgentToolDispatcher>, ToolDispatchContext) {
    let session = SessionId::new();
    let mut build = SessionBuildOptions::default();
    plan.for_member(session.clone(), MEMBER, catalog)
        .unwrap()
        .unwrap()
        .install(&mut build)
        .unwrap();
    assert!(build.grant_gated_tools.is_none());
    (
        build.host_tools.unwrap(),
        ToolDispatchContext::default().with_runtime_identity(session, None),
    )
}

async fn call(
    leaf: &dyn AgentToolDispatcher,
    context: &ToolDispatchContext,
    args: Value,
) -> Result<Value, ToolError> {
    let args = serde_json::value::to_raw_value(&args).unwrap();
    let call = ToolCallView {
        id: "read",
        name: "snapshot",
        args: &args,
    };
    let outcome = leaf.dispatch_with_context(call, context).await?;
    assert!(!outcome.result.is_error);
    Ok(serde_json::from_str(&outcome.result.text_content()).unwrap())
}

#[test]
fn preflight_and_resolution_require_the_same_exact_scope() {
    let changes: [fn(&mut SnapshotScope); 6] = [
        |s| s.project = Id::new("other-project").unwrap(),
        |s| s.member = Id::new("researcher:other").unwrap(),
        |s| s.access.operation = Id::new("other.read").unwrap(),
        |s| s.access.resource = Id::new("other-resource").unwrap(),
        |s| s.purpose = Id::new("other-purpose").unwrap(),
        |s| s.operator_reviewed = !s.operator_reviewed,
    ];
    for reviewed in [false, true] {
        let (plan, scope) = fixture(reviewed);
        let row = plan.requirements().unwrap().next().unwrap();
        for change in changes {
            let mut catalog = SnapshotCatalog::default();
            let mut other = scope.clone();
            change(&mut other);
            register(&mut catalog, other, |_| true).unwrap();
            assert!(!catalog.contains(&row));
            assert!(matches!(
                plan.for_member(SessionId::new(), MEMBER, &catalog),
                Err(PlanError::Unresolved)
            ));
        }
    }
}

#[tokio::test]
async fn startup_snapshot_rejects_replacement_and_accepts_only_an_empty_object() {
    let (plan, scope) = fixture(false);
    let mut catalog = SnapshotCatalog::default();
    register(&mut catalog, scope.clone(), |_| true).unwrap();
    assert!(register(&mut catalog, scope, |_| false).is_err());
    let (leaf, context) = bind_required(&plan, &catalog);
    for args in [
        json!(null),
        json!([]),
        json!(""),
        json!(0),
        json!(false),
        json!({"resource":"other"}),
    ] {
        assert!(matches!(
            call(leaf.as_ref(), &context, args).await,
            Err(ToolError::InvalidArguments { .. })
        ));
    }
    assert_eq!(
        call(leaf.as_ref(), &context, json!({})).await.unwrap(),
        json!({"launch":"Friday"})
    );
}

#[tokio::test]
async fn required_snapshots_check_the_session_live_policy_and_revocation_on_every_call() {
    let (plan, scope) = fixture(false);
    let row = plan.requirements().unwrap().next().unwrap();
    let mut catalog = SnapshotCatalog::default();
    let allowed = Arc::new(AtomicBool::new(false));
    let policy = allowed.clone();
    register(&mut catalog, scope.clone(), move |_| {
        policy.load(Ordering::SeqCst)
    })
    .unwrap();
    assert!(catalog.contains(&row));
    let (leaf, context) = bind_required(&plan, &catalog);
    let (sibling, other) = bind_required(&plan, &catalog);
    let read = || call(leaf.as_ref(), &context, json!({}));
    assert!(read().await.is_err());
    allowed.store(true, Ordering::SeqCst);
    assert_eq!(read().await.unwrap(), json!({"launch":"Friday"}));
    assert!(call(leaf.as_ref(), &other, json!({})).await.is_err());
    assert!(call(sibling.as_ref(), &context, json!({})).await.is_err());
    assert!(call(sibling.as_ref(), &other, json!({})).await.is_ok());

    allowed.store(false, Ordering::SeqCst);
    assert!(read().await.is_err());
    allowed.store(true, Ordering::SeqCst);
    assert!(read().await.is_ok());
    assert!(catalog.revoke(&scope));
    assert!(!catalog.contains(&row));
    assert!(matches!(read().await, Err(ToolError::AccessDenied { .. })));
    assert!(call(sibling.as_ref(), &other, json!({})).await.is_err());
    assert_eq!(leaf.execution_binding_epoch("snapshot"), 0);
    assert!(matches!(
        plan.for_member(SessionId::new(), MEMBER, &catalog),
        Err(PlanError::Unresolved)
    ));
    assert!(register(&mut catalog, scope, |_| true).is_err());
}

#[test]
fn reviewed_snapshots_install_the_native_gate_in_each_session() {
    let (plan, scope) = fixture(true);
    let mut catalog = SnapshotCatalog::default();
    register(&mut catalog, scope.clone(), |_| true).unwrap();
    for _ in 0..2 {
        let mut build = SessionBuildOptions::default();
        plan.for_member(SessionId::new(), MEMBER, &catalog)
            .unwrap()
            .unwrap()
            .install(&mut build)
            .unwrap();
        assert_eq!(
            build.grant_gated_tools,
            Some(GrantGatedTools::default().with_tool("snapshot"))
        );
        let tools = build.host_tools.unwrap();
        assert_eq!(tools.tools().len(), 1);
        assert_eq!(tools.tools()[0].name, "snapshot");
    }
    assert!(catalog.revoke(&scope));
    assert!(matches!(
        plan.for_member(SessionId::new(), MEMBER, &catalog),
        Err(PlanError::Unresolved)
    ));
}
