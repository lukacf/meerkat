//! A wait host lists no schedules when it starts. A carrier an earlier host
//! left behind (its run completed, its wait owes nothing, and the host
//! stopped before the pass that deletes it) is found by the one look this
//! host takes among the schedules: the look for the carrier of a wait whose
//! record names none.

use std::sync::atomic::AtomicUsize;

use super::*;

/// The schedule store of these tests: the memory store, with a count of the
/// times the schedules were listed. Every call goes on to the memory store,
/// but a schedule mutation (a delete is one) while a row told it to refuse
/// them.
#[derive(Default)]
pub(super) struct ListCountingScheduleStore {
    inner: MemoryScheduleStore,
    lists: AtomicUsize,
    refuses_schedule_mutations: AtomicBool,
}

impl ListCountingScheduleStore {
    fn lists(&self) -> usize {
        self.lists.load(Ordering::SeqCst)
    }

    /// Refuse every schedule mutation from now on (`true`), or take them
    /// again (`false`).
    pub(super) fn refuse_schedule_mutations(&self, refuse: bool) {
        self.refuses_schedule_mutations
            .store(refuse, Ordering::SeqCst);
    }
}

#[async_trait]
impl ScheduleStore for ListCountingScheduleStore {
    fn kind(&self) -> meerkat_schedule::ScheduleStoreKind {
        self.inner.kind()
    }

    fn wake_mode(&self) -> meerkat_schedule::ScheduleStoreWakeMode {
        self.inner.wake_mode()
    }

    async fn wait_for_durable_wake(&self) -> Result<(), meerkat_schedule::ScheduleStoreError> {
        self.inner.wait_for_durable_wake().await
    }

    async fn acquire_executor_lease(
        &self,
        request: meerkat_schedule::AcquireScheduleExecutorLeaseRequest,
    ) -> Result<
        meerkat_schedule::AcquireScheduleExecutorLeaseOutcome,
        meerkat_schedule::ScheduleStoreError,
    > {
        self.inner.acquire_executor_lease(request).await
    }

    async fn renew_executor_lease(
        &self,
        request: meerkat_schedule::RenewScheduleExecutorLeaseRequest,
    ) -> Result<
        meerkat_schedule::RenewScheduleExecutorLeaseOutcome,
        meerkat_schedule::ScheduleStoreError,
    > {
        self.inner.renew_executor_lease(request).await
    }

    async fn release_executor_lease(
        &self,
        lease: meerkat_schedule::ScheduleExecutorLease,
    ) -> Result<(), meerkat_schedule::ScheduleStoreError> {
        self.inner.release_executor_lease(lease).await
    }

    async fn observe_executor_lease(
        &self,
    ) -> Result<
        meerkat_schedule::ScheduleExecutorLeaseObservation,
        meerkat_schedule::ScheduleStoreError,
    > {
        self.inner.observe_executor_lease().await
    }

    async fn get_store_time_utc(
        &self,
    ) -> Result<DateTime<Utc>, meerkat_schedule::ScheduleStoreError> {
        self.inner.get_store_time_utc().await
    }

    async fn next_action_time_utc(
        &self,
    ) -> Result<meerkat_schedule::ScheduleStoreActionTime, meerkat_schedule::ScheduleStoreError>
    {
        self.inner.next_action_time_utc().await
    }

    async fn read_due_refill_candidates(
        &self,
        limit: usize,
    ) -> Result<meerkat_schedule::ScheduleRefillBatch, meerkat_schedule::ScheduleStoreError> {
        self.inner.read_due_refill_candidates(limit).await
    }

    async fn commit_schedule_write(
        &self,
        write: meerkat_schedule::AuthorizedScheduleWrite,
    ) -> Result<meerkat_schedule::ScheduleTransitionCommit, meerkat_schedule::ScheduleStoreError>
    {
        self.inner.commit_schedule_write(write).await
    }

    async fn get_schedule(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
    ) -> Result<Option<meerkat_schedule::Schedule>, meerkat_schedule::ScheduleStoreError> {
        self.inner.get_schedule(schedule_id).await
    }

    async fn list_schedules(
        &self,
        filter: meerkat_schedule::ScheduleFilter,
    ) -> Result<Vec<meerkat_schedule::Schedule>, meerkat_schedule::ScheduleStoreError> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        self.inner.list_schedules(filter).await
    }

    async fn list_schedules_with_row_faults(
        &self,
        filter: meerkat_schedule::ScheduleFilter,
    ) -> Result<
        (
            Vec<meerkat_schedule::Schedule>,
            Vec<meerkat_schedule::ScheduleStoreRowFault>,
        ),
        meerkat_schedule::ScheduleStoreError,
    > {
        self.lists.fetch_add(1, Ordering::SeqCst);
        self.inner.list_schedules_with_row_faults(filter).await
    }

    async fn commit_occurrence_write(
        &self,
        write: meerkat_schedule::AuthorizedOccurrenceWrite,
    ) -> Result<meerkat_schedule::OccurrenceTransitionCommit, meerkat_schedule::ScheduleStoreError>
    {
        self.inner.commit_occurrence_write(write).await
    }

    async fn commit_occurrence_writes(
        &self,
        writes: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
    ) -> Result<
        Vec<meerkat_schedule::OccurrenceTransitionCommit>,
        meerkat_schedule::ScheduleStoreError,
    > {
        self.inner.commit_occurrence_writes(writes).await
    }

    async fn commit_schedule_mutation(
        &self,
        schedule: meerkat_schedule::AuthorizedScheduleWrite,
        occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
    ) -> Result<meerkat_schedule::ScheduleMutationCommit, meerkat_schedule::ScheduleStoreError>
    {
        if self.refuses_schedule_mutations.load(Ordering::SeqCst) {
            return Err(meerkat_schedule::ScheduleStoreError::Io(
                "the store refuses this schedule mutation".to_string(),
            ));
        }
        self.inner
            .commit_schedule_mutation(schedule, occurrences)
            .await
    }

    async fn commit_wait_timer_retirement(
        &self,
        schedule: meerkat_schedule::AuthorizedScheduleWrite,
        evidence: meerkat_schedule::WaitTimerEvidence,
    ) -> Result<meerkat_schedule::ScheduleMutationCommit, meerkat_schedule::ScheduleStoreError>
    {
        if self.refuses_schedule_mutations.load(Ordering::SeqCst) {
            return Err(meerkat_schedule::ScheduleStoreError::Io(
                "the store refuses this schedule mutation".to_string(),
            ));
        }
        self.inner
            .commit_wait_timer_retirement(schedule, evidence)
            .await
    }

    async fn commit_schedule_refill(
        &self,
        schedule: meerkat_schedule::AuthorizedScheduleWrite,
        occurrences: Vec<meerkat_schedule::AuthorizedOccurrenceWrite>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<meerkat_schedule::ScheduleMutationCommit, meerkat_schedule::ScheduleStoreError>
    {
        self.inner
            .commit_schedule_refill(schedule, occurrences, next_refill_at_utc)
            .await
    }

    async fn record_refill_deadline_if_current(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
        expected_revision: meerkat_schedule::ScheduleRevision,
        expected_refill_at_utc: DateTime<Utc>,
        next_refill_at_utc: Option<DateTime<Utc>>,
    ) -> Result<(), meerkat_schedule::ScheduleStoreError> {
        self.inner
            .record_refill_deadline_if_current(
                schedule_id,
                expected_revision,
                expected_refill_at_utc,
                next_refill_at_utc,
            )
            .await
    }

    async fn get_occurrence(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Option<Occurrence>, meerkat_schedule::ScheduleStoreError> {
        self.inner.get_occurrence(occurrence_id).await
    }

    async fn list_occurrences(
        &self,
        filter: meerkat_schedule::OccurrenceFilter,
    ) -> Result<Vec<Occurrence>, meerkat_schedule::ScheduleStoreError> {
        self.inner.list_occurrences(filter).await
    }

    async fn list_receipts(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
    ) -> Result<Vec<meerkat_schedule::DeliveryReceipt>, meerkat_schedule::ScheduleStoreError> {
        self.inner.list_receipts(occurrence_id).await
    }

    async fn claim_due_occurrences(
        &self,
        lease: &meerkat_schedule::ScheduleExecutorLease,
        request: meerkat_schedule::ClaimDueRequest,
    ) -> Result<meerkat_schedule::ClaimDueResult, meerkat_schedule::ScheduleStoreError> {
        self.inner.claim_due_occurrences(lease, request).await
    }

    async fn renew_occurrence_lease_if_current(
        &self,
        request: meerkat_schedule::RenewOccurrenceLeaseRequest,
    ) -> Result<meerkat_schedule::RenewOccurrenceLeaseResult, meerkat_schedule::ScheduleStoreError>
    {
        self.inner.renew_occurrence_lease_if_current(request).await
    }

    async fn transition_occurrence_if_current(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<uuid::Uuid>,
        transition: meerkat_schedule::OccurrenceLifecycleInput,
    ) -> Result<
        Option<meerkat_schedule::OccurrenceTransitionCommit>,
        meerkat_schedule::ScheduleStoreError,
    > {
        self.inner
            .transition_occurrence_if_current(
                occurrence_id,
                expected_attempt,
                expected_claim_token,
                transition,
            )
            .await
    }

    async fn transition_occurrence_with_receipt_if_current(
        &self,
        occurrence_id: &meerkat_schedule::OccurrenceId,
        expected_attempt: u32,
        expected_claim_token: Option<uuid::Uuid>,
        transition: meerkat_schedule::OccurrenceLifecycleInput,
        runtime_outcome: Option<meerkat_schedule::RuntimeDeliveryOutcome>,
    ) -> Result<
        Option<meerkat_schedule::OccurrenceTransitionCommit>,
        meerkat_schedule::ScheduleStoreError,
    > {
        self.inner
            .transition_occurrence_with_receipt_if_current(
                occurrence_id,
                expected_attempt,
                expected_claim_token,
                transition,
                runtime_outcome,
            )
            .await
    }
}

/// The phase of the schedule `schedule_id`, read by its id.
async fn phase_of(fx: &Fixture, schedule_id: &str) -> meerkat_schedule::SchedulePhase {
    fx.schedules
        .get(&meerkat_schedule::ScheduleId::parse(schedule_id).expect("schedule id"))
        .await
        .expect("the schedule is stored")
        .phase
}

/// A host that starts lists no schedules, and a carrier an earlier host left
/// is deleted by the pass that next looks among the schedules.
///
/// An earlier host arms the carrier of a member's wait and stops. The
/// carrier's occurrence then runs for real, on a driver ticked by hand over
/// that host's adapter, and wakes the member; no pass follows it, as when a
/// host stops between a carrier's run and the pass that deletes it. The
/// carrier is live, its wait owes nothing, and the wait's record names it.
///
/// A new host starts over the same stores. Its start-up pass runs (it
/// delivers a session's wake that was owed) and a pass made by hand finds
/// nothing owed: the schedules were not listed, and the left carrier is
/// still there. Then two members' waits end with no carrier of their own:
/// the pass that arms their carriers lists the schedules once for each wait
/// whose record names no carrier, finds the left carrier there, and deletes
/// it; the carriers it armed stay.
#[tokio::test]
async fn a_host_lists_no_schedules_at_start_and_the_next_lookup_deletes_a_left_carrier() {
    let store = Arc::new(ListCountingScheduleStore::default());
    let mut fx = fixture();
    fx.schedules = ScheduleService::new(Arc::clone(&store) as Arc<dyn ScheduleStore>);
    let far = Utc::now() + chrono::Duration::hours(1);

    // The earlier host: a member's wait and a session's wait, then it stops.
    let earlier = fx.adapter();
    let host = fx.start(&earlier);
    let member_session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &member_session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let members_item = fx.open_item("report the member waits for").await;
    let members_wait = wait_id_of(&open_wait(&fx.tools_of_owner(member), &members_item, far).await);
    let waiting_session = SessionId::new();
    let sessions_item = fx.open_item("report a session waits for").await;
    open_wait(&fx.tools_of_session(&waiting_session), &sessions_item, far).await;
    host.shutdown().await;

    // The member's wait ends; a pass arms its carrier, and the carrier's
    // occurrence runs and wakes the member. No pass follows the run.
    fx.close(&members_item).await;
    let armed = earlier
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let [left] = &armed.carriers_armed[..] else {
        panic!("one carrier is armed: {armed:?}");
    };
    let left = left.clone();
    let driver = ScheduleDriver::new(
        fx.schedules.clone(),
        Arc::clone(&store) as Arc<dyn ScheduleStore>,
        earlier.clone(),
        earlier.clone(),
        "the-earlier-hosts-driver",
        ScheduleDriverConfig {
            claim_limit: 8,
            lease_duration: chrono::Duration::seconds(30),
        },
    );
    driver.tick_once().await.expect("the driver's tick");
    fx.completed_occurrence_of(&left).await;
    fx.until_the_wait(&members_wait, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    driver
        .release_executor_lease()
        .await
        .expect("the earlier host gives up the firing lease");
    drop(driver);
    drop(earlier);
    assert_eq!(fx.mobs.delivered().len(), 1, "the member was woken once");
    assert_eq!(
        phase_of(&fx, &left).await,
        meerkat_schedule::SchedulePhase::Active,
        "the carrier's run does not delete it"
    );
    assert_eq!(
        fx.stored(&members_wait).await.wake_carrier_schedule_id,
        Some(left.clone())
    );

    // A new host starts. A session's wake is owed, so its start-up pass has
    // something to do; a pass by hand after it finds nothing owed.
    fx.close(&sessions_item).await;
    let lists_before_the_start = store.lists();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    until("the start-up pass wakes the session", || {
        !fx.sessions.delivered().is_empty()
    })
    .await;
    let idle = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        idle.still_owed.is_empty()
            && idle.carriers_armed.is_empty()
            && idle.carriers_ended.is_empty()
            && idle.failures.is_empty(),
        "nothing is owed: {idle:?}"
    );
    assert_eq!(
        store.lists(),
        lists_before_the_start,
        "a host that starts, and a pass with nothing owed, list no schedules"
    );
    assert_eq!(
        phase_of(&fx, &left).await,
        meerkat_schedule::SchedulePhase::Active,
        "the left carrier is still there"
    );
    assert_eq!(
        fx.stored(&members_wait).await.wake_carrier_schedule_id,
        Some(left.clone())
    );

    // Two members' waits end with no carrier of their own.
    let mut items = Vec::new();
    for name in ["first", "second"] {
        let owner = WorkOwnerKey::mob_agent("crew", name).expect("member key");
        let item = fx.open_item("report another member waits for").await;
        open_wait(&fx.tools_of_owner(owner), &item, far).await;
        items.push(item);
    }
    host.shutdown().await;
    for item in &items {
        fx.close(item).await;
    }
    let lists_before_the_arming = store.lists();
    let arming = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(arming.carriers_armed.len(), 2, "{arming:?}");
    assert_eq!(
        arming.carriers_ended,
        vec![left.clone()],
        "the look for a wait's carrier found the left carrier: {arming:?}"
    );
    assert!(arming.failures.is_empty(), "{arming:?}");
    assert_eq!(
        store.lists() - lists_before_the_arming,
        2,
        "one look among the schedules for each wait whose record names no carrier"
    );
    assert_eq!(
        phase_of(&fx, &left).await,
        meerkat_schedule::SchedulePhase::Deleted
    );
    assert_eq!(
        fx.stored(&members_wait).await.wake_carrier_schedule_id,
        None,
        "the wait's record no longer names the deleted carrier"
    );
    for carrier in &arming.carriers_armed {
        assert_eq!(
            phase_of(&fx, carrier).await,
            meerkat_schedule::SchedulePhase::Active,
            "a carrier whose wait still owes a wake stays"
        );
    }
}

/// Recovering a member wake forces a real carrier scan. Only the carrier
/// whose complete address was looked up and found absent can be released.
/// A malformed target cannot be retired through the service either.
#[tokio::test]
async fn unreadable_carrier_bindings_survive_a_scan_that_releases_a_named_orphan() {
    use meerkat_schedule::{
        CreateScheduleRequest, HostRunnableName, HostRunnableParams, HostRunnableTargetBinding,
        ScheduleDomainError, SchedulePhase, TriggerSpec, WaitTimerEvidence,
    };
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let item = fx.open_item("member awaiting a report").await;
    let owner = WorkOwnerKey::mob_agent("crew", "reader").expect("member");
    let far = soon(3_600_000);
    let receipt = open_wait(&fx.tools_of_owner(owner), &item, far).await;
    host.shutdown().await;
    fx.close(&item).await;

    let carrier = |payload: Option<Value>| CreateScheduleRequest {
        name: None,
        description: None,
        trigger: TriggerSpec::Once { due_at_utc: far },
        target: TargetBinding::host_runnable(HostRunnableTargetBinding {
            runnable: HostRunnableName::parse(WORKGRAPH_WAIT_CARRIER_RUNNABLE).expect("runnable"),
            params: payload.map(|value| HostRunnableParams::try_from(value).expect("valid JSON")),
        }),
        misfire_policy: Default::default(),
        overlap_policy: Default::default(),
        missing_target_policy: Default::default(),
        labels: Default::default(),
        planning_horizon_days: Some(1),
        planning_horizon_occurrences: Some(1),
    };
    let orphan = json!({"realm_id": REALM, "namespace": NAMESPACE, "wait_id": "wait_missing"});
    let released = fx
        .schedules
        .create(carrier(Some(orphan)))
        .await
        .expect("named carrier");
    let mut retained = Vec::new();
    for payload in [
        None,
        Some(json!("not an address")),
        Some(json!([REALM, NAMESPACE, "wait_missing"])),
        Some(json!({"realm_id": REALM, "namespace": NAMESPACE})),
        Some(json!({"realm_id": "", "namespace": NAMESPACE, "wait_id": "wait_missing"})),
        Some(json!({"realm_id": REALM, "namespace": " default ", "wait_id": "wait_missing"})),
        Some(json!({"realm_id": REALM, "namespace": NAMESPACE, "wait_id": "bad id"})),
        Some(json!({"realm_id": REALM, "namespace": NAMESPACE, "wait_id": "x".repeat(129)})),
    ] {
        let schedule = fx
            .schedules
            .create(carrier(payload))
            .await
            .expect("opaque host payload");
        let rows = fx.occurrences_not_ended(&schedule).await;
        assert_eq!(rows.len(), 1);
        assert!(
            WaitTimerEvidence::ReleasedCarrier
                .check_retirement(&schedule, &rows)
                .is_err()
        );
        assert!(matches!(
            fx.schedules
                .retire_wait_timer(schedule.clone(), WaitTimerEvidence::ReleasedCarrier)
                .await,
            Err(ScheduleDomainError::InvalidSchedule(_))
        ));
        retained.push((schedule, rows));
    }
    let pass = adapter.deliver_owed_workgraph_wakes().await.expect("scan");
    assert!(pass.failures.is_empty(), "{pass:?}");
    assert_eq!(pass.carriers_ended, vec![released.schedule_id.to_string()]);
    assert_eq!(
        fx.phase_of(&released.schedule_id.to_string()).await,
        SchedulePhase::Deleted
    );
    let wait = fx.stored(&wait_id_of(&receipt)).await;
    assert_eq!(pass.carriers_armed.len(), 1);
    assert_eq!(
        wait.wake_carrier_schedule_id.as_ref(),
        pass.carriers_armed.first()
    );
    for (schedule, rows) in retained {
        assert_eq!(
            fx.schedules
                .get(&schedule.schedule_id)
                .await
                .expect("retained"),
            schedule
        );
        assert_eq!(fx.occurrences_not_ended(&schedule).await, rows);
    }
}
