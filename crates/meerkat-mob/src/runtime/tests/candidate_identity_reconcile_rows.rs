//! A candidate composition's actor and the mob's identity intents.
//!
//! A host adopts an identity by writing its intent row, and an actor of the
//! mob reconciles the rows it finds, at its start and on its safety scan's
//! cadence: it claims the identity's lease and records what it decided in
//! the identity's status row, and for a row it cannot read it records that.
//! An actor of a candidate composition certifies a launch without acting, so
//! it starts no such reconcile. It claims no lease and writes no status row,
//! and the launch that follows it finds each identity's lease as the last
//! speaking launch left it. A speaking launch reconciles as before.

use super::*;
use crate::identity::{
    IdentityConvergenceStatus, IdentityIntentRecord, IdentityLeaseRecord,
    IdentityReconcileDecision, IdentityStoredObservation,
};
use crate::runtime::MobCompositionAuthority;

/// Bound for one step (a convergence, a launch); it only turns a hang into a
/// failure.
const STEP: Duration = Duration::from_secs(30);

/// How long a launch is given to act on an intent row before its rows are
/// read. A reconcile that starts lands its lease claim within a few
/// milliseconds of the scan that queued it.
const SETTLE: Duration = Duration::from_millis(600);

/// The safety scan's cadence in the rows that reach it, in place of its five
/// minutes.
const SAFETY_SCAN: Duration = Duration::from_millis(40);

fn id(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

/// What the mob's identity stores hold for one identity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct IdentityRows {
    intent: IdentityStoredObservation<IdentityIntentRecord>,
    lease: IdentityStoredObservation<IdentityLeaseRecord>,
    status: IdentityStoredObservation<IdentityConvergenceStatus>,
}

/// The lease epoch an identity's lease row has reached, and its live claim's
/// incarnation, if any.
fn lease_of(rows: &IdentityRows) -> (u64, Option<String>) {
    match &rows.lease {
        IdentityStoredObservation::Valid(record) => (
            record.epoch_highwater,
            record
                .active
                .as_ref()
                .map(|claim| claim.incarnation_id.clone()),
        ),
        other => panic!("the identity's lease row reads: {other:?}"),
    }
}

/// Whether `status` records that the identity's intent row cannot be read.
fn records_an_unreadable_row(
    status: &IdentityStoredObservation<IdentityConvergenceStatus>,
) -> bool {
    matches!(
        status,
        IdentityStoredObservation::Valid(IdentityConvergenceStatus {
            decision: Some(IdentityReconcileDecision::RepairBlocked),
            detail: Some(detail),
            ..
        }) if detail.contains("identity intent row")
    )
}

/// A mob's in-memory stores, over a persistent session service, as a speaking
/// launch of the mob left them at its shutdown.
struct MobStores {
    storage: MobStorage,
    identity: InMemoryMobIdentityStore,
    service: Arc<meerkat_session::PersistentSessionService<PersistentMockBuilder>>,
    mob_id: MobId,
}

impl MobStores {
    /// The stores a speaking launch of a new mob leaves at its shutdown.
    /// With `adopted`, that launch spawned the member `adopted`, adopted its
    /// identity and converged it: the stores hold the identity's intent row,
    /// its lease row with no live claim, and its status row.
    async fn left_by_a_speaking_launch(label: &str, adopted: bool) -> Self {
        let events = InMemoryMobEventStore::new();
        let identity = InMemoryMobIdentityStore::paired_with_event_store(
            &events,
            Arc::new(crate::store::SystemMobIdentityStoreClock),
        );
        let identity_member: Arc<dyn crate::store::MobIdentityMemberStore> =
            Arc::new(identity.clone());
        let storage = MobStorage {
            events: Arc::new(events),
            runs: Arc::new(InMemoryMobRunStore::new()),
            specs: Arc::new(InMemoryMobSpecStore::new()),
            definition_projection_composition:
                crate::storage::DefinitionProjectionComposition::Independent,
            runtime_metadata: Arc::new(InMemoryMobRuntimeMetadataStore::new()),
            identity: Arc::new(identity.clone()),
            identity_member: Some(identity_member),
            identity_status: Arc::new(InMemoryMobIdentityStatusStore::new()),
            identity_status_projection_order: Default::default(),
            realm_profiles: None,
            forked_participants: None,
        };
        let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let service = Arc::new(meerkat_session::PersistentSessionService::new(
            PersistentMockBuilder,
            16,
            session_store,
            runtime_store,
            blob_store,
        ));
        let handle = MobBuilder::new(
            with_unique_mob_id(sample_definition(), label),
            storage.clone(),
        )
        .with_session_service(service.clone())
        .create()
        .await
        .expect("create the mob");
        let mob_id = handle.mob_id().clone();
        let member = id("adopted");
        if adopted {
            let mut spec = SpawnMemberSpec::new("worker", member.clone());
            spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
            handle.spawn_spec(spec).await.expect("spawn the member");
            let session = handle
                .resolve_bridge_session_id(&member)
                .await
                .expect("a session-backed member");
            super::member_history::adopt_existing_member(&handle, &member, &session, "worker")
                .await;
            super::member_history::await_adoption_convergence(&handle, &member).await;
        }
        tokio::time::timeout(STEP, handle.shutdown())
            .await
            .expect("the shutdown answers")
            .expect("shut the mob down");
        // A lease the shutdown kept is let go, as its expiry would.
        if let IdentityStoredObservation::Valid(record) = storage
            .identity
            .observe_identity_lease(&mob_id, &member)
            .await
            .expect("read the identity lease")
            && let Some(held) = record.active
        {
            assert!(
                storage
                    .identity
                    .release_identity_lease(&mob_id, &member, &held)
                    .await
                    .expect("release the lease"),
                "the stopped launch's lease is released"
            );
        }
        Self {
            storage,
            identity,
            service,
            mob_id,
        }
    }

    /// `name`'s rows as the stores hold them now.
    async fn rows(&self, name: &str) -> IdentityRows {
        let identity = id(name);
        IdentityRows {
            intent: self
                .storage
                .identity
                .observe_identity_intent(&self.mob_id, &identity)
                .await
                .expect("read the intent row"),
            lease: self
                .storage
                .identity
                .observe_identity_lease(&self.mob_id, &identity)
                .await
                .expect("read the lease row"),
            status: self
                .storage
                .identity_status
                .load_identity_convergence_status(&self.mob_id, &identity)
                .await
                .expect("read the status row"),
        }
    }

    /// Every status row the stores hold for the mob.
    async fn statuses(
        &self,
    ) -> BTreeMap<AgentIdentity, IdentityStoredObservation<IdentityConvergenceStatus>> {
        self.storage
            .identity_status
            .list_identity_convergence_statuses(&self.mob_id)
            .await
            .expect("read the status rows")
    }

    /// Store a row for `name` that is no intent row any build reads.
    async fn plant_unreadable_intent(&self, name: &str) {
        self.identity
            .put_raw_identity_row(&self.mob_id, &id(name), b"not an intent row".to_vec())
            .await;
    }

    /// Take `name`'s intent row out of the store and answer it.
    async fn take_intent(&self, name: &str) -> IdentityIntentRecord {
        let identity = id(name);
        let record = match self
            .storage
            .identity
            .observe_identity_intent(&self.mob_id, &identity)
            .await
            .expect("read the intent row")
        {
            IdentityStoredObservation::Valid(record) => record,
            other => panic!("{name}'s intent row reads: {other:?}"),
        };
        self.identity
            .remove_identity_row_for_test(&self.mob_id, &identity)
            .await;
        record
    }

    /// Store `record` as `name`'s intent row, as a speaking launch of
    /// another process writes it.
    async fn put_intent(&self, name: &str, record: &IdentityIntentRecord) {
        self.identity
            .put_raw_identity_row(
                &self.mob_id,
                &id(name),
                serde_json::to_vec(record).expect("an intent row serializes"),
            )
            .await;
    }

    /// Make the safety scan of the mob's next launches run on a short
    /// cadence.
    fn shorten_the_safety_scan(&self) {
        crate::runtime::actor::set_identity_reconcile_safety_page_interval_for_test(
            &self.mob_id,
            SAFETY_SCAN,
        );
    }

    /// The census lines the mob's launches have written for identity
    /// reconciliation they held back, by kind, in the order they were said.
    fn census(&self) -> Vec<&'static str> {
        crate::runtime::actor::identity_reconcile_withheld_census_for_test(&self.mob_id)
    }

    /// Start a launch of the stored mob as the composition `authority`.
    async fn launch(&self, authority: MobCompositionAuthority) -> MobHandle {
        tokio::time::timeout(
            STEP,
            Box::pin(
                MobBuilder::for_resume(self.storage.clone())
                    .with_session_service(self.service.clone())
                    .with_composition_authority(authority)
                    .notify_orchestrator_on_resume(false)
                    .resume(),
            ),
        )
        .await
        .expect("the launch answers")
        .expect("the launch starts")
    }

    /// Give `launch` the time a reconcile takes to start, its actor serving
    /// commands meanwhile.
    async fn settle(&self, launch: &MobHandle) {
        let deadline = tokio::time::Instant::now() + SETTLE;
        while tokio::time::Instant::now() < deadline {
            launch.status().await.expect("the launch's actor answers");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Wait, within one step, until the speaking launch `launch` holds
    /// `name`'s lease and has converged the identity under it. Answers
    /// whether it waited on a lease first.
    async fn converged_under_a_new_lease(
        &self,
        launch: &MobHandle,
        name: &str,
        after_epoch: u64,
    ) -> bool {
        let identity = id(name);
        let mut waited_on_a_lease = false;
        let converged = tokio::time::timeout(STEP, async {
            loop {
                if let IdentityStoredObservation::Valid(status) = launch
                    .identity_convergence_status(&identity)
                    .await
                    .expect("read the convergence")
                {
                    waited_on_a_lease |=
                        status.decision == Some(IdentityReconcileDecision::AwaitLease);
                    if status.decision == Some(IdentityReconcileDecision::Converged)
                        && status
                            .lease_epoch
                            .is_some_and(|claimed| claimed > after_epoch)
                    {
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            converged.is_ok(),
            "the speaking launch converges {name} under a new lease: {:?}",
            self.rows(name).await
        );
        waited_on_a_lease
    }

    /// Wait, within one step, until a status row records that `name`'s
    /// intent row cannot be read.
    async fn unreadable_row_recorded(&self, name: &str) {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let status = self.rows(name).await.status;
            if records_an_unreadable_row(&status) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no status row records {name}'s unreadable intent row: {status:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// A candidate launch over a store that holds a host-adopted identity (a
/// valid intent row, no live lease) starts no reconcile of it: the lease row
/// and the status row are the ones the last speaking launch left, and the
/// intent row is untouched. The speaking launch that follows the candidate
/// claims the lease at its first pass, at the next epoch after the last
/// speaking launch's, and converges without waiting on a lease.
///
/// RED: let a candidate's actor queue the identity at its start scan, as
/// every actor did: its first pass records `AcquireLease` and claims the
/// lease under the candidate's incarnation, before it asks the verdict that
/// stops a candidate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_launch_claims_no_identity_lease_and_writes_no_status() {
    let stores = MobStores::left_by_a_speaking_launch("candidate-valid-intent", true).await;
    let before = stores.rows("adopted").await;
    assert!(
        matches!(&before.intent, IdentityStoredObservation::Valid(_)),
        "the host's intent row is stored: {before:?}"
    );
    let (epoch, holder) = lease_of(&before);
    assert_eq!(holder, None, "no launch holds the lease: {before:?}");

    let candidate = stores
        .launch(MobCompositionAuthority::NonAuthoritative)
        .await;
    stores.settle(&candidate).await;
    let after = stores.rows("adopted").await;
    assert_eq!(
        (&after.lease, &after.status),
        (&before.lease, &before.status),
        "a candidate launch claims no identity lease and writes no reconcile status"
    );
    assert_eq!(
        after.intent, before.intent,
        "a candidate launch leaves the intent row as it was"
    );
    assert_eq!(
        stores.census(),
        ["reconcile"],
        "the candidate says once that it holds a reconcile back"
    );
    crash_stop_and_release_routes(candidate).await;
    assert_eq!(
        stores.rows("adopted").await,
        before,
        "a candidate launch that ended left the identity's rows as it found them"
    );

    // The launch that follows: its first pass claims the lease.
    let speaking = stores.launch(MobCompositionAuthority::Authoritative).await;
    let waited_on_a_lease = stores
        .converged_under_a_new_lease(&speaking, "adopted", epoch)
        .await;
    let now = stores.rows("adopted").await;
    assert!(
        !waited_on_a_lease,
        "the launch that follows waits on no lease: {now:?}"
    );
    let (claimed, holder) = lease_of(&now);
    assert!(
        claimed == epoch + 1 && holder.is_some(),
        "the launch that follows holds the lease at the next epoch after {epoch}: {now:?}"
    );
    assert_eq!(
        stores.census(),
        ["reconcile"],
        "a speaking launch holds nothing back"
    );
    tokio::time::timeout(STEP, speaking.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the mob down");
}

/// A candidate launch over a store that holds an intent row no build reads
/// records nothing about it: the mob has no status row after it, as before
/// it.
///
/// RED: let a candidate's start scan record the row, as every actor's did:
/// the status store holds a `repair_blocked` row for the identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_launch_writes_no_status_for_an_intent_row_it_cannot_read() {
    let stores = MobStores::left_by_a_speaking_launch("candidate-unreadable-intent", false).await;
    stores.plant_unreadable_intent("unreadable").await;
    assert!(
        stores.statuses().await.is_empty(),
        "no status row is stored before the launch"
    );

    let candidate = stores
        .launch(MobCompositionAuthority::NonAuthoritative)
        .await;
    stores.settle(&candidate).await;
    let statuses = stores.statuses().await;
    assert!(
        statuses.is_empty(),
        "a candidate launch writes no reconcile status: {statuses:?}"
    );
    assert_eq!(
        stores.census(),
        ["status"],
        "the candidate says once that it holds a status back"
    );
    crash_stop_and_release_routes(candidate).await;
}

/// A candidate launch acts on no intent row its safety scan finds either.
/// The candidate starts over a store with no intent row, so its start scan
/// finds none; then a host-adopted identity's row and a row no build reads
/// appear, as a speaking launch of another process writes them, and the
/// candidate's safety scan passes over them many times. No lease is claimed
/// and no status row is written or changed.
///
/// RED: let a candidate's safety scan queue and record what it finds, as
/// every actor's did: the adopted identity's lease is claimed under the
/// candidate's incarnation, and the unreadable row gets a `repair_blocked`
/// status.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_candidate_launch_acts_on_no_intent_row_its_safety_scan_finds() {
    let stores = MobStores::left_by_a_speaking_launch("candidate-safety-scan", true).await;
    let adopted = stores.take_intent("adopted").await;
    let before = stores.rows("adopted").await;
    let statuses = stores.statuses().await;
    stores.shorten_the_safety_scan();

    let candidate = stores
        .launch(MobCompositionAuthority::NonAuthoritative)
        .await;
    // The start scan runs before the rows appear: it finds none, and the
    // candidate has nothing to hold back yet.
    stores.settle(&candidate).await;
    assert!(
        stores.census().is_empty(),
        "a start scan that finds no intent row holds nothing back: {:?}",
        stores.census()
    );
    stores.put_intent("adopted", &adopted).await;
    stores.plant_unreadable_intent("unreadable").await;
    stores.settle(&candidate).await;
    let after = stores.rows("adopted").await;
    assert!(
        matches!(&after.intent, IdentityStoredObservation::Valid(_)),
        "the intent row a speaking launch wrote is stored: {after:?}"
    );
    assert_eq!(
        (&after.lease, &after.status),
        (&before.lease, &before.status),
        "a candidate's safety scan claims no identity lease and writes no reconcile status"
    );
    assert_eq!(
        stores.statuses().await,
        statuses,
        "a candidate's safety scan records no row it cannot read"
    );
    // The scan passed over both rows many times and declined each time: the
    // candidate said so once for each kind.
    assert_eq!(
        stores.census(),
        ["reconcile", "status"],
        "the candidate says what it holds back once per start, not once per scan"
    );
    crash_stop_and_release_routes(candidate).await;
}

/// What a candidate launch holds back, it says in warnings. The line for the
/// reconcile it did not start and the line for the status it did not write
/// are WARN lines, as every line of a candidate's census is, so an operator
/// whose log shows warnings alone sees both. The row reads them through the
/// capture this crate's rows read warnings by, which takes no line below
/// WARN. It runs on a runtime of one thread, where the actor writes its
/// lines on the row's own thread.
///
/// RED: write either line below WARN: the capture holds no such line.
#[tokio::test]
async fn a_candidate_launch_says_what_it_holds_back_in_warnings() {
    let stores = MobStores::left_by_a_speaking_launch("candidate-census-warnings", true).await;
    stores.plant_unreadable_intent("unreadable").await;
    // A second registered Dispatch, alive as long as the capture, so a
    // callsite's interest never comes from another thread's default alone.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (captured, _capture) = capture_warnings();

    let candidate = stores
        .launch(MobCompositionAuthority::NonAuthoritative)
        .await;
    stores.settle(&candidate).await;
    crash_stop_and_release_routes(candidate).await;

    let mob_id = stores.mob_id.to_string();
    for (opening, identity) in [
        ("identity reconciliation held back", "adopted"),
        ("identity reconcile status held back", "unreadable"),
    ] {
        let said: Vec<CapturedFields> = captured
            .lock()
            .expect("captured warnings lock")
            .iter()
            .filter(|fields| {
                field(fields, "mob_id") == Some(mob_id.as_str())
                    && field(fields, "message").is_some_and(|message| message.starts_with(opening))
            })
            .cloned()
            .collect();
        assert_eq!(
            said.len(),
            1,
            "the candidate says once, in a warning, what it holds back ({opening}): {said:?}"
        );
        assert_eq!(field(&said[0], "tracing.level"), Some("WARN"), "{said:?}");
        assert_eq!(
            field(&said[0], "agent_identity"),
            Some(identity),
            "the line names the first identity it was declined for: {said:?}"
        );
    }
    assert_eq!(
        stores.census().len(),
        2,
        "the two lines are the candidate's whole census: {:?}",
        stores.census()
    );
}

/// A speaking launch over the same store reconciles the identity as before:
/// its first pass claims the lease at the next epoch and records its
/// decisions, and the identity converges under that lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_speaking_launch_claims_the_identity_lease_and_records_its_decision() {
    let stores = MobStores::left_by_a_speaking_launch("speaking-valid-intent", true).await;
    let before = stores.rows("adopted").await;
    let (epoch, holder) = lease_of(&before);
    assert_eq!(holder, None, "no launch holds the lease: {before:?}");

    let speaking = stores.launch(MobCompositionAuthority::Authoritative).await;
    stores
        .converged_under_a_new_lease(&speaking, "adopted", epoch)
        .await;
    let now = stores.rows("adopted").await;
    let (claimed, holder) = lease_of(&now);
    assert!(
        claimed == epoch + 1 && holder.is_some(),
        "the speaking launch holds the lease at the next epoch after {epoch}: {now:?}"
    );
    assert_ne!(
        now.status, before.status,
        "the speaking launch records its own decision"
    );
    assert!(
        stores.census().is_empty(),
        "a speaking launch holds nothing back: {:?}",
        stores.census()
    );
    tokio::time::timeout(STEP, speaking.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the mob down");
}

/// A speaking launch over a store that holds an intent row no build reads
/// records it as before: the identity's status row says its repair is
/// blocked, and names the row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_speaking_launch_records_an_intent_row_it_cannot_read() {
    let stores = MobStores::left_by_a_speaking_launch("speaking-unreadable-intent", false).await;
    stores.plant_unreadable_intent("unreadable").await;

    let speaking = stores.launch(MobCompositionAuthority::Authoritative).await;
    stores.unreadable_row_recorded("unreadable").await;
    assert!(
        stores.census().is_empty(),
        "a speaking launch holds nothing back: {:?}",
        stores.census()
    );
    tokio::time::timeout(STEP, speaking.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the mob down");
}

/// A speaking launch's safety scan acts on the intent rows it finds, as
/// before. The launch starts over a store with no intent row; then a
/// host-adopted identity's row and a row no build reads appear, and the
/// safety scan takes them up: the adopted identity's lease is claimed at the
/// next epoch, and the unreadable row is recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_speaking_launch_acts_on_the_intent_rows_its_safety_scan_finds() {
    let stores = MobStores::left_by_a_speaking_launch("speaking-safety-scan", true).await;
    let adopted = stores.take_intent("adopted").await;
    let (epoch, holder) = lease_of(&stores.rows("adopted").await);
    assert_eq!(holder, None, "no launch holds the lease");
    stores.shorten_the_safety_scan();

    let speaking = stores.launch(MobCompositionAuthority::Authoritative).await;
    stores.settle(&speaking).await;
    assert_eq!(
        lease_of(&stores.rows("adopted").await),
        (epoch, None),
        "a start scan that finds no intent row claims no lease"
    );
    stores.put_intent("adopted", &adopted).await;
    stores.plant_unreadable_intent("unreadable").await;
    stores.unreadable_row_recorded("unreadable").await;
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let now = stores.rows("adopted").await;
        let (claimed, holder) = lease_of(&now);
        if claimed == epoch + 1 && holder.is_some() {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the safety scan's pass claims the lease at the next epoch after {epoch}: {now:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        stores.census().is_empty(),
        "a speaking launch holds nothing back: {:?}",
        stores.census()
    );
    tokio::time::timeout(STEP, speaking.shutdown())
        .await
        .expect("the shutdown answers")
        .expect("shut the mob down");
}
