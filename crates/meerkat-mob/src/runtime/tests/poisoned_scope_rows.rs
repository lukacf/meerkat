//! What a poisoned host store scope does to a mob, and what it leaves
//! serving: a lazy boot plans only the poisoned member as holding work, the
//! delivery owner drains every healthy runtime, a status read of a refused
//! member asks the store every time and reads `store_refused` while it
//! refuses, and a wait on it ends with the refusal. A quarantined scope (the
//! store reports a conflict for it) leaves the same serving, its runtime
//! named or not. The runtime store is the host store adapter over the
//! reference in-memory host store, whose commits a row can refuse and whose
//! scopes a row can make load as a conflict. The status and wait rows refuse
//! and answer a member's session read on command, at the mob's session
//! service double: they prove what the mob does with the store's answer, not
//! the store's recovery.

use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

use super::*;
use crate::machines::mob_machine as mob_dsl;
use crate::runtime::boot_plan::{MobBootSetBasis, scan_boot_obligations};
use meerkat_core::host_store::{
    AcquireMode, CommitBatch, FenceGrant, FenceTiming, FenceToken, HeadPage, HostStore,
    HostStoreError, Row, RowIndex, ScopeKind, ScopeName, ScopeRef, VersionedHead,
};
use meerkat_runtime::store::RuntimeStoreError;
use meerkat_runtime::store::spi::{SpiError, SpiRealm, SpiRealmConfig, SpiRuntimeStore};
use meerkat_runtime::{LogicalRuntimeId, RuntimeDeliveryInbox};
use meerkat_store_conformance::InMemoryHostStore;

/// Hang guard for awaited typed events; never a pacing mechanism.
const EVENT_GUARD: Duration = Duration::from_secs(10);

/// The reference in-memory host store, whose next commits a row refuses:
/// a refused batch poisons the scopes it would have changed. A row can also
/// make a scope load as a typed conflict, listed per scope.
#[derive(Default)]
struct PoisonableHost {
    inner: InMemoryHostStore,
    refused_commits: AtomicU32,
    /// Scopes the host loads as a typed conflict at their version, as a
    /// store that met obligation 4 at load does.
    conflicted: std::sync::Mutex<BTreeMap<ScopeRef, meerkat_core::host_store::ScopeVersion>>,
}

impl PoisonableHost {
    fn refuse_next_commit(&self) {
        self.refused_commits.fetch_add(1, AtomicOrdering::SeqCst);
    }

    /// Make the only runtime scope whose store name starts with `prefix`
    /// load as a typed conflict at its version from now on: a superseded
    /// writer's late batch was folded at that version. Answers its name.
    async fn conflict(&self, prefix: &str) -> String {
        let listed = self
            .inner
            .list_heads(ScopeKind::Session, None, usize::MAX)
            .await
            .expect("the host lists its runtime scopes");
        let matching: Vec<_> = listed
            .heads
            .iter()
            .filter(|entry| entry.name.as_str().starts_with(prefix))
            .collect();
        let [entry] = matching.as_slice() else {
            panic!("exactly one runtime scope starts with {prefix}: {matching:?}");
        };
        self.conflicted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                ScopeRef::new(ScopeKind::Session, entry.name.clone()),
                entry.head.version,
            );
        entry.name.as_str().to_string()
    }

    fn conflict_of(&self, scope: &ScopeRef) -> Option<HostStoreError> {
        self.conflicted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(scope)
            .map(|version| HostStoreError::Conflict {
                scope: scope.clone(),
                current: Some(*version),
            })
    }
}

#[async_trait]
impl HostStore for PoisonableHost {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        self.inner.acquire_fence(mode).await
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        self.inner.renew_fence(token).await
    }

    fn fence_timing(&self) -> FenceTiming {
        self.inner.fence_timing()
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        match self.conflict_of(scope) {
            Some(conflict) => Err(conflict),
            None => self.inner.load_head(scope).await,
        }
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        let page = self.inner.list_heads(kind, after, limit).await?;
        let conflicted = self
            .conflicted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut heads = Vec::new();
        let mut conflicts = Vec::new();
        for entry in page.heads {
            match conflicted.get(&ScopeRef::new(kind, entry.name.clone())) {
                Some(version) => conflicts.push(meerkat_core::host_store::ScopeConflict::new(
                    entry.name,
                    *version,
                    Vec::new(),
                )),
                None => heads.push(entry),
            }
        }
        Ok(HeadPage::new(heads, page.next).with_conflicts(conflicts))
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        match self.conflict_of(scope) {
            Some(conflict) => Err(conflict),
            None => self.inner.read_rows(scope, from, limit).await,
        }
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        let refused = self
            .refused_commits
            .fetch_update(AtomicOrdering::SeqCst, AtomicOrdering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if refused {
            return Err(HostStoreError::Invalid(
                "the row refuses this batch".to_string(),
            ));
        }
        self.inner.commit(batch).await
    }
}

/// A host store realm and its runtime store, over a host whose commits a row
/// can refuse.
async fn open_realm() -> (Arc<PoisonableHost>, Arc<SpiRuntimeStore>) {
    let host = Arc::new(PoisonableHost::default());
    let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
        .await
        .expect("the realm opens");
    let store = Arc::new(
        SpiRuntimeStore::open(realm)
            .await
            .expect("the runtime store opens"),
    );
    (host, store)
}

/// Poison `runtime`'s scope: the host refuses the batch of a delivery
/// authority write, after memory changed.
async fn poison_runtime(
    host: &PoisonableHost,
    store: &dyn meerkat_runtime::RuntimeStore,
    runtime: &LogicalRuntimeId,
) {
    host.refuse_next_commit();
    let refused = store
        .compare_and_swap_runtime_delivery_authority(
            runtime,
            None,
            meerkat_runtime::store::RuntimeDeliveryAuthorityRecord::from_parts(
                1,
                br#"{"state":1}"#.to_vec(),
            ),
            None,
        )
        .await;
    assert!(refused.is_err(), "the host refuses the batch: {refused:?}");
}

/// The refusal a host store answers for a read of a session whose scope is
/// poisoned, as the session layer hands it on: the runtime store's error,
/// boxed as the store failure's source.
fn poisoned_session_read(session_id: &SessionId) -> SessionError {
    SessionError::Store(Box::new(poisoned_scope_refusal(session_id)))
}

/// Whether `error` is the store's refusal of `session_id`'s scope until the
/// realm is reopened, as a wait ends with it.
fn is_refusal_of(error: &MobError, session_id: &SessionId) -> bool {
    let MobError::SessionError(SessionError::Store(source)) = error else {
        return false;
    };
    let RuntimeStoreError::ScopeRefused { scopes: expected } = poisoned_scope_refusal(session_id)
    else {
        return false;
    };
    matches!(
        source.downcast_ref::<RuntimeStoreError>(),
        Some(RuntimeStoreError::ScopeRefused { scopes }) if *scopes == expected
    )
}

fn poisoned_scope_refusal(session_id: &SessionId) -> RuntimeStoreError {
    SpiError::ScopePoisoned {
        scope: format!("rt:{}", LogicalRuntimeId::for_session(session_id).0),
        cause: "the host refused a batch of this scope".to_string(),
    }
    .into_read()
}

/// The refusal a host store answers for a read of a session whose scope is
/// quarantined (the store reports a conflict for it).
fn quarantined_scope_refusal(session_id: &SessionId) -> RuntimeStoreError {
    SpiError::ScopeQuarantined {
        scope: format!("rt:{}", LogicalRuntimeId::for_session(session_id).0),
        cause: "conflicted in the store at version 2: repair the scope in the store, then \
                reopen the realm"
            .to_string(),
    }
    .into_read()
}

/// The refusal a host store answers for a read of a session whose realm is
/// lost.
fn lost_realm_refusal(_session_id: &SessionId) -> RuntimeStoreError {
    SpiError::RealmPoisoned("fenced out".to_string()).into_read()
}

/// The three refusals a host store answers a session read with until
/// something outside the read lifts them: a poisoned scope, a quarantined
/// scope, a lost realm. Each with a name for a row's member.
const REFUSALS: [(&str, fn(&SessionId) -> RuntimeStoreError); 3] = [
    ("poisoned", poisoned_scope_refusal),
    ("quarantined", quarantined_scope_refusal),
    ("lost-realm", lost_realm_refusal),
];

/// A lazy boot over a realm whose runtime scope of one seated member is
/// poisoned stays observed: it plans the poisoned member as holding work (its
/// runtime's facts cannot be trusted) and leaves the healthy member dormant.
/// Before, the obligation scan failed, and every seated member was planned
/// as holding work: an eager wake of the whole mob.
#[tokio::test]
async fn a_member_whose_runtime_scope_is_poisoned_is_planned_as_holding_work_and_the_others_stay_dormant()
 {
    let (host, store) = open_realm().await;
    let poisoned_session = meerkat_core::types::SessionId::new();
    let healthy_session = meerkat_core::types::SessionId::new();
    poison_runtime(
        &host,
        store.as_ref(),
        &LogicalRuntimeId::for_session(&poisoned_session),
    )
    .await;
    let adapter = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent_without_blobs(
            store as Arc<dyn meerkat_runtime::RuntimeStore>,
        )
        .expect("construct runtime authority"),
    );
    let mut state = mob_dsl::MobMachineState::default();
    for (name, session) in [
        ("poisoned", &poisoned_session),
        ("healthy", &healthy_session),
    ] {
        let identity = mob_dsl::AgentIdentity(name.to_string());
        state
            .member_session_bindings
            .insert(identity.clone(), mob_dsl::SessionId(session.to_string()));
        state.identity_to_runtime.insert(
            identity.clone(),
            mob_dsl::AgentRuntimeId(format!("{name}-runtime")),
        );
        state
            .identity_runtime_generations
            .insert(identity, mob_dsl::Generation(1));
    }

    let obligations = scan_boot_obligations(
        Some(&adapter),
        &state,
        &MobId::from("poisoned-scope-boot"),
        meerkat_core::service::MobIncarnationId::mint(),
    )
    .await
    .expect("the scan never fails the plan");
    assert_eq!(obligations.basis, MobBootSetBasis::Observed);
    assert_eq!(
        obligations.by_member,
        BTreeMap::from([(
            mob_dsl::AgentIdentity("poisoned".to_string()),
            mob_dsl::MemberRecoveryObligationKind::RuntimeWork,
        )]),
        "only the poisoned member is planned as holding work"
    );
}

/// Records the job id of every applied delivery.
#[derive(Default)]
struct RecordingSink {
    applied: tokio::sync::Mutex<Vec<meerkat::JobId>>,
}

#[async_trait]
impl meerkat::JobDeliverySink for RecordingSink {
    async fn apply(
        &self,
        application: meerkat::JobDeliveryApplication,
    ) -> Result<(), meerkat::JobDeliveryApplyError> {
        let job_id = match &application {
            meerkat::JobDeliveryApplication::Record { job_id, .. }
            | meerkat::JobDeliveryApplication::Notification { job_id, .. }
            | meerkat::JobDeliveryApplication::Event { job_id, .. } => job_id.clone(),
        };
        self.applied.lock().await.push(job_id);
        Ok(())
    }
}

/// Serves every session here: a single-process host.
struct StaticHost {
    sink: Arc<RecordingSink>,
}

#[async_trait]
impl meerkat::RuntimeDeliveryHost for StaticHost {
    async fn delivery_route(&self, _session_id: &SessionId) -> Option<meerkat::DeliveryRoute> {
        Some(meerkat::DeliveryRoute::ServedHere(self.sink.clone()))
    }

    async fn claim_cold_delivery(
        &self,
        session_id: &SessionId,
    ) -> Option<Result<meerkat_runtime::HostingClaim, meerkat_runtime::HostingRefused>> {
        Some(meerkat_runtime::grant_session_hosting(
            &meerkat_runtime::HostingCapability::ProcessLocal,
            &meerkat_runtime::HostingOwner::mint(),
            session_id,
        ))
    }
}

/// A job of `session_id` that ran to completion: its terminal is in the job
/// outbox.
async fn completed_job(
    jobs: &meerkat::DetachedJobService,
    session_id: SessionId,
    key: &str,
) -> meerkat::JobId {
    let receipt = jobs
        .submit(meerkat::JobSpec::new(
            "default",
            session_id,
            meerkat::ExecutionIntentId::new(),
            meerkat::InteractionLineageId::new(),
            meerkat::ToolIdentity::new("shell", "1").expect("tool"),
            meerkat::RunnerIdentity::new("durable-shell", "1").expect("runner"),
            meerkat::RestartClass::Adoptable,
            meerkat::CanonicalArgumentsHash::new(format!("hash-{key}")).expect("hash"),
            meerkat::JobSubmissionKey::new(key).expect("submission key"),
        ))
        .await
        .expect("submit");
    let claim = jobs
        .claim_attempt(
            &receipt.job_id,
            meerkat::AttemptClaim::new(
                meerkat::WorkerId::new("worker").expect("worker"),
                1,
                100,
                meerkat::RunnerHandleRef::new("runner-handle").expect("handle"),
            ),
        )
        .await
        .expect("claim");
    jobs.complete_attempt(
        &receipt.job_id,
        (&claim).into(),
        2,
        Some(meerkat::JobResultRef::new("result").expect("result")),
    )
    .await
    .expect("complete");
    receipt.job_id
}

/// The delivery owner drains a healthy runtime's backlog while another
/// runtime's scope is poisoned. The healthy session's delivery was committed
/// by an earlier process, so only this owner's reconcile read finds it.
/// Before, that read refused while any scope was poisoned, every reconcile
/// failed, and the delivery stayed pending until a restart.
#[tokio::test]
async fn a_healthy_runtime_backlog_drains_while_another_runtime_scope_is_poisoned() {
    let (host, store) = open_realm().await;
    let store: Arc<dyn meerkat_runtime::RuntimeStore> = store;
    let job_store = Arc::new(meerkat::MemoryDetachedJobStore::new());
    let jobs = meerkat::DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let job = completed_job(&jobs, session_id.clone(), "before-the-poison").await;
    // An earlier process projected the job's terminal into the inbox.
    let projected = meerkat::JobOutboxProjector::new(
        job_store.clone(),
        RuntimeDeliveryInbox::new(Arc::clone(&store)),
    )
    .project_pending(16)
    .await
    .expect("the earlier process projects the outbox");
    assert_eq!(projected.projected.len(), 1, "{projected:?}");

    let doomed = LogicalRuntimeId::new("poisoned-elsewhere");
    poison_runtime(&host, store.as_ref(), &doomed).await;

    let sink = Arc::new(RecordingSink::default());
    let owner = meerkat::RuntimeDeliveryOwner::new(job_store, RuntimeDeliveryInbox::new(store))
        .arm(Arc::new(StaticHost { sink: sink.clone() }))
        .expect("arm the owner");
    let mut passes = owner.subscribe_passes();
    tokio::time::timeout(EVENT_GUARD, async {
        loop {
            if sink.applied.lock().await.contains(&job) {
                return;
            }
            passes.changed().await.expect("owner pass channel open");
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the healthy session's delivery was never applied; last pass: {:?}",
            passes.borrow()
        )
    });
    // The poisoned runtime is a visible blocked row, with the store's
    // refusal, and no drain reached it.
    let pass = passes.borrow().clone();
    assert!(
        pass.blocked_runtimes.contains(&doomed),
        "the poisoned runtime is reported blocked: {pass:?}"
    );
    assert!(
        pass.failures
            .iter()
            .any(|failure| failure.contains(&doomed.0)
                && failure.contains("is refused by the store")),
        "the pass names the poisoned runtime's refusal: {pass:?}"
    );
    assert_eq!(
        pass.failures
            .iter()
            .filter(|failure| failure.contains(&doomed.0))
            .count(),
        1,
        "no drain of the poisoned runtime was tried, so no other failure names it: {pass:?}"
    );
}

/// The runtime store of a realm opened over `host`, as the next process
/// opens it once the last writer's lease ended.
async fn reopen_store(host: &Arc<PoisonableHost>) -> Arc<SpiRuntimeStore> {
    host.inner.lapse_fence_leases();
    let realm = SpiRealm::open(Arc::clone(host) as _, SpiRealmConfig::default())
        .await
        .expect("the realm opens beside a conflicted scope");
    Arc::new(
        SpiRuntimeStore::open(realm)
            .await
            .expect("the runtime store opens"),
    )
}

/// A delivery authority record, written as a delivery to `runtime` would
/// write it.
async fn write_delivery_authority(
    store: &dyn meerkat_runtime::RuntimeStore,
    runtime: &LogicalRuntimeId,
) {
    store
        .compare_and_swap_runtime_delivery_authority(
            runtime,
            None,
            meerkat_runtime::store::RuntimeDeliveryAuthorityRecord::from_parts(
                1,
                br#"{"state":1}"#.to_vec(),
            ),
            None,
        )
        .await
        .expect("the delivery authority is written");
}

/// A lazy boot over a realm where one seated member's runtime scope is
/// quarantined (the store reports a conflict for it), its runtime id too
/// long for the store to name it (a member delivery address with a long
/// identity is hashed in its scope name), stays observed: it plans that
/// member as holding work, by the store's refusal of the member's runtime,
/// and leaves the other member dormant. Before, the recovery scan refused
/// while a quarantined runtime could not be named, so the scan failed and
/// every seated member was planned as holding work: an eager wake of the
/// whole mob, again at every start until the repair.
#[tokio::test]
async fn a_member_whose_hashed_runtime_scope_is_quarantined_is_planned_as_holding_work_and_the_others_stay_dormant()
 {
    let host = Arc::new(PoisonableHost::default());
    let mob_id = MobId::from("quarantined-scope-boot");
    let incarnation = meerkat_core::service::MobIncarnationId::mint();
    let long_identity = "q".repeat(220);
    let address = LogicalRuntimeId::for_member(&meerkat_runtime::MemberDeliveryAddress {
        mob_id: mob_id.to_string(),
        incarnation: Some(incarnation),
        identity: long_identity.clone(),
        generation: 1,
    })
    .expect("the member's delivery address");
    {
        let store = reopen_store(&host).await;
        write_delivery_authority(store.as_ref(), &address).await;
    }
    let name = host.conflict("rt:h").await;
    let store = reopen_store(&host).await;
    assert!(
        meerkat_runtime::RuntimeStore::refuses_runtime_until_reopen(store.as_ref(), &address),
        "{name} is quarantined"
    );
    let adapter = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent_without_blobs(
            store as Arc<dyn meerkat_runtime::RuntimeStore>,
        )
        .expect("construct runtime authority"),
    );
    let mut state = mob_dsl::MobMachineState::default();
    for name in [long_identity.as_str(), "healthy"] {
        let identity = mob_dsl::AgentIdentity(name.to_string());
        state.member_session_bindings.insert(
            identity.clone(),
            mob_dsl::SessionId(meerkat_core::types::SessionId::new().to_string()),
        );
        state.identity_to_runtime.insert(
            identity.clone(),
            mob_dsl::AgentRuntimeId(format!("{}-runtime", &name[..1])),
        );
        state
            .identity_runtime_generations
            .insert(identity, mob_dsl::Generation(1));
    }

    let obligations = scan_boot_obligations(Some(&adapter), &state, &mob_id, incarnation)
        .await
        .expect("the scan never fails the plan");
    assert_eq!(obligations.basis, MobBootSetBasis::Observed);
    assert_eq!(
        obligations.by_member,
        BTreeMap::from([(
            mob_dsl::AgentIdentity(long_identity),
            mob_dsl::MemberRecoveryObligationKind::RuntimeWork,
        )]),
        "only the quarantined member is planned as holding work"
    );
}

/// The delivery owner drains a healthy runtime's backlog while another
/// runtime's scope is quarantined, that runtime's id too long for the store
/// to name it. The healthy session's delivery was committed by an earlier
/// process, so only this owner's reconcile read finds it. The quarantined
/// runtime is reported by its scope's name, its rows left pending. Before,
/// the backlog read refused while a quarantined runtime could not be named,
/// every reconcile failed, and the delivery stayed pending until the repair.
#[tokio::test]
async fn a_healthy_runtime_backlog_drains_while_an_unnamed_runtime_scope_is_quarantined() {
    let host = Arc::new(PoisonableHost::default());
    let job_store = Arc::new(meerkat::MemoryDetachedJobStore::new());
    let jobs = meerkat::DetachedJobService::new(job_store.clone());
    let session_id = SessionId::new();
    let long = LogicalRuntimeId::new("d".repeat(250));
    let job = {
        let store: Arc<dyn meerkat_runtime::RuntimeStore> = reopen_store(&host).await;
        let job = completed_job(&jobs, session_id.clone(), "before-the-conflict").await;
        // An earlier process projected the job's terminal into the inbox.
        let projected = meerkat::JobOutboxProjector::new(
            job_store.clone(),
            RuntimeDeliveryInbox::new(Arc::clone(&store)),
        )
        .project_pending(16)
        .await
        .expect("the earlier process projects the outbox");
        assert_eq!(projected.projected.len(), 1, "{projected:?}");
        write_delivery_authority(store.as_ref(), &long).await;
        job
    };
    let name = host.conflict("rt:h").await;
    let hashed = name.split('~').next().expect("a store name").to_string();
    let store: Arc<dyn meerkat_runtime::RuntimeStore> = reopen_store(&host).await;

    let sink = Arc::new(RecordingSink::default());
    let owner = meerkat::RuntimeDeliveryOwner::new(job_store, RuntimeDeliveryInbox::new(store))
        .arm(Arc::new(StaticHost { sink: sink.clone() }))
        .expect("arm the owner");
    let mut passes = owner.subscribe_passes();
    tokio::time::timeout(EVENT_GUARD, async {
        loop {
            if sink.applied.lock().await.contains(&job) {
                return;
            }
            passes.changed().await.expect("owner pass channel open");
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the healthy session's delivery was never applied; last pass: {:?}",
            passes.borrow()
        )
    });
    let pass = passes.borrow().clone();
    assert!(
        pass.failures
            .iter()
            .any(|failure| failure.contains(&hashed) && failure.contains(&name)),
        "the pass names the quarantined runtime by its scope, with its refusal: {pass:?}"
    );
}

/// A session read a host store refuses has a class of its own, by what
/// lifts the refusal: a poisoned scope alone, which the store serves again
/// at a later call, is one class; a quarantined scope and a lost realm,
/// which stay refused until the realm is reopened, are the other. Neither
/// is a store that could not serve now. A restore retries the first and not
/// the second. All three are gathered before any is judged.
#[test]
fn a_store_refusal_has_a_class_of_its_own_by_what_lifts_it() {
    use crate::runtime::actor::{SessionStoreFailureClass, session_store_failure_class};

    let session_id = SessionId::new();
    let seen = REFUSALS
        .iter()
        .map(|(name, refusal)| {
            let refusal = refusal(&session_id);
            (
                *name,
                session_store_failure_class(&refusal),
                crate::runtime::builder::session_error_is_retryable(&SessionError::Store(
                    Box::new(refusal),
                )),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        seen,
        vec![
            ("poisoned", SessionStoreFailureClass::PoisonedScope, true),
            (
                "quarantined",
                SessionStoreFailureClass::RefusedUntilReopen,
                false
            ),
            (
                "lost-realm",
                SessionStoreFailureClass::RefusedUntilReopen,
                false
            ),
        ],
        "(the refusal, its class, whether a restore retries it)"
    );
}

/// The mob's bridge to a persistent session service keeps a host store's
/// refusal of a session's resume observation typed: the scope refused with
/// its cause, or the realm with its cause, as the store answered it. A
/// restore asks the store's predicates of exactly that error: it retries a
/// poisoned scope and fails the member for a quarantined scope and a lost
/// realm. Every other failure of the read stays the internal agent error it
/// was. Before, every failure of it was an internal agent error, which a
/// restore reads as final: a member behind a poisoned scope was recorded
/// broken, whatever the class of the store's refusal. All three are gathered
/// before any is judged.
#[test]
fn a_refused_resume_observation_keeps_its_typed_store_error() {
    use crate::runtime::builder::restore_error_is_retryable;
    use crate::runtime::session_service::resume_observation_read_error;

    /// Whether `kept` is the refusal `expected`, by its type, the scopes it
    /// names and its cause.
    fn same_refusal(kept: &RuntimeStoreError, expected: &RuntimeStoreError) -> bool {
        match (kept, expected) {
            (
                RuntimeStoreError::ScopeRefused { scopes: kept },
                RuntimeStoreError::ScopeRefused { scopes: expected },
            ) => kept == expected,
            (
                RuntimeStoreError::RealmRefused { cause: kept },
                RuntimeStoreError::RealmRefused { cause: expected },
            ) => kept == expected,
            _ => false,
        }
    }

    let session_id = SessionId::new();
    let seen = REFUSALS
        .iter()
        .map(|(name, refusal)| {
            let mapped = resume_observation_read_error(&session_id, refusal(&session_id));
            let kept = matches!(
                &mapped,
                SessionError::Store(source)
                    if source
                        .downcast_ref::<RuntimeStoreError>()
                        .is_some_and(|kept| same_refusal(kept, &refusal(&session_id)))
            );
            (
                *name,
                kept,
                restore_error_is_retryable(&MobError::SessionError(mapped)),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        seen,
        vec![
            ("poisoned", true, true),
            ("quarantined", true, false),
            ("lost-realm", true, false),
        ],
        "(the refusal, whether the read's error keeps it typed, whether a restore retries it)"
    );

    let other = resume_observation_read_error(
        &session_id,
        RuntimeStoreError::ReadFailed("other".to_string()),
    );
    assert!(
        matches!(
            &other,
            SessionError::Agent(meerkat_core::error::AgentError::InternalError(text))
                if *text == format!(
                    "failed to atomically observe resume authority for session '{session_id}': \
                     Store read failed: other"
                )
        ),
        "any other failure of the read is the internal agent error it was: {other:?}"
    );
}

/// A member whose session read the store refuses is asked for again at
/// every status read, for a poisoned scope, a quarantined scope and a lost
/// realm alike: the status read does not tell the three apart and remembers
/// none of them as an answer. Each read answers `store_refused`,
/// and each of them asks the store, which answers a quarantined scope and a
/// lost realm from what it holds, with no call to its host. Before, the
/// first refusal was recorded and every later status read answered from
/// that record without asking.
#[tokio::test]
async fn a_refused_member_status_asks_the_store_at_every_read() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    // The store reads five status reads cost, for each refusal: gathered
    // for all three before any is judged, so that one row shows them all.
    let mut store_reads = Vec::new();
    for (name, refusal) in REFUSALS {
        let member = AgentIdentity::from(format!("{name}-status").as_str());
        let session_id = handle
            .spawn(ProfileName::from("worker"), member.clone(), None)
            .await
            .expect("spawn")
            .bridge_session_id()
            .expect("session-backed member")
            .clone();
        let refused_session = session_id.clone();
        service.refuse_status_view_reads(&session_id, move || {
            SessionError::Store(Box::new(refusal(&refused_session)))
        });
        let before = service
            .durable_reads_of(&session_id)
            .member_status_durable_head;
        for _ in 0..5 {
            let snapshot = handle.member_status(&member).await.expect("status");
            assert_eq!(
                snapshot.preview_unavailable,
                Some(crate::runtime::handle::MemberPreviewUnavailable::StoreRefused),
                "{name}: the preview is unavailable, not empty"
            );
        }
        store_reads.push((
            name,
            service
                .durable_reads_of(&session_id)
                .member_status_durable_head
                - before,
        ));
    }
    assert_eq!(
        store_reads,
        [("poisoned", 5), ("quarantined", 5), ("lost-realm", 5)],
        "every status read asks the store, for each refusal: none is remembered as an answer"
    );
}

/// The status read that follows the store's recovery of a member's scope is
/// served. Before, the refusal recorded at the first read answered every
/// later status read of the member, so it stayed refused in its status
/// after the store had recovered its scope, for as long as its binding
/// stayed the same.
///
/// This row proves the status read. Whether the member can be woken again
/// is its runtime registration's reload, a separate fact.
#[tokio::test]
async fn a_member_status_is_served_once_the_store_answers_again() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("recovered-status");
    let session_id = handle
        .spawn(ProfileName::from("worker"), member.clone(), None)
        .await
        .expect("spawn")
        .bridge_session_id()
        .expect("session-backed member")
        .clone();
    let refused_session = session_id.clone();
    service.refuse_status_view_reads(&session_id, move || poisoned_session_read(&refused_session));
    let refused = handle.member_status(&member).await.expect("status");
    assert_eq!(
        refused.preview_unavailable,
        Some(crate::runtime::handle::MemberPreviewUnavailable::StoreRefused),
        "the store refuses the read now"
    );

    // The store has recovered the scope: it answers the next read.
    service.answer_status_view_reads(&session_id);
    let served = handle.member_status(&member).await.expect("status");
    assert_eq!(
        served.preview_unavailable, None,
        "the status read after the store's recovery is served, not the earlier refusal"
    );
}

/// Observe `member`'s session for a status read of `target`, with the
/// single-flight reads and the logged-once marks of `view_reads`: the
/// observation the mob's actor runs for a status read, called directly.
async fn observe(
    service: &Arc<MockSessionService>,
    member: &AgentIdentity,
    target: &crate::runtime::state::MemberStatusProjectionTarget,
    view_reads: &crate::runtime::actor::member_status_lane::MemberStatusViewReads,
) -> crate::runtime::state::MemberStatusSessionObservation {
    let (observation, drain) = crate::runtime::actor::MobActor::observe_member_status_session(
        Arc::clone(service) as Arc<dyn crate::runtime::session_service::MobSessionService>,
        None,
        member.clone(),
        target,
        0,
        view_reads,
    )
    .await;
    assert!(drain.is_none(), "the read answered within the deadline");
    observation
}

/// A member the mob retries against a refused session goes Dormant, Waking,
/// Dormant at every attempt, and the projection target of its status read
/// says which. The refusal is logged once for the member's session and
/// binding all the same: a read that meets it while the member is waking is
/// not logged again, nor is the next one that finds the member dormant. The
/// read the store answers after a logged refusal says so in one line, once;
/// a refusal that comes after it is logged again. A read that finds no view
/// for the session is an answer of the store too: it ends a logged refusal
/// with the same one line.
#[tokio::test]
async fn a_logged_refusal_holds_across_a_wake_attempt_and_its_end_is_logged_once() {
    use crate::runtime::actor::member_status_lane::MemberStatusViewReads;
    use crate::runtime::handle::MemberPreviewUnavailable;
    use crate::runtime::state::MemberStatusProjectionTarget;

    let (handle, service) = create_test_mob(sample_definition()).await;
    let (captured, _capture) = capture_warnings();
    let member = AgentIdentity::from("retried-member");
    let session_id = handle
        .spawn(ProfileName::from("worker"), member.clone(), None)
        .await
        .expect("spawn")
        .bridge_session_id()
        .expect("session-backed member")
        .clone();
    let refuse = || {
        let refused_session = session_id.clone();
        service
            .refuse_status_view_reads(&session_id, move || poisoned_session_read(&refused_session));
    };
    // (lines that say the store refuses the read, lines that say the store
    // serves the session again), for this member's session.
    let lines = || {
        let session = session_id.to_string();
        let captured = captured.lock().expect("captured warnings lock");
        let count = |text: &str| {
            captured
                .iter()
                .filter(|fields| {
                    field(fields, "bridge_session_id") == Some(session.as_str())
                        && field(fields, "message").is_some_and(|message| message.contains(text))
                })
                .count()
        };
        (
            count("member status session view read refused by the host store"),
            count("serves the member's session again"),
        )
    };

    let view_reads = MemberStatusViewReads::default();
    let dormant = MemberStatusProjectionTarget {
        bridge_session_id: Some(session_id.clone()),
        include_local_session_details: true,
        agent_runtime_id: Some(crate::ids::AgentRuntimeId::new(
            member.clone(),
            crate::ids::Generation::new(0),
        )),
        fence_token: Some(crate::ids::FenceToken::new(1)),
        dormant: true,
        unborn_seat: false,
    };
    // A wake attempt of the member is open: the same binding, not dormant.
    let waking = MemberStatusProjectionTarget {
        dormant: false,
        ..dormant.clone()
    };

    // Gathered before any is judged, so that one print shows every point.
    let mut seen = Vec::new();
    let mut markers = Vec::new();
    refuse();
    for target in [&dormant, &dormant] {
        markers.push(
            observe(&service, &member, target, &view_reads)
                .await
                .preview_unavailable,
        );
    }
    seen.push(lines());
    for target in [&waking, &waking] {
        markers.push(
            observe(&service, &member, target, &view_reads)
                .await
                .preview_unavailable,
        );
    }
    seen.push(lines());
    markers.push(
        observe(&service, &member, &dormant, &view_reads)
            .await
            .preview_unavailable,
    );
    seen.push(lines());

    // The store serves the session again.
    service.answer_status_view_reads(&session_id);
    let served = observe(&service, &member, &dormant, &view_reads).await;
    seen.push(lines());
    let served_again = observe(&service, &member, &dormant, &view_reads).await;
    seen.push(lines());

    // A refusal that comes after the store answered.
    refuse();
    markers.push(
        observe(&service, &member, &dormant, &view_reads)
            .await
            .preview_unavailable,
    );
    seen.push(lines());

    // A read that finds no view for the session is an answer of the store
    // too: it says so in one line, and a served read after it says nothing
    // more.
    service.answer_status_view_reads(&session_id);
    service.fail_next_session_read_as_absent();
    let absent = observe(&service, &member, &dormant, &view_reads).await;
    seen.push(lines());
    let served_after_absent = observe(&service, &member, &dormant, &view_reads).await;
    seen.push(lines());

    assert_eq!(
        markers,
        vec![Some(MemberPreviewUnavailable::StoreRefused); 6],
        "every read the store refused reads store_refused"
    );
    assert_eq!(
        (
            served.preview_unavailable,
            served_again.preview_unavailable,
            absent.preview_unavailable,
            served_after_absent.preview_unavailable,
        ),
        (
            None,
            None,
            Some(MemberPreviewUnavailable::SessionAbsent),
            None
        ),
        "the reads the store answered are served, and the one that found no view reads an \
         absent session"
    );
    assert_eq!(
        seen,
        vec![
            (1, 0),
            (1, 0),
            (1, 0),
            (1, 1),
            (1, 1),
            (2, 1),
            (2, 2),
            (2, 2)
        ],
        "(refusal lines, served-again lines) after: two reads of the dormant member, two \
         while it is waking, one more dormant, the read the store answered, a second served \
         read, a new refusal, a read that found no view, a served read after it"
    );
}

/// A refusal answers no read and is logged once for the member's session
/// and the projection target it was read for, however many reads meet it:
/// for a poisoned scope, a quarantined scope and a lost realm alike. Once
/// the member is rebound (its fence token changes) the refusal is logged
/// once more, for the new target. A read that fails with no refusal of the
/// store leaves the mark as it is: the refusal behind it is not logged
/// again. A read the store answers is served for the very target the
/// refusal was logged for, and it drops the mark: a refusal that comes
/// after it is logged again, once. A read that finds no view for the
/// session is an answer of the store too, and drops the mark as well.
#[tokio::test]
async fn a_refusal_is_logged_once_for_its_target_and_answers_no_read() {
    use crate::runtime::actor::member_status_lane::MemberStatusViewReads;
    use crate::runtime::handle::MemberPreviewUnavailable;
    use crate::runtime::state::{MemberStatusProjectionTarget, MemberStatusSessionObservation};

    /// Whether `observed` is the refusal `expected`, by its type and the
    /// scopes it names. No text is compared.
    fn same_refusal(observed: &RuntimeStoreError, expected: &RuntimeStoreError) -> bool {
        match (observed, expected) {
            (
                RuntimeStoreError::ScopeRefused { scopes: observed },
                RuntimeStoreError::ScopeRefused { scopes: expected },
            ) => observed == expected,
            (RuntimeStoreError::RealmRefused { .. }, RuntimeStoreError::RealmRefused { .. }) => {
                true
            }
            _ => false,
        }
    }

    /// What the observations of one refusal showed.
    #[derive(Debug, PartialEq)]
    struct Seen {
        refusal: &'static str,
        /// Store reads after three observations for the bound target, and
        /// after three more for the rebound one.
        store_reads: [u64; 2],
        /// Refusals logged after: the bound target's observations; the
        /// rebound target's; a read that failed with no refusal of the store
        /// and the refusal behind it; the read the store answered; the two
        /// refusals behind that; a read that found no view for the session
        /// and the refusal behind it.
        logged: [usize; 6],
        /// The read that failed with no refusal of the store read as a
        /// failed read, with no store refusal.
        read_failed: bool,
        /// The read the store answered was served, for the very target the
        /// refusal was logged for, and carried no refusal.
        served: bool,
        /// The read that found no view for the session read as an absent
        /// session, with no store refusal.
        view_absent: bool,
    }

    let (handle, service) = create_test_mob(sample_definition()).await;
    let (captured, _capture) = capture_warnings();
    // Gathered for all three refusals before any is judged, so that one row
    // shows them all.
    let mut seen = Vec::new();
    for (name, refusal) in REFUSALS {
        let member = AgentIdentity::from(format!("{name}-logged").as_str());
        let session_id = handle
            .spawn(ProfileName::from("worker"), member.clone(), None)
            .await
            .expect("spawn")
            .bridge_session_id()
            .expect("session-backed member")
            .clone();
        let refuse = || {
            let refused_session = session_id.clone();
            service.refuse_status_view_reads(&session_id, move || {
                SessionError::Store(Box::new(refusal(&refused_session)))
            });
        };
        let the_refusal = refusal(&session_id);
        let reads = || {
            service
                .durable_reads_of(&session_id)
                .member_status_durable_head
        };
        let logged = || {
            let session = session_id.to_string();
            captured
                .lock()
                .expect("captured warnings lock")
                .iter()
                .filter(|fields| {
                    field(fields, "bridge_session_id") == Some(session.as_str())
                        && field(fields, "message").is_some_and(|message| {
                            message.contains(
                                "member status session view read refused by the host store",
                            )
                        })
                })
                .count()
        };
        let assert_refused = |observation: &MemberStatusSessionObservation| {
            assert_eq!(
                observation.preview_unavailable,
                Some(MemberPreviewUnavailable::StoreRefused),
                "{name}"
            );
            assert!(
                observation
                    .store_refusal
                    .as_ref()
                    .is_some_and(|observed| same_refusal(observed, &the_refusal)),
                "{name}: the observation carries the store's typed refusal: {:?}",
                observation.store_refusal
            );
        };

        refuse();
        let view_reads = MemberStatusViewReads::default();
        let bound = MemberStatusProjectionTarget {
            bridge_session_id: Some(session_id.clone()),
            include_local_session_details: true,
            agent_runtime_id: Some(crate::ids::AgentRuntimeId::new(
                member.clone(),
                crate::ids::Generation::new(0),
            )),
            fence_token: Some(crate::ids::FenceToken::new(1)),
            dormant: true,
            unborn_seat: false,
        };
        let before = reads();
        for _ in 0..3 {
            assert_refused(&observe(&service, &member, &bound, &view_reads).await);
        }
        let (reads_bound, logged_bound) = (reads() - before, logged());

        // The member is rebound: its fence token changes.
        let rebound = MemberStatusProjectionTarget {
            fence_token: Some(crate::ids::FenceToken::new(2)),
            ..bound.clone()
        };
        for _ in 0..3 {
            assert_refused(&observe(&service, &member, &rebound, &view_reads).await);
        }
        let (reads_rebound, logged_rebound) = (reads() - before, logged());

        // A read that fails with no refusal of the store (the store could
        // not serve it now) says nothing of the refusal: the mark stays as
        // it is, and the refusal behind it is not logged again. In an outage
        // such reads and refusals can alternate.
        service.refuse_status_view_reads(&session_id, || {
            SessionError::Store(Box::new(std::io::Error::other(
                "the store cannot serve the read now",
            )))
        });
        let failed = observe(&service, &member, &rebound, &view_reads).await;
        let read_failed = failed.preview_unavailable == Some(MemberPreviewUnavailable::ReadFailed)
            && failed.store_refusal.is_none();
        refuse();
        assert_refused(&observe(&service, &member, &rebound, &view_reads).await);
        let logged_after_failed_read = logged();

        // The store answers again: the read is asked for the very target
        // the refusal was logged for.
        service.answer_status_view_reads(&session_id);
        let answered = observe(&service, &member, &rebound, &view_reads).await;
        let served = answered.preview_unavailable.is_none() && answered.store_refusal.is_none();
        let logged_answered = logged();

        // A read the store answered drops the mark: a refusal after it is
        // logged again, once.
        refuse();
        for _ in 0..2 {
            assert_refused(&observe(&service, &member, &rebound, &view_reads).await);
        }
        let logged_after_answered = logged();

        // A read that finds no view for the session is an answer of the
        // store too: it drops the mark, and the refusal behind it is logged
        // again.
        service.answer_status_view_reads(&session_id);
        service.fail_next_session_read_as_absent();
        let absent = observe(&service, &member, &rebound, &view_reads).await;
        let view_absent = absent.preview_unavailable
            == Some(MemberPreviewUnavailable::SessionAbsent)
            && absent.store_refusal.is_none();
        refuse();
        assert_refused(&observe(&service, &member, &rebound, &view_reads).await);
        seen.push(Seen {
            refusal: name,
            store_reads: [reads_bound, reads_rebound],
            logged: [
                logged_bound,
                logged_rebound,
                logged_after_failed_read,
                logged_answered,
                logged_after_answered,
                logged(),
            ],
            read_failed,
            served,
            view_absent,
        });
    }
    let expected: Vec<Seen> = REFUSALS
        .iter()
        .map(|&(refusal, _)| Seen {
            refusal,
            // Every observation asks the store: three for the bound target,
            // three more for the rebound one.
            store_reads: [3, 6],
            // One line for the bound target and one more for the rebound
            // one; none for the refusal behind a failed read; none for the
            // answered read; one more for the refusals behind it; one more
            // for the refusal behind an absent view.
            logged: [1, 2, 2, 2, 3, 4],
            read_failed: true,
            served: true,
            view_absent: true,
        })
        .collect();
    assert_eq!(seen, expected);
}

/// A wait on a member whose session read the store refuses ends at once with
/// that refusal, both for one member and for several. Before, it polled the
/// member's status for as long as the caller waited.
#[tokio::test]
async fn a_wait_on_a_store_refused_member_ends_with_the_refusal() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("refused-wait");
    let session_id = handle
        .spawn(ProfileName::from("worker"), member.clone(), None)
        .await
        .expect("spawn")
        .bridge_session_id()
        .expect("session-backed member")
        .clone();
    let refused_session = session_id.clone();
    service.refuse_status_view_reads(&session_id, move || poisoned_session_read(&refused_session));

    let one = tokio::time::timeout(Duration::from_secs(3), handle.wait_one(&member)).await;
    assert!(
        matches!(one, Ok(Err(_))),
        "wait_one ends with the refusal: {one:?}"
    );
    assert!(
        matches!(&one, Ok(Err(error)) if is_refusal_of(error, &session_id)),
        "wait_one ends with the store's typed refusal: {one:?}"
    );
    let all = tokio::time::timeout(
        Duration::from_secs(3),
        handle.wait_all(std::slice::from_ref(&member)),
    )
    .await;
    assert!(
        matches!(all, Ok(Err(_))),
        "wait_all ends with the refusal: {all:?}"
    );
    assert!(
        matches!(&all, Ok(Err(error)) if is_refusal_of(error, &session_id)),
        "wait_all ends with the store's typed refusal: {all:?}"
    );
}

/// A wait that ends with the store's refusal remembers nothing: the wait
/// that follows asks the store again, and ends with the refusal the store
/// answers then. Before, the first refusal was recorded and every later
/// wait on the member ended from that record, with no read of its session.
#[tokio::test]
async fn each_wait_on_a_store_refused_member_asks_the_store() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("refused-waits");
    let session_id = handle
        .spawn(ProfileName::from("worker"), member.clone(), None)
        .await
        .expect("spawn")
        .bridge_session_id()
        .expect("session-backed member")
        .clone();
    let refused_session = session_id.clone();
    service.refuse_status_view_reads(&session_id, move || poisoned_session_read(&refused_session));
    let before = service
        .durable_reads_of(&session_id)
        .member_status_durable_head;
    for wait in 1..=3_u64 {
        let ended = tokio::time::timeout(Duration::from_secs(3), handle.wait_one(&member)).await;
        assert!(
            matches!(&ended, Ok(Err(error)) if is_refusal_of(error, &session_id)),
            "wait {wait} ends with the store's typed refusal: {ended:?}"
        );
        assert_eq!(
            service
                .durable_reads_of(&session_id)
                .member_status_durable_head
                - before,
            wait,
            "wait {wait} asked the store: no earlier refusal ended it"
        );
    }
}

/// Once the store answers the member's session read again, a wait on the
/// member no longer ends with the refusal an earlier wait ended with: it
/// waits for the member, as a wait on any member that is not final does.
/// Before, the refusal recorded at the first read ended every later wait on
/// the member, for as long as the member's binding stayed the same.
///
/// This row proves the wait's status read. Whether the member can be woken
/// again is its runtime registration's reload, a separate fact.
#[tokio::test]
async fn a_wait_after_the_store_answers_again_waits_for_the_member() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("recovered-wait");
    let session_id = handle
        .spawn(ProfileName::from("worker"), member.clone(), None)
        .await
        .expect("spawn")
        .bridge_session_id()
        .expect("session-backed member")
        .clone();
    let refused_session = session_id.clone();
    service.refuse_status_view_reads(&session_id, move || poisoned_session_read(&refused_session));
    let refused = tokio::time::timeout(Duration::from_secs(3), handle.wait_one(&member)).await;
    assert!(
        matches!(&refused, Ok(Err(error)) if is_refusal_of(error, &session_id)),
        "the wait ends with the store's typed refusal while the store refuses: {refused:?}"
    );

    // The store has recovered the scope: it answers the next read.
    service.answer_status_view_reads(&session_id);
    let waiting = tokio::time::timeout(Duration::from_secs(1), handle.wait_one(&member)).await;
    assert!(
        waiting.is_err(),
        "the member is not final and the store answers its read: the wait goes on, it does \
         not end with the earlier refusal: {waiting:?}"
    );
}

/// A kickoff wait on an autonomous member whose kickoff is still pending and
/// whose session read the store refuses ends with that refusal, before its
/// own timeout. Before, it polled until the timeout.
#[tokio::test]
async fn a_kickoff_wait_on_a_store_refused_member_ends_with_the_refusal() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    service.set_start_turn_delay_ms(60_000);
    let lead = AgentIdentity::from("refused-kickoff");
    let session_id = handle
        .spawn(ProfileName::from("lead"), lead.clone(), None)
        .await
        .expect("spawn")
        .bridge_session_id()
        .expect("session-backed member")
        .clone();
    let refused_session = session_id.clone();
    service.refuse_status_view_reads(&session_id, move || poisoned_session_read(&refused_session));

    let ended = tokio::time::timeout(
        EVENT_GUARD,
        handle.wait_for_members_kickoff_complete(
            std::slice::from_ref(&lead),
            Some(Duration::from_secs(3)),
        ),
    )
    .await
    .expect("the kickoff wait ends within its own timeout");
    let error = ended.expect_err("the kickoff wait ends with an error");
    assert!(
        !matches!(error, MobError::KickoffWaitTimedOut { .. }),
        "the kickoff wait ends with the refusal, not at its timeout: {error:?}"
    );
    assert!(
        is_refusal_of(&error, &session_id),
        "the kickoff wait ends with the store's typed refusal: {error:?}"
    );
}
