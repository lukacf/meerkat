//! A mob host whose own records of its mobs are completed by the first
//! delivery it is asked for cannot say which mobs it holds before that
//! delivery and can after it. The occurrence that asks such a host leaves the
//! wake owed for the reason that ages out, from that same occurrence on.

use super::*;

/// A mob host that cannot say which mobs it holds until a delivery was asked
/// of it, and from then on answers as the host it wraps does.
struct LateKnowingMobHost {
    inner: Arc<RecordingMobHost>,
    delivery_asked: AtomicBool,
}

#[async_trait]
impl SurfaceScheduleMobHost for LateKnowingMobHost {
    async fn probe_mob_target(
        &self,
        binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        self.inner.probe_mob_target(binding).await
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        self.inner
            .deliver_mob_target(occurrence, identity, binding)
            .await
    }

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        self.inner.probe_identity_target(binding).await
    }

    async fn deliver_identity_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        self.delivery_asked.store(true, Ordering::SeqCst);
        self.inner
            .deliver_identity_target(occurrence, identity, binding)
            .await
    }

    async fn identity_holding(&self, binding: &IdentityTargetBinding) -> MobIdentityHolding {
        if self.delivery_asked.load(Ordering::SeqCst) {
            self.inner.identity_holding(binding).await
        } else {
            MobIdentityHolding::CannotSay
        }
    }
}

/// A member of a mob no host holds, under a host that cannot say so until
/// its delivery was asked once. The first fired occurrence asks whether the
/// mob is held (the host cannot say), asks the delivery (it takes nothing),
/// and asks once more whether the mob is held: the host now states it does
/// not hold it, and the wake is left owed for the reason that ages out, with
/// the wait's carrier armed for the time it may end at. It does not wait for
/// another occurrence to be asked again.
#[tokio::test]
async fn a_host_that_can_say_only_after_its_delivery_was_asked_ages_the_wake_at_once() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(LateKnowingMobHost {
        inner: fx.mobs.clone(),
        delivery_asked: AtomicBool::new(false),
    });
    let adapter = Arc::new(
        SharedScheduleTargetAdapter::new(fx.schedules.clone(), session_host, mob_host)
            .with_workgraph_waits_observed_by(Arc::clone(&fx.wg_store), clock.source()),
    );
    let host = fx.start(&adapter);
    let owner = WorkOwnerKey::mob_agent("elsewhere", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_owner(owner), &item, far).await);
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    fx.close(&item).await;
    let armed = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let carriers = fx.carriers().await;
    let [carrier] = &carriers[..] else {
        panic!("one live carrier: {carriers:?}");
    };
    let fired = Occurrence::planned_from_schedule(
        carrier,
        meerkat_schedule::OccurrenceOrdinal(0),
        Utc::now(),
    )
    .expect("an occurrence of the carrier");

    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
    assert_eq!(pass.still_owed[0].wake_key, key);
    assert_eq!(
        pass.still_owed[0].reason,
        WorkWaitWakeOwedReason::RecipientMobUnknown,
        "the host states it does not hold the mob once its delivery was asked: {pass:?}"
    );
    assert!(
        pass.ended_owner_not_found.is_empty() && pass.ended_undeliverable.is_empty(),
        "before the age nothing ends: {pass:?}"
    );
    assert_eq!(
        fx.mobs.asked(),
        vec![ASKED_DELIVERY, ASKED_HOLDING],
        "the delivery is asked once, and then whether the mob is held"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody was woken");
}
