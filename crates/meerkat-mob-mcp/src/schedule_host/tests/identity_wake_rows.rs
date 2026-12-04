//! Rows of a member's wake outside a fired occurrence
//! (`SurfaceScheduleMobHost::deliver_identity_wake` on the stock mob host).

use super::*;
use meerkat::surface::IdentityWakeDelivery;

const WAKE_WORDS: &str = "A schedule that targets this agent expired.";

/// The identity a wake of one expired schedule is delivered under.
fn wake_identity() -> ScheduleDeliveryIdentity {
    ScheduleDeliveryIdentity {
        idempotency_key: "schedule-expired:sched-1:3".to_string(),
        correlation_id: "0d9f2c5e-3b1a-5c4d-8e7f-6a5b4c3d2e1f".to_string(),
    }
}

/// The schedule a row's wake is about. The stock host judges no delivery
/// by its schedule, so any id serves.
fn wake_schedule() -> meerkat::ScheduleId {
    meerkat::ScheduleId::new()
}

/// The wake of member `member` of mob `ops`: its words are the prompt.
fn member_wake(member: &str) -> IdentityTargetBinding {
    IdentityTargetBinding::resumable(
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: "ops".to_string(),
            role: String::new(),
            member: member.to_string(),
        }),
        ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text(WAKE_WORDS.to_string()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    )
}

/// A host over a recording runtime that holds member `deploy-monitor`.
fn host_with_the_member() -> (Arc<RecordingMobRuntime>, MobMcpScheduleHost) {
    let runtime = Arc::new(RecordingMobRuntime::default());
    runtime.with_member("deploy-monitor");
    let host = MobMcpScheduleHost::from_runtime(runtime.clone());
    (runtime, host)
}

fn standing_is(runtime: &RecordingMobRuntime, standing: MemberDeliveryStanding) {
    *runtime
        .member_delivery_standing
        .lock()
        .expect("member delivery standing lock") = Some(standing);
}

/// A member's wake outside a fired occurrence is delivered as a scheduled
/// prompt for the member is: the member is sent the wake's words once, under
/// the wake's key, and the mob holds the delivery's record. A replay under
/// the key is answered from that record and sends nothing twice.
#[tokio::test]
async fn a_members_wake_outside_a_fired_occurrence_is_delivered_once_under_its_key() {
    let (runtime, host) = host_with_the_member();
    let identity = wake_identity();
    let binding = member_wake("deploy-monitor");

    let first = host
        .deliver_identity_wake(&wake_schedule(), &identity, &binding)
        .await
        .expect("the wake is answered");
    assert_eq!(
        first,
        Some(IdentityWakeDelivery::admitted(
            ScheduleAdmissionOutcome::Accepted
        )),
        "the member's wake is delivered by the mob host"
    );
    let again = host
        .deliver_identity_wake(&wake_schedule(), &identity, &binding)
        .await
        .expect("the replay is answered");
    assert_eq!(
        again,
        Some(IdentityWakeDelivery::admitted(
            ScheduleAdmissionOutcome::Deduplicated
        )),
        "a replay under the key is answered from the delivery's record"
    );
    assert_eq!(
        runtime.sent_members.lock().expect("sent lock").as_slice(),
        &[(
            "ops".to_string(),
            "deploy-monitor".to_string(),
            WAKE_WORDS.to_string(),
            identity.idempotency_key.clone(),
        )],
        "the member is sent the wake's words once"
    );
    assert!(
        matches!(
            runtime
                .load_external_delivery(&MobId::from("ops"), &identity.idempotency_key)
                .await,
            Ok(Some(_))
        ),
        "the mob holds the delivery's record"
    );
}

/// A member whose life ended is answered as ended, by the mob's standing of
/// it, read before anything is recorded: nothing is sent and the mob holds
/// no record of a delivery.
#[tokio::test]
async fn a_wake_for_a_member_whose_life_ended_is_answered_as_ended_with_nothing_begun() {
    let (runtime, host) = host_with_the_member();
    standing_is(
        &runtime,
        MemberDeliveryStanding::IdentityEnded {
            detail: "the member's retirement is complete".to_string(),
        },
    );
    let identity = wake_identity();

    let answer = host
        .deliver_identity_wake(&wake_schedule(), &identity, &member_wake("deploy-monitor"))
        .await
        .expect("the wake is answered");
    assert_eq!(
        answer,
        Some(IdentityWakeDelivery::ended(
            "the member's retirement is complete"
        )),
        "the member's end is the answer"
    );
    assert!(
        runtime.sent_members.lock().expect("sent lock").is_empty(),
        "nothing is sent"
    );
    assert!(
        matches!(
            runtime
                .load_external_delivery(&MobId::from("ops"), &identity.idempotency_key)
                .await,
            Ok(None)
        ),
        "no delivery is begun"
    );
}

/// An archived identity is not gone and takes nothing until it is
/// unarchived: its wake is answered as one this host does not deliver, with
/// nothing begun. A member that takes no delivery right now is the
/// deferral.
#[tokio::test]
async fn a_wake_for_an_archived_identity_is_not_delivered_and_one_not_takeable_now_is_deferred() {
    let (runtime, host) = host_with_the_member();
    let identity = wake_identity();
    standing_is(
        &runtime,
        MemberDeliveryStanding::Archived {
            detail: "archived by an operator".to_string(),
        },
    );
    let archived = host
        .deliver_identity_wake(&wake_schedule(), &identity, &member_wake("deploy-monitor"))
        .await
        .expect("the wake is answered");
    assert!(
        matches!(
            archived,
            Some(IdentityWakeDelivery::NeverDeliveredHere { .. })
        ),
        "an archived identity's wake is not delivered here: {archived:?}"
    );

    standing_is(
        &runtime,
        MemberDeliveryStanding::NotNow {
            detail: "the mob is stopped".to_string(),
        },
    );
    let not_now = host
        .deliver_identity_wake(&wake_schedule(), &identity, &member_wake("deploy-monitor"))
        .await;
    assert!(
        matches!(
            not_now,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ),
        "a member that takes no delivery now is the deferral: {not_now:?}"
    );
    assert!(
        runtime.sent_members.lock().expect("sent lock").is_empty(),
        "nothing is sent in either case"
    );
}

/// A delivery the mob recorded as failed under the wake's key is answered
/// as failed, from that record, at every ask. It is not the answer of a
/// wake this host does not deliver to the identity as it stands: nothing
/// about the identity can change what the record says. Nothing is sent.
#[tokio::test]
async fn a_wake_whose_delivery_the_mob_recorded_as_failed_is_answered_as_failed_at_every_ask() {
    let (runtime, host) = host_with_the_member();
    let identity = wake_identity();
    let binding = member_wake("deploy-monitor");
    let (_, intent) = mob_delivery_intent(
        MobId::from("ops"),
        &identity,
        MobExternalDeliveryTargetKind::MemberSend,
        binding
            .stable_key()
            .expect("the wake's binding has a stable key"),
    )
    .expect("the delivery's intent is built");
    assert!(
        matches!(
            runtime.begin_external_delivery(&intent).await,
            Ok(MobExternalDeliveryBeginOutcome::Begun)
        ),
        "the row's delivery is begun under the wake's key"
    );
    runtime
        .complete_external_delivery(
            &intent,
            &MobExternalDeliveryTerminal::failed_with_class(
                MobFailureClass::RuntimeRejected,
                "the member's inbox refused the wake",
            ),
        )
        .await
        .expect("the failed terminal is recorded");

    for ask in ["the first ask", "a later ask"] {
        let answer = host
            .deliver_identity_wake(&wake_schedule(), &identity, &binding)
            .await
            .expect("the wake is answered");
        assert!(
            matches!(answer, Some(IdentityWakeDelivery::DeliveryFailed { .. })),
            "{ask} is answered from the failed record: {answer:?}"
        );
    }
    assert!(
        runtime.sent_members.lock().expect("sent lock").is_empty(),
        "nothing is sent"
    );
}

/// An identity that is no mob member's is not this host's to wake.
#[tokio::test]
async fn a_wake_for_an_identity_that_is_no_mob_members_is_not_this_hosts() {
    let (runtime, host) = host_with_the_member();
    let binding = IdentityTargetBinding::resumable(
        "domain:security",
        ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text(WAKE_WORDS.to_string()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    );
    let answer = host
        .deliver_identity_wake(&wake_schedule(), &wake_identity(), &binding)
        .await
        .expect("the wake is answered");
    assert_eq!(answer, None, "the caller resolves such an identity itself");
    assert!(
        runtime.sent_members.lock().expect("sent lock").is_empty(),
        "nothing is sent"
    );
}
