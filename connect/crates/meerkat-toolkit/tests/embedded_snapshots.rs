#![cfg(not(target_arch = "wasm32"))]

use std::{
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use meerkat_core::{AgentToolDispatcher, SessionId, ToolCallView, ToolDispatchContext, ToolError};
use meerkat_toolkit::embedded::{
    EmbeddedConnect, Id, PlanError, ReadPlan, RegistrationError, ReviewDecision, SnapshotCatalog,
    SnapshotScope,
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

fn bind(plan: &ReadPlan, catalog: &SnapshotCatalog) -> (EmbeddedConnect, ToolDispatchContext) {
    let session = SessionId::new();
    let leaf = plan
        .for_member(session.clone(), MEMBER, catalog)
        .unwrap()
        .unwrap();
    (
        leaf,
        ToolDispatchContext::default().with_runtime_identity(session, None),
    )
}

async fn call(
    leaf: &EmbeddedConnect,
    context: &ToolDispatchContext,
    name: &str,
    args: Value,
) -> Result<Value, ToolError> {
    let args = serde_json::value::to_raw_value(&args).unwrap();
    let call = ToolCallView {
        id: name,
        name,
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
    let (leaf, context) = bind(&plan, &catalog);
    for args in [
        json!(null),
        json!([]),
        json!(""),
        json!(0),
        json!(false),
        json!({"resource":"other"}),
    ] {
        assert!(matches!(
            call(&leaf, &context, "snapshot", args).await,
            Err(ToolError::InvalidArguments { .. })
        ));
    }
    assert_eq!(
        call(&leaf, &context, "snapshot", json!({})).await.unwrap(),
        json!({"launch":"Friday"})
    );
}

#[tokio::test]
async fn review_is_session_local_and_live_policy_and_revocation_still_apply() {
    let (plan, scope) = fixture(true);
    let row = plan.requirements().unwrap().next().unwrap();
    let mut catalog = SnapshotCatalog::default();
    let allowed = Arc::new(AtomicBool::new(false));
    let policy = allowed.clone();
    register(&mut catalog, scope.clone(), move |_| {
        policy.load(Ordering::SeqCst)
    })
    .unwrap();
    assert!(catalog.contains(&row));
    let (leaf, context) = bind(&plan, &catalog);
    let (sibling, other) = bind(&plan, &catalog);
    let request = || call(&leaf, &context, "tools_request", json!(scope.access));
    let read = || call(&leaf, &context, "snapshot", json!({}));
    assert!(request().await.is_err());
    assert!(leaf.pending_reviews().is_empty());
    allowed.store(true, Ordering::SeqCst);
    assert!(
        call(
            &leaf,
            &context,
            "tools_request",
            json!([scope.access.operation, scope.access.resource])
        )
        .await
        .is_err()
    );
    assert!(leaf.pending_reviews().is_empty());
    assert_eq!(request().await.unwrap()["status"], "pending_review");
    let [pending] = leaf.pending_reviews().try_into().unwrap();
    assert!(
        call(&leaf, &context, "tools_status", json!([pending.request_id]))
            .await
            .is_err()
    );
    assert_eq!(
        call(
            &leaf,
            &context,
            "tools_status",
            json!({"request_id": pending.request_id})
        )
        .await
        .unwrap()["status"],
        "pending_review"
    );
    let approve = ReviewDecision::Approve { revision: 7 };
    assert!(!sibling.settle_review(&pending, approve));
    assert!(leaf.settle_review(&pending, approve));
    assert!(read().await.is_err());
    leaf.poll_external_updates().await;
    sibling.poll_external_updates().await;
    assert_eq!(read().await.unwrap(), json!({"launch":"Friday"}));
    assert!(call(&leaf, &other, "snapshot", json!({})).await.is_err());
    assert!(call(&sibling, &other, "snapshot", json!({})).await.is_err());

    allowed.store(false, Ordering::SeqCst);
    assert!(read().await.is_err());
    allowed.store(true, Ordering::SeqCst);
    assert!(read().await.is_ok());
    assert!(catalog.revoke(&scope));
    assert!(!catalog.contains(&row));
    assert!(matches!(read().await, Err(ToolError::AccessDenied { .. })));
    assert!(request().await.is_err());
    assert_eq!(leaf.execution_binding_epoch("snapshot"), 0);
    assert!(matches!(
        plan.for_member(SessionId::new(), MEMBER, &catalog),
        Err(PlanError::Unresolved)
    ));
    assert!(register(&mut catalog, scope, |_| true).is_err());
}
