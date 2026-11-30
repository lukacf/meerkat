//! A member's progress as the mob last recorded it, read without the actor,
//! and the limits in force on the admission lanes.
//!
//! `MobHandle::member_recorded_progress` reads the published machine state:
//! what the last status read of the member recorded, and nothing for a
//! member no status read has observed. The Dormant case is asked beside the
//! status read it must equal
//! (`lazy_boot::a_dormant_members_status_reads_idle_and_healthy_with_its_durable_preview`).

use super::*;

/// Bound for test steps that must happen promptly; it only turns a hang into
/// a failure.
const STEP: Duration = Duration::from_secs(10);

/// A turn-driven worker: it has no kickoff turn, so nothing reads its
/// status before the row does.
fn worker_spec(name: &str) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new(ProfileName::from("worker"), AgentIdentity::from(name));
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec
}

/// A name no member holds and a member no status read has observed have no
/// recorded progress: the read answers `None`, never an idle member with no
/// work. After one status read the recorded progress is that read's, and it
/// stays the last read's when the member's work changes without a new read.
#[tokio::test]
async fn the_recorded_progress_of_a_member_is_its_last_status_reads() {
    let (handle, service) =
        create_test_mob(with_unique_mob_id(sample_definition(), "recorded-progress")).await;
    let member = AgentIdentity::from("recorded-progress-worker");
    assert_eq!(
        handle.member_recorded_progress(&member),
        None,
        "no member holds the name"
    );
    handle
        .spawn_spec(worker_spec("recorded-progress-worker"))
        .await
        .expect("spawn worker");
    assert_eq!(
        handle.member_recorded_progress(&member),
        None,
        "no status read has observed the member"
    );

    // The status read observes an open run: one unit of in-flight work.
    service.set_execution_snapshots(std::iter::repeat_n(test_member_execution_snapshot(1, 0), 4));
    let read = handle
        .member_status(&member)
        .await
        .expect("member status")
        .progress
        .expect("a local member's status carries progress");
    assert_eq!(read.in_flight_work, 1);
    // The actor publishes the machine state it recorded the read in.
    let machine_identity = crate::machines::mob_machine::AgentIdentity::from_domain(&member);
    let mut published = handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        STEP,
        published.wait_for(|state| {
            state
                .member_last_observed_at_ms
                .contains_key(&machine_identity)
        }),
    )
    .await
    .expect("the read's observation is published promptly")
    .expect("the machine state watch stays open");
    assert_eq!(
        handle.member_recorded_progress(&member),
        Some(read.clone()),
        "the recorded progress is the status read's"
    );

    // The member's work ends; nothing reads its status again, so the
    // recorded progress is still the last read's.
    service.set_execution_snapshots(std::iter::empty());
    assert_eq!(
        handle.member_recorded_progress(&member),
        Some(read),
        "the recorded progress is as fresh as the last status read"
    );
}

/// A member's recorded progress goes with the member: once the member is
/// retired its name has none, and a member spawned under that name later
/// has none until its own status is read. It never reads the earlier
/// member's.
#[tokio::test]
async fn the_recorded_progress_of_a_retired_members_name_is_gone() {
    let (handle, service) =
        create_test_mob(with_unique_mob_id(sample_definition(), "retired-progress")).await;
    let member = AgentIdentity::from("retired-progress-worker");
    handle
        .spawn_spec(worker_spec("retired-progress-worker"))
        .await
        .expect("spawn worker");
    service.set_execution_snapshots(std::iter::repeat_n(test_member_execution_snapshot(1, 0), 4));
    handle
        .member_status(&member)
        .await
        .expect("member status")
        .progress
        .expect("a local member's status carries progress");
    let machine_identity = crate::machines::mob_machine::AgentIdentity::from_domain(&member);
    let mut published = handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        STEP,
        published.wait_for(|state| {
            state
                .member_last_observed_at_ms
                .contains_key(&machine_identity)
        }),
    )
    .await
    .expect("the read's observation is published promptly")
    .expect("the machine state watch stays open");
    assert!(handle.member_recorded_progress(&member).is_some());

    service.set_execution_snapshots(std::iter::empty());
    handle.retire(member.clone()).await.expect("retire worker");
    tokio::time::timeout(
        STEP,
        published.wait_for(|state| {
            !state
                .member_last_observed_at_ms
                .contains_key(&machine_identity)
        }),
    )
    .await
    .expect("the retire is published promptly")
    .expect("the machine state watch stays open");
    assert_eq!(
        handle.member_recorded_progress(&member),
        None,
        "a retired member's name has no recorded progress"
    );

    handle
        .spawn_spec(worker_spec("retired-progress-worker"))
        .await
        .expect("spawn a worker under the retired member's name");
    assert_eq!(
        handle.member_recorded_progress(&member),
        None,
        "a member spawned under the name starts with no recorded progress"
    );
}

/// The limit a lane's depth is read beside is the lane's own bound.
#[tokio::test]
async fn the_admission_limits_name_the_lane_capacity() {
    let (handle, _service) =
        create_test_mob(with_unique_mob_id(sample_definition(), "admission-limits")).await;
    assert_eq!(
        handle.member_admission_limits().lane_capacity,
        crate::runtime::MEMBER_ADMISSION_LANE_CAPACITY
    );
}
