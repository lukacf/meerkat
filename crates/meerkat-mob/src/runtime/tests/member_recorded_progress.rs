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
        handle.member_recorded_progress(&member).await,
        None,
        "no member holds the name"
    );
    handle
        .spawn_spec(worker_spec("recorded-progress-worker"))
        .await
        .expect("spawn worker");
    assert_eq!(
        handle.member_recorded_progress(&member).await,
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
        handle.member_recorded_progress(&member).await,
        Some(read.clone()),
        "the recorded progress is the status read's"
    );

    // The member's work ends; nothing reads its status again, so the
    // recorded progress is still the last read's.
    service.set_execution_snapshots(std::iter::empty());
    assert_eq!(
        handle.member_recorded_progress(&member).await,
        Some(read),
        "the recorded progress is as fresh as the last status read"
    );
}

/// A member's recorded progress is answered only for a member the roster
/// lists. MobMachine keeps a retired member's last record under its name
/// until a member is next spawned under it; the read does not answer that
/// record for a name whose member is gone.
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
    assert!(handle.member_recorded_progress(&member).await.is_some());

    service.set_execution_snapshots(std::iter::empty());
    handle.retire(member.clone()).await.expect("retire worker");
    assert!(
        handle
            .get_member(&member)
            .await
            .expect("roster read")
            .is_none(),
        "the retired member is off the roster"
    );
    assert_eq!(
        handle.member_recorded_progress(&member).await,
        None,
        "a retired member's name has no recorded progress"
    );
}

/// A read that meets a roster write waits for it. It answers the member's
/// record once the roster can be read, and never "no record" for a roster
/// it could not read.
#[tokio::test]
async fn the_recorded_progress_read_waits_for_a_roster_write() {
    let (handle, service) = create_test_mob(with_unique_mob_id(
        sample_definition(),
        "roster-write-progress",
    ))
    .await;
    let member = AgentIdentity::from("roster-write-worker");
    handle
        .spawn_spec(worker_spec("roster-write-worker"))
        .await
        .expect("spawn worker");
    service.set_execution_snapshots(std::iter::repeat_n(test_member_execution_snapshot(1, 0), 4));
    let read = handle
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

    let write = handle.roster.write().await;
    let waiting = tokio::spawn({
        let handle = handle.clone();
        let member = member.clone();
        async move { handle.member_recorded_progress(&member).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !waiting.is_finished(),
        "the read waits while the roster is being written"
    );
    drop(write);
    let answered = tokio::time::timeout(STEP, waiting)
        .await
        .expect("the read answers once the roster is released")
        .expect("the read's task");
    assert_eq!(
        answered,
        Some(read),
        "the read answers the member's record, not no record"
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
