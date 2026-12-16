//! Review recovery at the embedded dispatcher boundary. Each open constructs a
//! new dispatcher and a new SQLite connection. Only the host's account and the
//! durable database survive across opens.
#![cfg(not(target_arch = "wasm32"))]

use std::sync::{
    Arc,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};

use async_trait::async_trait;
use meerkat_core::{
    AgentToolDispatcher, PrincipalKind, PrincipalRef, SessionId, ToolCallView, ToolDef,
    ToolDispatchContext, ToolError, TrustDomainId, TurnRequester,
};
use meerkat_toolkit::embedded::{
    EmbeddedConnect, PendingRead, PreparedRead, ReadIntent, ReadResolver, RecoveryError,
    ReviewDecision,
};
use serde_json::{Value, json};
use toolkit_store::SqliteStore;
use uuid::Uuid;

const TOOL: &str = "project_document";
const PROJECT: &str = "launch-brief";
const MEMBER: &str = "researcher:main";
const PURPOSE: &str = "decision-context";
const REALM: &str = "demo";
const APPROVE: ReviewDecision = ReviewDecision::Approve { revision: 3 };

struct Account {
    name: &'static str,
    revision: AtomicU64,
    rotate_on_next_check: std::sync::atomic::AtomicBool,
    reads: AtomicUsize,
}

#[async_trait]
impl PreparedRead for Account {
    fn definition(&self) -> ToolDef {
        ToolDef::new(
            self.name,
            "Read the project document",
            json!({"type":"object"}),
        )
    }

    fn current_revision(&self) -> Option<u64> {
        let revision = self.revision.load(Ordering::SeqCst);
        if self.rotate_on_next_check.swap(false, Ordering::SeqCst) {
            self.revision.store(revision + 1, Ordering::SeqCst);
        }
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
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(json!({"title": "Launch plan"}))
    }
}

struct Host {
    directory: tempfile::TempDir,
    account: Arc<Account>,
    session: SessionId,
    generation: Uuid,
}

impl ReadResolver for Host {
    fn required(&self, _: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        None
    }

    fn operator_reviewed(&self, intent: ReadIntent<'_>) -> Option<Arc<dyn PreparedRead>> {
        assert_eq!(intent.session, &self.session);
        assert_eq!(intent.access.operation.as_str(), "documents.read");
        assert_eq!(intent.access.resource.as_str(), "project-documents");
        Some(self.account.clone())
    }
}

impl Host {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        SqliteStore::open(directory.path().join("reviews.sqlite")).unwrap();
        Self {
            directory,
            account: Arc::new(Account {
                name: TOOL,
                revision: 3.into(),
                rotate_on_next_check: false.into(),
                reads: 0.into(),
            }),
            session: SessionId::new(),
            generation: Uuid::new_v4(),
        }
    }

    async fn open(&self) -> Result<EmbeddedConnect, RecoveryError> {
        self.open_as(REALM, PROJECT, MEMBER, PURPOSE).await
    }

    async fn open_as(
        &self,
        realm: &str,
        project: &str,
        member: &str,
        purpose: &str,
    ) -> Result<EmbeddedConnect, RecoveryError> {
        let store =
            SqliteStore::open_existing(self.directory.path().join("reviews.sqlite")).unwrap();
        let mut plan: Value =
            serde_json::from_slice(include_bytes!("data/launch-brief.json")).unwrap();
        plan["needs"] = json!([]);
        plan["project"] = json!(project);
        plan["may_request"][0]["member"] = json!(member);
        plan["may_request"][0]["purpose"] = json!(purpose);
        let leaf = EmbeddedConnect::from_requirements(
            self.session.clone(),
            project,
            member,
            &serde_json::to_vec(&plan).unwrap(),
            self,
        )
        .unwrap()
        .unwrap();
        leaf.with_review_store(Arc::new(store), realm, self.generation)
            .await
    }

    fn context(&self, name: &str) -> ToolDispatchContext {
        let principal = PrincipalRef::in_domain(
            PrincipalKind::Human,
            name,
            TrustDomainId::new("oidc-issuer:https://issuer.example").unwrap(),
        )
        .unwrap();
        ToolDispatchContext::default()
            .with_runtime_identity(self.session.clone(), None)
            .with_requester(Some(TurnRequester::direct(principal)))
    }

    async fn request(&self, leaf: &EmbeddedConnect) -> PendingRead {
        let receipt = dispatch(
            leaf,
            &self.context("reader"),
            "request-42",
            "tools_request",
            json!({"operation":"documents.read", "resource":"project-documents"}),
        )
        .await
        .unwrap();
        let [pending] = leaf.pending_reviews().try_into().unwrap();
        assert_eq!(pending.call_id, "request-42");
        assert_eq!(pending.session, self.session);
        assert_eq!(
            pending.requester.as_ref(),
            self.context("reader").requester()
        );
        assert_eq!(receipt["status"], "pending_review");
        assert_eq!(receipt["request_id"], pending.request_id.to_string());
        pending
    }

    async fn status(
        &self,
        leaf: &EmbeddedConnect,
        pending: &PendingRead,
    ) -> Result<Value, ToolError> {
        dispatch(
            leaf,
            &self.context("reader"),
            "status",
            "tools_status",
            json!({"request_id": pending.request_id}),
        )
        .await
    }

    async fn read(&self, leaf: &EmbeddedConnect) -> Result<Value, ToolError> {
        dispatch(leaf, &self.context("reader"), "read", TOOL, json!({})).await
    }
}

async fn dispatch(
    leaf: &EmbeddedConnect,
    context: &ToolDispatchContext,
    id: &str,
    name: &str,
    args: Value,
) -> Result<Value, ToolError> {
    let args = serde_json::value::to_raw_value(&args).unwrap();
    let outcome = leaf
        .dispatch_with_context(
            ToolCallView {
                name,
                id,
                args: &args,
            },
            context,
        )
        .await?;
    assert!(!outcome.result.is_error);
    Ok(serde_json::from_str(&outcome.result.text_content()).unwrap())
}

fn visible(leaf: &EmbeddedConnect) -> bool {
    leaf.tools().iter().any(|tool| tool.name == TOOL)
}

#[tokio::test]
async fn pending_identity_survives_restart_and_only_one_connection_can_approve() {
    let host = Host::new();
    let pending = {
        let leaf = host.open().await.unwrap();
        use meerkat_core::ToolMutationClass;
        assert_eq!(
            leaf.tool_mutation_class("tools_request"),
            ToolMutationClass::Mutating
        );
        assert_eq!(
            leaf.tool_mutation_class("tools_status"),
            ToolMutationClass::ReadOnly
        );
        assert_eq!(leaf.tool_mutation_class(TOOL), ToolMutationClass::ReadOnly);
        let pending = host.request(&leaf).await;
        assert!(!leaf.settle_review(&pending, APPROVE));
        pending
    };
    {
        let first = host.open().await.unwrap();
        let second = host.open().await.unwrap();
        assert_eq!(first.pending_reviews(), [pending.clone()]);
        assert_eq!(host.request(&second).await, pending);
        first.poll_external_updates().await;
        assert!(!visible(&first));
        assert_eq!(
            host.status(&first, &pending).await.unwrap()["status"],
            "pending_review"
        );
        let mut wrong = pending.clone();
        wrong.call_id.push_str("-other");
        assert!(
            !first
                .settle_persisted_review(&wrong, APPROVE)
                .await
                .unwrap()
        );
        let (a, b) = tokio::join!(
            first.settle_persisted_review(&pending, APPROVE),
            second.settle_persisted_review(&pending, APPROVE),
        );
        assert_ne!(a.unwrap(), b.unwrap(), "exactly one decision committed");
        assert!(first.pending_reviews().is_empty() && second.pending_reviews().is_empty());
        assert!(!visible(&first) && !visible(&second));
        // Drop both connections before the first publication.
    }
    for attempt in 0..2 {
        let leaf = host.open().await.unwrap();
        assert!(leaf.pending_reviews().is_empty());
        assert!(
            !leaf
                .settle_persisted_review(&pending, ReviewDecision::Deny)
                .await
                .unwrap()
        );
        assert_eq!(
            host.status(&leaf, &pending).await.unwrap()["status"],
            "staged"
        );
        assert!(!visible(&leaf));
        assert!(host.read(&leaf).await.is_err());
        leaf.poll_external_updates().await;
        assert!(visible(&leaf));
        assert_eq!(
            host.status(&leaf, &pending).await.unwrap()["status"],
            "published"
        );
        assert!(
            dispatch(&leaf, &host.context("another"), "other", TOOL, json!({}))
                .await
                .is_err()
        );
        assert_eq!(host.account.reads.load(Ordering::SeqCst), attempt);
        if attempt == 0 {
            assert_eq!(host.read(&leaf).await.unwrap()["title"], "Launch plan");
        }
    }
    assert_eq!(host.account.reads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_denial_survives_a_later_live_grant_and_cannot_be_reversed_by_replay() {
    let host = Host::new();
    host.account.revision.store(0, Ordering::SeqCst);
    let pending = {
        let leaf = host.open().await.unwrap();
        let pending = host.request(&leaf).await;
        assert!(
            leaf.settle_persisted_review(&pending, ReviewDecision::Deny)
                .await
                .unwrap()
        );
        pending
    };
    host.account.revision.store(3, Ordering::SeqCst);
    let leaf = host.open().await.unwrap();
    assert!(leaf.pending_reviews().is_empty());
    assert!(
        !leaf
            .settle_persisted_review(&pending, APPROVE)
            .await
            .unwrap()
    );
    let denied = host.status(&leaf, &pending).await.unwrap();
    assert_eq!(denied["status"], "denied");
    assert_eq!(denied["request_id"], pending.request_id.to_string());
    let retry = dispatch(
        &leaf,
        &host.context("reader"),
        "request-42",
        "tools_request",
        json!({"operation":"documents.read", "resource":"project-documents"}),
    )
    .await
    .unwrap();
    assert_eq!(retry, denied);
    leaf.poll_external_updates().await;
    assert!(!visible(&leaf));
    assert!(host.read(&leaf).await.is_err());
    assert_eq!(host.account.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn changed_revision_refuses_restore_and_new_generation_has_no_previous_rights() {
    let mut host = Host::new();
    let old = {
        let leaf = host.open().await.unwrap();
        let pending = host.request(&leaf).await;
        assert!(
            leaf.settle_persisted_review(&pending, APPROVE)
                .await
                .unwrap()
        );
        pending
    };
    host.account.revision.store(4, Ordering::SeqCst);
    assert!(matches!(
        host.open().await,
        Err(RecoveryError::StaleRevision)
    ));
    host.generation = Uuid::new_v4();
    let fresh = host.open().await.unwrap();
    fresh.poll_external_updates().await;
    assert!(!visible(&fresh));
    assert!(host.status(&fresh, &old).await.is_err());
    let current = host.request(&fresh).await;
    assert_ne!(old.request_id, current.request_id);
    assert!(
        !fresh
            .settle_persisted_review(&old, ReviewDecision::Approve { revision: 4 })
            .await
            .unwrap()
    );
    assert_eq!(fresh.pending_reviews(), [current]);
    assert!(host.read(&fresh).await.is_err());
    assert_eq!(host.account.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn another_realm_project_member_or_session_cannot_observe_a_pending_review() {
    let mut host = Host::new();
    let pending = host.request(&host.open().await.unwrap()).await;
    for (realm, project, member) in [
        ("another", PROJECT, MEMBER),
        (REALM, "another-project", MEMBER),
        (REALM, PROJECT, "researcher:other"),
    ] {
        let leaf = host.open_as(realm, project, member, PURPOSE).await.unwrap();
        assert!(leaf.pending_reviews().is_empty());
        assert!(host.status(&leaf, &pending).await.is_err());
        assert!(
            !leaf
                .settle_persisted_review(&pending, APPROVE)
                .await
                .unwrap()
        );
    }
    host.session = SessionId::new();
    let leaf = host.open().await.unwrap();
    assert!(leaf.pending_reviews().is_empty());
    assert!(host.status(&leaf, &pending).await.is_err());
}

#[tokio::test]
async fn a_review_cannot_move_to_a_different_purpose_or_tool_definition() {
    let mut host = Host::new();
    let leaf = host.open().await.unwrap();
    let pending = host.request(&leaf).await;
    assert!(
        leaf.settle_persisted_review(&pending, APPROVE)
            .await
            .unwrap()
    );
    drop(leaf);
    assert!(matches!(
        host.open_as(REALM, PROJECT, MEMBER, "another-purpose")
            .await,
        Err(RecoveryError::Mismatch)
    ));
    Arc::get_mut(&mut host.account).unwrap().name = "other_document";
    assert!(matches!(host.open().await, Err(RecoveryError::Mismatch)));
    assert_eq!(host.account.reads.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn rotation_during_commit_retires_the_already_decided_proposal() {
    let host = Host::new();
    let leaf = host.open().await.unwrap();
    let pending = host.request(&leaf).await;
    host.account
        .rotate_on_next_check
        .store(true, Ordering::SeqCst);
    assert!(matches!(
        leaf.settle_persisted_review(&pending, APPROVE).await,
        Err(RecoveryError::StaleRevision)
    ));
    assert!(leaf.pending_reviews().is_empty());
    assert_eq!(
        host.status(&leaf, &pending).await.unwrap()["status"],
        "stale"
    );
    assert!(
        !leaf
            .settle_persisted_review(&pending, ReviewDecision::Deny)
            .await
            .unwrap()
    );
    leaf.poll_external_updates().await;
    assert!(!visible(&leaf));
    assert!(matches!(
        host.open().await,
        Err(RecoveryError::StaleRevision)
    ));
}

#[tokio::test]
async fn competing_approval_and_denial_observe_the_same_winner_after_reopen() {
    let host = Host::new();
    let first = host.open().await.unwrap();
    let pending = host.request(&first).await;
    let second = host.open().await.unwrap();
    let (a, b) = tokio::join!(
        first.settle_persisted_review(&pending, APPROVE),
        second.settle_persisted_review(&pending, ReviewDecision::Deny),
    );
    let approved = a.unwrap();
    assert_ne!(approved, b.unwrap());
    for leaf in [first, second, host.open().await.unwrap()] {
        assert!(leaf.pending_reviews().is_empty());
        assert!(!visible(&leaf));
        leaf.poll_external_updates().await;
        assert_eq!(visible(&leaf), approved);
        let status = host.status(&leaf, &pending).await.unwrap();
        assert_eq!(
            status["status"],
            if approved { "published" } else { "denied" }
        );
        assert_eq!(host.read(&leaf).await.is_ok(), approved);
    }
}
