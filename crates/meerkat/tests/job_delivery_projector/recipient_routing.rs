//! Recipient routing on a store shared by several processes (#1813).
//!
//! Each recipient of a delivery row is applied by the runtime owner hosting
//! the recipient's own session, never by the origin row's process. These
//! tests drive the applier with a scripted router standing in for each
//! process:
//! - a pass with nothing it may apply issues no delivery-authority input;
//! - a cold claim another process holds is refused before any input;
//! - the residual race inside a sink degrades to a skip, never a settlement;
//! - two processes serving different recipients of one row finish it
//!   between them, each recipient applied exactly once;
//! - cold recipients wait for the cold-delivery owner.

use std::collections::HashMap;

use super::*;
use meerkat::{DeliveryRoute, JobDeliveryRouter};
use meerkat_runtime::{
    HostingCapability, HostingClaim, HostingOwner, HostingRefused, RuntimeDeliveryRecipient,
    RuntimeDeliveryRecord, RuntimeStore, ServedElsewhere,
};

/// How one scripted process routes a recipient session.
#[derive(Clone, Copy, Debug)]
enum Route {
    Here,
    Elsewhere,
    /// Not held in this process, and free: a cold owner's claim succeeds.
    Unserved,
    /// Not held in this process, and another process holds the session's
    /// claim: a cold owner's claim attempt is refused.
    UnservedHeldByPeer,
    /// Not held in this process and claimable, but another runtime owner
    /// takes the session inside the sink: the sink refuses `ServedElsewhere`.
    UnservedRaced,
}

struct RacedSink;

#[async_trait::async_trait]
impl JobDeliverySink for RacedSink {
    async fn apply(
        &self,
        application: JobDeliveryApplication,
    ) -> Result<(), JobDeliveryApplyError> {
        let session_id = match &application {
            JobDeliveryApplication::Record { subscription, .. }
            | JobDeliveryApplication::Notification { subscription, .. }
            | JobDeliveryApplication::Event { subscription, .. } => {
                subscription.session_id().clone()
            }
        };
        Err(JobDeliveryApplyError::ServedElsewhere { session_id })
    }
}

struct ScriptedRouter {
    routes: HashMap<SessionId, Route>,
    sink: Arc<RecordingDeliverySink>,
    owner: HostingOwner,
    cold_claims: std::sync::Mutex<Vec<SessionId>>,
}

impl ScriptedRouter {
    fn route_of(&self, recipient: &SessionId) -> Route {
        self.routes.get(recipient).copied().unwrap_or(Route::Here)
    }
}

#[async_trait::async_trait]
impl JobDeliveryRouter for ScriptedRouter {
    async fn route(&self, recipient: &SessionId) -> Option<DeliveryRoute> {
        let sink: Arc<dyn JobDeliverySink> = self.sink.clone();
        Some(match self.route_of(recipient) {
            Route::Here => DeliveryRoute::ServedHere(sink),
            Route::Elsewhere => DeliveryRoute::ServedElsewhere,
            Route::Unserved | Route::UnservedHeldByPeer => DeliveryRoute::Unserved(sink),
            Route::UnservedRaced => DeliveryRoute::Unserved(Arc::new(RacedSink)),
        })
    }

    async fn claim_cold(
        &self,
        recipient: &SessionId,
    ) -> Option<Result<HostingClaim, HostingRefused>> {
        self.cold_claims
            .lock()
            .expect("cold claims")
            .push(recipient.clone());
        Some(match self.route_of(recipient) {
            Route::UnservedHeldByPeer => Err(HostingRefused::ServedElsewhere(ServedElsewhere {
                session_id: recipient.clone(),
            })),
            _ => meerkat_runtime::grant_session_hosting(
                &HostingCapability::ProcessLocal,
                &self.owner,
                recipient,
            ),
        })
    }
}

struct Fixture {
    store: Arc<InMemoryRuntimeStore>,
    inbox: RuntimeDeliveryInbox,
    runtime_id: LogicalRuntimeId,
    x: SessionId,
    y: SessionId,
}

impl Fixture {
    /// One completed job whose row (in the origin's inbox) has two
    /// Notification recipients, sessions `x` and `y`.
    async fn new() -> Self {
        Self::for_origin(None).await
    }

    async fn member() -> Self {
        let member = meerkat::member_delivery_address(
            "team",
            "6a1d3c58-2f0e-4b7a-9c41-8e5d2b0f7a13"
                .parse()
                .expect("incarnation"),
            &SessionId::new().to_string(),
            1,
        )
        .expect("member address");
        Self::for_origin(Some(member)).await
    }

    async fn for_origin(member: Option<LogicalRuntimeId>) -> Self {
        let job_store = Arc::new(MemoryDetachedJobStore::new());
        let jobs = DetachedJobService::new(job_store.clone());
        let store = Arc::new(InMemoryRuntimeStore::new());
        let inbox = RuntimeDeliveryInbox::new(store.clone());
        let origin = SessionId::new();
        let mut job_spec = spec("routed-recipients", origin.clone());
        let x = if let Some(member) = &member {
            job_spec = job_spec.with_origin_member_id(
                meerkat::OriginMemberId::new(member.0.clone()).expect("member"),
            );
            origin.clone()
        } else {
            SessionId::new()
        };
        let y = SessionId::new();
        let receipt = jobs.submit(job_spec).await.expect("submit job");
        for (id, session) in [("x", &x), ("y", &y)] {
            jobs.subscribe(
                &receipt.job_id,
                JobSubscription::new(
                    JobSubscriptionId::new(id).expect("subscription id"),
                    session.clone(),
                    JobDeliveryKind::Notification,
                ),
            )
            .await
            .expect("subscribe");
        }
        let claim = jobs
            .claim_attempt(
                &receipt.job_id,
                AttemptClaim::new(
                    WorkerId::new("routing-worker").expect("worker"),
                    1,
                    100,
                    RunnerHandleRef::new("routing-handle").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        jobs.complete_attempt(
            &receipt.job_id,
            (&claim).into(),
            2,
            Some(JobResultRef::new("routed-result").expect("result")),
        )
        .await
        .expect("complete");
        let projected = JobOutboxProjector::new(job_store, inbox.clone())
            .project_pending(10)
            .await
            .expect("project");
        assert_eq!(projected.projected.len(), 1);
        Self {
            store,
            inbox,
            runtime_id: member.unwrap_or_else(|| LogicalRuntimeId::for_session(&origin)),
            x,
            y,
        }
    }

    fn applier(
        &self,
        routes: &[(&SessionId, Route)],
        applies_cold_deliveries: bool,
    ) -> (JobRuntimeDeliveryApplier, Arc<RecordingDeliverySink>) {
        let (applier, sink, _router) = self.applier_with_router(routes, applies_cold_deliveries);
        (applier, sink)
    }

    fn applier_with_router(
        &self,
        routes: &[(&SessionId, Route)],
        applies_cold_deliveries: bool,
    ) -> (
        JobRuntimeDeliveryApplier,
        Arc<RecordingDeliverySink>,
        Arc<ScriptedRouter>,
    ) {
        let sink = Arc::new(RecordingDeliverySink::default());
        let router = Arc::new(ScriptedRouter {
            routes: routes
                .iter()
                .map(|(session, route)| ((*session).clone(), *route))
                .collect(),
            sink: sink.clone(),
            owner: HostingOwner::mint(),
            cold_claims: std::sync::Mutex::new(Vec::new()),
        });
        (
            JobRuntimeDeliveryApplier::routed(
                self.inbox.clone(),
                Arc::clone(&router) as Arc<dyn JobDeliveryRouter>,
                applies_cold_deliveries,
            ),
            sink,
            router,
        )
    }

    async fn authority_revision(&self) -> Option<u64> {
        self.store
            .load_runtime_delivery_authority(&self.runtime_id)
            .await
            .expect("read delivery authority")
            .map(|authority| authority.revision())
    }

    async fn pending(&self) -> usize {
        self.inbox
            .list_pending(&self.runtime_id, 10)
            .await
            .expect("list pending")
            .len()
    }
}

async fn applied_recipients(sink: &RecordingDeliverySink) -> Vec<String> {
    sink.applications
        .lock()
        .await
        .iter()
        .map(|application| match application {
            JobDeliveryApplication::Record { subscription, .. }
            | JobDeliveryApplication::Notification { subscription, .. }
            | JobDeliveryApplication::Event { subscription, .. } => {
                subscription.subscription_id().as_str().to_string()
            }
        })
        .collect()
}

/// tlc-gate pin 2a: a pass whose recipients are all served elsewhere issues
/// no delivery-authority input at all (no bind, settle, finish or
/// acknowledge): the authority revision is unchanged and the row stays
/// pending.
#[tokio::test]
async fn a_pass_that_only_skips_issues_no_delivery_authority_input() {
    let fixture = Fixture::new().await;
    let before = fixture.authority_revision().await;
    let (applier, sink) = fixture.applier(
        &[
            (&fixture.x, Route::Elsewhere),
            (&fixture.y, Route::Elsewhere),
        ],
        true,
    );
    let drain = applier
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("drain");
    let awaiting = drain
        .awaiting_other_hosts
        .expect("the row awaits other hosts");
    assert!(!awaiting.touched_authority, "{awaiting:?}");
    assert_eq!(
        awaiting.skipped_recipients,
        vec![fixture.x.clone(), fixture.y.clone()]
    );
    assert!(drain.blocked.is_none() && drain.applied.is_empty());
    assert!(applied_recipients(&sink).await.is_empty());
    assert_eq!(fixture.authority_revision().await, before);
    assert_eq!(fixture.pending().await, 1);
}

/// tlc-gate pin 2b at the claim: the cold-delivery owner takes a cold
/// recipient's hosting claim before any delivery-authority input; when
/// another process holds it, the recipient is skipped and a pass with
/// nothing else to apply leaves the row's authority untouched (no bind, no
/// settlement), pending for the session's host.
#[tokio::test]
async fn a_refused_cold_claim_issues_no_delivery_authority_input() {
    let fixture = Fixture::new().await;
    let before = fixture.authority_revision().await;
    let (cold_owner, cold_sink, router) = fixture.applier_with_router(
        &[
            (&fixture.x, Route::UnservedHeldByPeer),
            (&fixture.y, Route::UnservedHeldByPeer),
        ],
        true,
    );
    let drain = cold_owner
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("drain");
    let awaiting = drain
        .awaiting_other_hosts
        .expect("the row awaits the sessions' host");
    assert!(!awaiting.touched_authority, "{awaiting:?}");
    assert!(drain.blocked.is_none() && drain.applied.is_empty());
    assert!(applied_recipients(&cold_sink).await.is_empty());
    assert_eq!(
        router.cold_claims.lock().expect("cold claims").len(),
        2,
        "both cold claims were attempted, before any input"
    );
    assert_eq!(fixture.authority_revision().await, before);
    assert_eq!(fixture.pending().await, 1);
}

/// tlc-gate pin 2b inside the sink: a recipient whose cold claim succeeded,
/// but whose session another runtime owner takes before the sink applies it
/// (the sink refuses `ServedElsewhere`), is skipped: not settled, not
/// blocked. The sibling served here is applied and settled, and the row
/// stays pending for the recipient's host.
#[tokio::test]
async fn the_unserved_then_hosted_race_degrades_to_a_skip() {
    let fixture = Fixture::new().await;
    let (cold_owner, cold_sink) = fixture.applier(
        &[
            (&fixture.x, Route::Here),
            (&fixture.y, Route::UnservedRaced),
        ],
        true,
    );
    let drain = cold_owner
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("drain");
    assert!(
        drain.blocked.is_none(),
        "a race is never a blocked delivery"
    );
    let awaiting = drain.awaiting_other_hosts.expect("y stays pending");
    assert_eq!(awaiting.skipped_recipients, vec![fixture.y.clone()]);
    assert_eq!(applied_recipients(&cold_sink).await, vec!["x".to_string()]);
    assert_eq!(fixture.pending().await, 1);

    // The process that attached y applies it; x is not applied again.
    let (host, host_sink) = fixture.applier(
        &[(&fixture.x, Route::Elsewhere), (&fixture.y, Route::Here)],
        false,
    );
    let drain = host
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("drain");
    assert!(drain.awaiting_other_hosts.is_none() && drain.blocked.is_none());
    assert_eq!(applied_recipients(&host_sink).await, vec!["y".to_string()]);
    assert_eq!(
        fixture.pending().await,
        0,
        "the last settlement finished the row"
    );
}

/// Origin and recipients hosted by different processes: neither process
/// strands the other. Each applies the recipient it hosts exactly once, and
/// whichever settles last finishes the row.
#[tokio::test]
async fn two_processes_serving_different_recipients_finish_the_row_between_them() {
    let fixture = Fixture::new().await;
    let (a, a_sink) = fixture.applier(
        &[(&fixture.x, Route::Here), (&fixture.y, Route::Elsewhere)],
        false,
    );
    let (b, b_sink) = fixture.applier(
        &[(&fixture.x, Route::Elsewhere), (&fixture.y, Route::Here)],
        false,
    );
    let first = a
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("a drains");
    assert!(first.awaiting_other_hosts.is_some());
    // A second pass by A changes nothing: x is settled, y is not A's.
    let again = a
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("a drains");
    assert!(again.awaiting_other_hosts.is_some());
    let second = b
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("b drains");
    assert!(second.awaiting_other_hosts.is_none() && second.blocked.is_none());
    assert_eq!(applied_recipients(&a_sink).await, vec!["x".to_string()]);
    assert_eq!(applied_recipients(&b_sink).await, vec!["y".to_string()]);
    assert_eq!(fixture.pending().await, 0);
}

/// Recipients no process hosts are applied only by the cold-delivery owner.
#[tokio::test]
async fn cold_recipients_wait_for_the_cold_delivery_owner() {
    let fixture = Fixture::new().await;
    let routes = [(&fixture.x, Route::Unserved), (&fixture.y, Route::Unserved)];
    let before = fixture.authority_revision().await;
    let (non_owner, non_owner_sink) = fixture.applier(&routes, false);
    let drain = non_owner
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("drain");
    assert!(
        !drain
            .awaiting_other_hosts
            .expect("cold rows wait")
            .touched_authority
    );
    assert!(applied_recipients(&non_owner_sink).await.is_empty());
    assert_eq!(fixture.authority_revision().await, before);

    let (cold_owner, cold_sink) = fixture.applier(&routes, true);
    let drain = cold_owner
        .apply_pending(&fixture.runtime_id, 10)
        .await
        .expect("drain");
    assert!(drain.awaiting_other_hosts.is_none() && drain.blocked.is_none());
    let mut applied = applied_recipients(&cold_sink).await;
    applied.sort();
    assert_eq!(applied, vec!["x".to_string(), "y".to_string()]);
    assert_eq!(fixture.pending().await, 0);
}

async fn applied_sessions(sink: &RecordingDeliverySink) -> Vec<SessionId> {
    sink.applications
        .lock()
        .await
        .iter()
        .map(|application| match application {
            JobDeliveryApplication::Notification { subscription, .. }
            | JobDeliveryApplication::Record { subscription, .. }
            | JobDeliveryApplication::Event { subscription, .. } => {
                subscription.session_id().clone()
            }
        })
        .collect()
}

fn released_bindings(row: &RuntimeDeliveryRecord) -> Vec<RuntimeDeliveryRecipient> {
    let payload: JobTerminalDeliveryPayload =
        serde_json::from_slice(row.submission.payload()).expect("terminal");
    payload
        .targets
        .into_manifest(&payload.origin_session_id)
        .expect("manifest")
        .iter()
        .map(|target| {
            RuntimeDeliveryRecipient::new(
                target.subscription_id().as_str(),
                serde_json::to_string(target).expect("binding"),
            )
            .expect("recipient")
        })
        .collect()
}

/// Simulate process loss after the effect in A and before the generated
/// settlement. Drop every applier handle, then try the same record in B.
#[tokio::test]
async fn member_repoint_after_effect_before_settlement_holds_only_the_origin() {
    let fixture = Fixture::member().await;
    let first_session = SessionId::new();
    let successor = SessionId::new();
    let (first, sink) = fixture.applier(&[], true);
    let (held, _release) = meerkat_runtime::delivery_inbox::test_hold_next_applied_settlement(
        fixture.runtime_id.clone(),
        "x",
    );
    {
        let first = first.with_address_session(first_session.clone());
        let early = tokio::select! {
            result = first.apply_pending(&fixture.runtime_id, 1) => Some(result),
            result = held => {
                result.expect("x reached settlement");
                None
            },
        };
        assert!(early.is_none(), "settlement passed the hold: {early:?}");
    }
    assert_eq!(applied_sessions(&sink).await, vec![first_session.clone()]);
    let reopened = RuntimeDeliveryInbox::new(fixture.store.clone());
    let row = reopened
        .list_pending(&fixture.runtime_id, 1)
        .await
        .expect("pending")
        .remove(0);
    let bound = reopened
        .recipient_bindings(&fixture.runtime_id, &row)
        .await
        .expect("bound");
    let x: serde_json::Value = serde_json::from_str(&bound["x"]).expect("member target");
    assert_eq!(x["member_session_v1"], serde_json::json!(first_session));
    assert_eq!(
        x["subscription"]["session_id"],
        serde_json::json!(fixture.x)
    );
    // A released host cannot observe this bind as permission to route to
    // a different session. The generated owner rejects the changed manifest.
    assert!(
        reopened
            .bind_recipients(&fixture.runtime_id, &row, &released_bindings(&row))
            .await
            .is_err()
    );
    let next = Arc::new(RecordingDeliverySink::default());
    let retry = JobRuntimeDeliveryApplier::new(reopened.clone(), next.clone())
        .with_address_session(successor);
    for _ in 0..2 {
        let drain = retry
            .apply_pending(&fixture.runtime_id, 1)
            .await
            .expect("retry");
        assert_eq!(
            drain.blocked.expect("hold").reason,
            meerkat::BlockedDeliveryReason::MemberRepointed
        );
        assert_eq!(applied_sessions(&next).await, vec![fixture.y.clone()]);
        assert_eq!(fixture.pending().await, 1);
        assert_eq!(
            reopened
                .recipient_bindings(&fixture.runtime_id, &row)
                .await
                .expect("bound"),
            bound
        );
    }

    // Same-session retry is safe under the sink's existing idempotency
    // contract. The settled peer is never repeated.
    let same = Arc::new(RecordingDeliverySink::default());
    let drain = JobRuntimeDeliveryApplier::new(reopened, same.clone())
        .with_address_session(first_session.clone())
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("same session retry");
    assert_eq!(drain.applied.len(), 1);
    assert_eq!(applied_sessions(&same).await, vec![first_session]);
    assert_eq!(fixture.pending().await, 0);
}

#[tokio::test]
async fn member_repoint_does_not_hold_a_peer_after_the_origin_settled() {
    let fixture = Fixture::member().await;
    let (first, sink) = fixture.applier(&[(&fixture.y, Route::Elsewhere)], false);
    let first_session = SessionId::new();
    let drain = first
        .with_address_session(first_session.clone())
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("first");
    assert!(drain.awaiting_other_hosts.is_some());
    assert_eq!(applied_sessions(&sink).await, vec![first_session]);
    let (second, peer) = fixture.applier(&[], false);
    let drain = second
        .with_address_session(SessionId::new())
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("second");
    assert_eq!(drain.applied.len(), 1);
    assert_eq!(applied_sessions(&peer).await, vec![fixture.y.clone()]);
    assert_eq!(fixture.pending().await, 0);
}

/// Before this upgrade, the member's effective session was absent from the
/// binding. Even a return to the original session proves no prior admission.
#[tokio::test]
async fn released_member_binding_requires_evidence_before_settlement() {
    use meerkat_runtime::RuntimeDeliveryRecipientOutcome;
    let fixture = Fixture::member().await;
    let row = fixture
        .inbox
        .list_pending(&fixture.runtime_id, 1)
        .await
        .expect("pending")
        .remove(0);
    let legacy = released_bindings(&row);
    fixture
        .inbox
        .bind_recipients(&fixture.runtime_id, &row, &legacy)
        .await
        .expect("released bind");
    let (applier, sink) = fixture.applier(&[], true);
    let drain = applier
        .with_address_session(fixture.x.clone())
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("retry");
    assert_eq!(
        drain.blocked.expect("hold").reason,
        meerkat::BlockedDeliveryReason::MemberSessionUnknown
    );
    assert_eq!(applied_sessions(&sink).await, vec![fixture.y.clone()]);
    assert_eq!(fixture.pending().await, 1);

    // Model an original owner recovering a proven admission. Only that
    // owner can settle the original binding; a repoint alone cannot.
    fixture
        .inbox
        .settle_recipient(
            &fixture.runtime_id,
            &row,
            &legacy[0],
            RuntimeDeliveryRecipientOutcome::Applied,
        )
        .await
        .expect("observed original admission");
    let (second, sink) = fixture.applier(&[], true);
    let drain = second
        .with_address_session(SessionId::new())
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("observe settlement");
    assert_eq!(drain.applied.len(), 1);
    assert!(applied_sessions(&sink).await.is_empty());
    assert_eq!(fixture.pending().await, 0);
}

/// The serving host can change while the route and bind are in flight.
struct RepointDuringBind {
    initial: std::sync::Mutex<Option<SessionId>>,
    successor: SessionId,
}

#[async_trait::async_trait]
impl meerkat::RuntimeDeliveryHost for RepointDuringBind {
    async fn delivery_route(&self, _: &SessionId) -> Option<DeliveryRoute> {
        None
    }

    async fn claim_cold_delivery(
        &self,
        _: &SessionId,
    ) -> Option<Result<HostingClaim, HostingRefused>> {
        None
    }

    async fn observe_member_session(&self, _: &LogicalRuntimeId) -> meerkat::AddressResolution {
        let serving = self
            .initial
            .lock()
            .expect("first session")
            .take()
            .unwrap_or_else(|| self.successor.clone());
        meerkat::AddressResolution::Session(serving)
    }
}

#[tokio::test]
async fn member_session_must_be_resolved_and_still_current_at_sink_entry() {
    let fixture = Fixture::member().await;
    let (applier, sink) = fixture.applier(&[], true);
    let before = fixture.authority_revision().await;
    let drain = applier
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("unserved");
    assert_eq!(
        drain.blocked.expect("missing resolution").reason,
        meerkat::BlockedDeliveryReason::MemberNotServed
    );
    assert!(applied_sessions(&sink).await.is_empty());
    assert_eq!(fixture.authority_revision().await, before);

    let current = SessionId::new();
    let observer = Arc::new(RepointDuringBind {
        initial: std::sync::Mutex::new(Some(current.clone())),
        successor: SessionId::new(),
    });
    let drain = applier
        .with_address_session(current)
        .with_address_observer(observer)
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("repoint");
    assert_eq!(
        drain.blocked.expect("hold").reason,
        meerkat::BlockedDeliveryReason::MemberRepointed
    );
    assert_eq!(applied_sessions(&sink).await, vec![fixture.y.clone()]);
    assert_eq!(fixture.pending().await, 1);
}

#[tokio::test]
async fn member_address_hold_before_bind_preserves_the_unbound_row_for_the_serving_pass() {
    let fixture = Fixture::member().await;
    let before = fixture.authority_revision().await;
    let live = SessionId::new();
    let observer = Arc::new(RepointDuringBind {
        initial: std::sync::Mutex::new(None),
        successor: live.clone(),
    });
    let (stale, sink) = fixture.applier(&[], true);
    let drain = stale
        .with_address_session(SessionId::new())
        .with_address_observer(observer.clone())
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("stale address pass");
    assert_eq!(
        drain.blocked.expect("hold").reason,
        meerkat::BlockedDeliveryReason::MemberNotServed
    );
    assert_eq!(fixture.authority_revision().await, before);
    assert!(applied_sessions(&sink).await.is_empty());

    let (serving, sink) = fixture.applier(&[], true);
    let drain = serving
        .with_address_session(live.clone())
        .with_address_observer(observer)
        .apply_pending(&fixture.runtime_id, 1)
        .await
        .expect("fresh address pass");
    assert_eq!(drain.applied.len(), 1);
    assert_eq!(applied_sessions(&sink).await, vec![live, fixture.y.clone()]);
    assert_eq!(fixture.pending().await, 0);
}

/// A committed effect can lose its reply before settlement. Reopening on a
/// successor must hold that recipient. If the first session returns, the
/// newest authorization observation can still refuse entry on retry.
#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn sqlite_member_route_after_lost_reply_retains_the_actual_retry_outcome() {
    use meerkat_core::{OperationAuthorizationError, OperationRefusalKind, OperationRefused};
    use meerkat_runtime::{RuntimeDeliveryRecipientOutcome as Outcome, RuntimeDeliveryStatus};

    struct Retry {
        session: SessionId,
        error: OperationAuthorizationError,
    }

    #[async_trait::async_trait]
    impl JobDeliverySink for Retry {
        async fn apply(
            &self,
            application: JobDeliveryApplication,
        ) -> Result<(), JobDeliveryApplyError> {
            let JobDeliveryApplication::Notification { subscription, .. } = application else {
                return Err(JobDeliveryApplyError::Infrastructure(
                    "unexpected delivery kind".into(),
                ));
            };
            assert_eq!(subscription.subscription_id().as_str(), "x");
            assert_eq!(subscription.session_id(), &self.session);
            Err(self.error.into())
        }
    }

    for (error, expected) in [
        (
            OperationAuthorizationError::Unavailable,
            Outcome::OperationAuthorizationUnavailable,
        ),
        (
            OperationAuthorizationError::Refused(OperationRefused::new(
                OperationRefusalKind::Denied,
            )),
            Outcome::Refused,
        ),
    ] {
        let fixture = Fixture::member().await;
        let runtime_id = &fixture.runtime_id;
        let row = fixture
            .inbox
            .list_pending(runtime_id, 1)
            .await
            .expect("projected job")
            .remove(0);
        let directory = tempfile::tempdir().expect("temporary store");
        let open = || {
            RuntimeDeliveryInbox::new(Arc::new(
                meerkat_runtime::SqliteRuntimeStore::new(directory.path().join("runtime.sqlite3"))
                    .expect("open SQLite inbox"),
            ))
        };
        let receipt = open()
            .submit(runtime_id, row.submission)
            .await
            .expect("commit");
        let original = SessionId::new();
        let first = Arc::new(RecordingDeliverySink::default());
        {
            let (held, _release) =
                meerkat_runtime::delivery_inbox::test_hold_next_applied_settlement(
                    runtime_id.clone(),
                    "x",
                );
            let applier = JobRuntimeDeliveryApplier::new(open(), first.clone())
                .with_address_session(original.clone());
            let early = tokio::select! {
                result = applier.apply_pending(runtime_id, 1) => Some(result),
                result = held => {
                    result.expect("reached first settlement");
                    None
                },
            };
            assert!(early.is_none(), "first pass passed the hold: {early:?}");
        }
        assert_eq!(applied_sessions(&first).await, vec![original.clone()]);
        let successor = Arc::new(RecordingDeliverySink::default());
        let held = JobRuntimeDeliveryApplier::new(open(), successor.clone())
            .with_address_session(SessionId::new())
            .apply_pending(runtime_id, 1)
            .await
            .expect("successor pass");
        assert_eq!(
            held.blocked.expect("held").reason,
            meerkat::BlockedDeliveryReason::MemberRepointed
        );
        assert_eq!(applied_sessions(&successor).await, vec![fixture.y.clone()]);

        let retry = Arc::new(Retry {
            session: original.clone(),
            error,
        });
        let drain = JobRuntimeDeliveryApplier::new(open(), retry)
            .with_address_session(original)
            .apply_pending(runtime_id, 1)
            .await
            .expect("original session returns");
        assert!(drain.blocked.is_none());
        assert_eq!(drain.locally_settled.len(), 1);
        let recipients = &drain.locally_settled[0].recipients;
        assert_eq!(recipients.len(), 2);
        assert_eq!(recipients[0].recipient.id(), "x");
        assert_eq!(recipients[0].outcome, Some(expected));
        assert_eq!(recipients[1].recipient.id(), "y");
        assert_eq!(recipients[1].outcome, Some(Outcome::Applied));
        assert_eq!(
            open()
                .delivery_status(runtime_id, &receipt.delivery_id)
                .await
                .expect("reopen"),
            RuntimeDeliveryStatus::Mixed {
                delivery_sequence: receipt.sequence,
                recipients: recipients.clone(),
            },
        );
    }
}
