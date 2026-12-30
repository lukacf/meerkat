//! What becomes of a schedule aimed at a member private to a person when
//! the order of its end is not the usual one: the schedule is written for
//! the name after the member's retirement began, the member's history
//! cannot be read when its end is shown, or the schedule's delete fails.
//! And what the fires addressed to a name do meanwhile: delivered to a
//! member that holds its name, not delivered to a later holder of an ended
//! private member's name, kept where the record cannot say.
//!
//! Each row makes its order by a write or a fault of its own, never by a
//! wait, with a synthetic schedule text. Each prints what it read
//! (`ROW: ...`).

use std::sync::atomic::{AtomicU32, Ordering};

use meerkat::SchedulePhase;

use super::*;
use crate::private_owners::{EndedPrivateMember, MemberEndSeat, OwedFirstReadInTests};

/// Whether `met` comes to hold ([`eventually`]); `what` is printed when it
/// never does.
async fn comes(what: &str, met: impl Fn() -> bool) -> bool {
    let came = eventually(|| {
        let met = met();
        async move { met.then_some(()) }
    })
    .await
    .is_some();
    if !came {
        eprintln!("ROW: not within {} s: {what}", NEVER.as_secs());
    }
    came
}

/// A recorder of the ends the launch's record hands over, in the seat that
/// is handed an end after the schedules' follower: an end it holds has been
/// followed by the launch's own schedules' follower, whose pass is over.
async fn ends_followed(launch: &Launch) -> Arc<KeptEnds> {
    let kept = Arc::new(KeptEnds::default());
    launch
        .mob()
        .private_owners()
        .follow_member_ends_as(MemberEndSeat::QuestionSets, kept.clone())
        .await;
    kept
}

/// The first end of `name` that `kept` holds.
fn end_of(kept: &KeptEnds, name: &str) -> Option<EndedPrivateMember> {
    kept.0
        .lock()
        .unwrap()
        .iter()
        .find(|ended| ended.member == name)
        .cloned()
}

/// Wait until the launch's event pump has followed every row its mob's
/// journal held when this was called: a shared member is seated under
/// `probe`, and the pump, which follows the journal's rows in order, notes
/// that seating after them.
async fn journal_followed(launch: &Launch, probe: &str) {
    let seated = launch
        .mob()
        .handle()
        .spawn_spec(meerkat_mob::SpawnMemberSpec::new(
            "worker",
            AgentIdentity::from(probe),
        ))
        .await;
    launch.expect(
        seated.is_ok(),
        format!(
            "a member is seated to mark the journal ({probe}): {:?}",
            seated.as_ref().err()
        ),
    );
    let owners = launch.mob().private_owners().clone();
    let noted = comes("the pump notes the marking member's seating", || {
        owners.name_seatings().contains_key(probe)
    })
    .await;
    launch.expect(
        noted,
        "the pump follows the journal up to the marking member",
    );
}

/// Whether the store holds the schedule as deleted within `seconds`.
async fn deleted_within(launch: &Launch, schedule: &str, seconds: u64) -> bool {
    for _ in 0..seconds * 10 {
        if launch.phase(schedule).await == Some(SchedulePhase::Deleted) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// The launch's record owes a first read until what is handed back is
/// dropped. Meanwhile a fire addressed to a name is kept: it is neither
/// delivered nor read as an ended member's, and it is asked again under its
/// claim.
///
/// A row takes it before a private member's retirement where that member's
/// schedule is to be still stored once a later member holds the name. The
/// roster holds a retiring member until its retirement ends, and the record
/// knows the member's end from the retirement's start: a fire that came due
/// in between would be addressed to a name the roster holds and read
/// against a record that knows the ended member, so it would end the
/// schedule there and then, before any later member is seated. How often
/// that happens is a matter of how long a retirement takes against the
/// schedule's interval.
///
/// A Console request waits for a first read the record owes and counts it
/// overdue once its own bound has passed, so a row asks nothing of the
/// Console while it holds one.
fn fires_kept(launch: &Launch) -> OwedFirstReadInTests {
    launch.mob().private_owners().owe_a_first_read_in_tests()
}

/// Whether the schedule is still stored when a member takes its name, so
/// that its fire addressed to that member is what ends it.
enum StoredAtTheSeating {
    /// The schedule was deleted before: no fire of it comes.
    No,
    /// The schedule is stored: its next fire is addressed to the member.
    Yes,
    /// The schedule is stored, and no fire of it has been read since before
    /// the member it was made for began to end ([`fires_kept`], whose value
    /// is held here). The record's read succeeds once the later member is
    /// seated, so the first fire that is read is addressed to that member.
    YesWithItsFiresKept(OwedFirstReadInTests),
}

/// A shared member is seated under `name`, the name of the ended member
/// that `schedule` was made for: nothing of the schedule reaches the
/// member. A schedule that is still stored is waited for until its fire
/// addressed to the member has ended it, and what the member holds is read
/// then; for a schedule deleted before, nine seconds pass first (four
/// intervals of a schedule that fires every two seconds).
/// Where the row kept the schedule's fires
/// ([`StoredAtTheSeating::YesWithItsFiresKept`]), the schedule is still
/// stored at the seating, and its fires are read from then on.
async fn a_later_holder_is_sent_nothing(
    launch: &Launch,
    name: &str,
    schedule: &str,
    stored: StoredAtTheSeating,
) {
    let since = launch.seen.all().len();
    let seated = launch
        .mob()
        .handle()
        .spawn_spec(meerkat_mob::SpawnMemberSpec::new(
            "worker",
            AgentIdentity::from(name),
        ))
        .await;
    launch.expect(
        seated.is_ok(),
        format!(
            "a shared member is seated under the ended member's name: {:?}",
            seated.as_ref().err()
        ),
    );
    let seat = launch.entry(name).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );
    match stored {
        StoredAtTheSeating::No => tokio::time::sleep(Duration::from_secs(9)).await,
        still_stored => {
            if let StoredAtTheSeating::YesWithItsFiresKept(kept) = still_stored {
                let phase = launch.phase(schedule).await;
                launch.expect(
                    phase == Some(SchedulePhase::Active),
                    format!(
                        "the ended member's schedule is still stored when the later holder is \
                         seated (it is {phase:?})"
                    ),
                );
                // The record's read succeeds: a fire addressed to the name
                // is read against the record again.
                drop(kept);
                launch.expect(
                    !launch.mob().private_owners().first_read_pending(),
                    "the record owes no first read once the row's own has succeeded",
                );
            }
            launch.expect(
                launch.deleted(schedule).await,
                format!(
                    "the ended member's schedule is deleted by its fire addressed to the later \
                     holder (it is {:?})",
                    launch.phase(schedule).await
                ),
            );
        }
    }
    let occurrences = launch.occurrences(schedule).await;
    println!(
        "ROW: after a shared member took the name the schedule is {:?}; its last occurrences: \
         {:?}",
        launch.phase(schedule).await,
        occurrences.iter().rev().take(5).rev().collect::<Vec<_>>()
    );
    launch.expect(
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule prompt",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !launch.history_holds_marker(&session).await,
            "the later holder's transcript does not hold the ended member's schedule prompt",
        );
    }
}

/// A schedule the row writes through the launch's schedule service, aimed
/// by a member target at `name` in the launch's mob, firing every two
/// seconds from now with the rows' schedule text: the schedule's id.
async fn schedule_written_for(launch: &Launch, name: &str) -> String {
    let trigger: meerkat::TriggerSpec = serde_json::from_value(json!({
        "type": "interval",
        "start_at_utc": chrono::Utc::now().to_rfc3339(),
        "every_seconds": 2
    }))
    .expect("an interval trigger");
    launch
        .attached
        .service
        .create(meerkat::CreateScheduleRequest {
            name: Some("a reminder".to_owned()),
            description: None,
            trigger,
            target: meerkat::TargetBinding::Mob(Box::new(meerkat::MobTargetBinding::Member {
                mob_id: launch.mob_id.clone(),
                member_id: name.to_owned(),
                action: meerkat::ScheduledMobAction::Send {
                    content: ContentInput::Text(MARKER.to_owned()),
                    render_metadata: None,
                },
            })),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: Some(1),
        })
        .await
        .expect("the row's schedule is stored")
        .schedule_id
        .to_string()
}

/// A private side chat ends: its end is handed over when its retirement
/// begins and once more when the retirement ends. Then a schedule is
/// written for its name, after the retirement began and while no other
/// member holds the name: by the record of who held the name it is the
/// ended member's. Handed the end again, the launch's own follower deletes
/// it. A second schedule written the same way, which no hand-over follows,
/// is still stored when a shared member is seated under the name: nothing
/// of it reaches that member, and its fire addressed to the name ends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_written_for_an_ended_private_members_name_reaches_no_later_holder_of_it() {
    let launch = boot("written-after").await;
    let (app, owner) = private_side_chat(&launch).await;
    let owners = launch.mob().private_owners().clone();
    let ends = ends_followed(&launch).await;
    close(&launch, &app, &owner, SIDE_NAME).await;
    journal_followed(&launch, "written-after-mark").await;
    let handed = ends
        .members()
        .iter()
        .filter(|member| *member == SIDE_NAME)
        .count();
    println!("ROW: the side chat's end was handed over {handed} time(s)");
    launch.expect(
        handed == 2,
        format!(
            "the end is handed over when the retirement begins and once more when it ends \
             (handed over {handed} times)"
        ),
    );
    let Some(end) = end_of(&ends, SIDE_NAME) else {
        launch.expect(false, "the side chat's end is handed over");
        launch.finish().await;
        return;
    };

    // Written after the retirement began, while no member holds the name.
    let first = schedule_written_for(&launch, SIDE_NAME).await;
    let created = launch
        .attached
        .service
        .get(&meerkat::ScheduleId::parse(&first).expect("schedule id"))
        .await
        .expect("read the schedule")
        .config
        .created_at_utc;
    println!(
        "ROW: a schedule for the ended member's name was created at {created}; the retirement \
         began at {} (the schedule is the later: {})",
        end.ended_at,
        created > end.ended_at
    );
    launch.expect(
        created > end.ended_at,
        "the row's order holds: the schedule is created after the retirement began",
    );
    owners.member_ended(end).await;
    let phase = launch.phase(&first).await;
    println!("ROW: the end was handed over again: that schedule is {phase:?}");
    launch.expect(
        phase == Some(SchedulePhase::Deleted),
        format!(
            "a schedule made for the name after the retirement began, while the ended member \
             still held it, is deleted when the end is handed over (it is {phase:?})"
        ),
    );

    // A second one, which no hand-over of the end follows.
    let second = schedule_written_for(&launch, SIDE_NAME).await;
    let phase = launch.phase(&second).await;
    launch.expect(
        phase == Some(SchedulePhase::Active),
        format!("the second schedule is stored (it is {phase:?})"),
    );
    a_later_holder_is_sent_nothing(&launch, SIDE_NAME, &second, StoredAtTheSeating::Yes).await;
    launch.finish().await;
}

/// A private side chat has a schedule that fires into it. When the owner
/// closes it, the read of the mob's member history fails for the three
/// attempts the record makes at the retirement's start, with a store error
/// that can pass; every later read is the store's own. The end is the
/// member's all the same: it is handed over once the history can be read,
/// the schedule is deleted, and nothing of it reaches a member seated under
/// the name afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_private_side_chat_whose_history_could_not_be_read_at_its_end_loses_its_schedule() {
    let launch = boot("unread-end").await;
    let (app, owner) = private_side_chat(&launch).await;
    let owners = launch.mob().private_owners().clone();
    let ends = ends_followed(&launch).await;
    let before = launch.seen.all().len();
    let schedule = launch.make_schedule(SIDE_NAME, 2).await;
    launch.expect(
        launch.fired(before).await,
        "the schedule fires into the private side chat while it lives",
    );

    owners.fail_member_history_reads_in_tests(3);
    close(&launch, &app, &owner, SIDE_NAME).await;
    journal_followed(&launch, "unread-end-mark").await;
    println!(
        "ROW: the side chat is closed and the journal's rows up to its end were followed: \
         history reads still to fail: {}; ends handed over: {:?}; the schedule is {:?}",
        owners.member_history_reads_to_fail_in_tests(),
        ends.members(),
        launch.phase(&schedule).await
    );
    launch.expect(
        owners.member_history_reads_to_fail_in_tests() == 0,
        "the row's fault holds: the three reads at the retirement's start failed",
    );

    // The hand-over itself is waited for, not the delete: a fire of the
    // schedule that comes due before it is addressed to the ended side
    // chat's name, and ends the schedule first.
    let handed_over = comes(
        "the end whose history could not be read at first is handed over",
        || ends.members().iter().any(|member| member == SIDE_NAME),
    )
    .await;
    // The recorder is handed an end after the schedules' follower, whose
    // pass is over by then ([`ends_followed`]).
    let phase = launch.phase(&schedule).await;
    println!(
        "ROW: the hand-over was waited for: ends handed over: {:?}; the schedule is {phase:?}",
        ends.members()
    );
    launch.expect(
        handed_over,
        format!(
            "the end whose history could not be read at first is handed over later (handed: {:?})",
            ends.members()
        ),
    );
    launch.expect(
        phase == Some(SchedulePhase::Deleted),
        format!(
            "the schedule of the side chat whose history could not be read at its end is \
             deleted (it is {phase:?})"
        ),
    );
    a_later_holder_is_sent_nothing(&launch, SIDE_NAME, &schedule, StoredAtTheSeating::No).await;
    launch.finish().await;
}

/// The launch's schedules, whose first `left` deletes fail as a schedule
/// store that refuses the write does; every later delete is the schedule
/// service's own.
struct FirstDeletesFail {
    service: meerkat::ScheduleService,
    left: AtomicU32,
    asked: AtomicU32,
}

#[async_trait::async_trait]
impl crate::schedule_wiring::EndedMemberSchedules for FirstDeletesFail {
    async fn listed(
        &self,
    ) -> Result<(Vec<meerkat::Schedule>, Vec<String>), meerkat::ScheduleDomainError> {
        Ok((self.service.list().await?, Vec::new()))
    }

    async fn delete(
        &self,
        observed: &meerkat::Schedule,
    ) -> Result<(), meerkat::ScheduleDomainError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self
            .left
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            return Err(meerkat::ScheduleDomainError::Internal(
                "the store refuses the write".to_owned(),
            ));
        }
        self.service
            .as_observed(observed)
            .delete()
            .await
            .map(|_| ())
    }
}

/// A private side chat has a schedule that fires into it once, when it is
/// made, and next an hour later. After that first fire the row needs none,
/// and none can come due while the side chat retires, where a fire would be
/// read as an ended member's and would end the schedule before the deletes
/// below were all asked ([`fires_kept`] says why). The launch's follower of
/// its private members' ends is the gateway's own over a schedule store
/// whose first six deletes fail: more than the three tries one hand-over of
/// an end makes, and more than two hand-overs make. When the owner closes
/// the side chat the schedule is still deleted once the store takes the
/// write, and nothing of it reaches a member seated under the name
/// afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_private_side_chats_schedule_whose_deletes_failed_at_its_end_is_deleted_later() {
    let launch = boot("failed-deletes").await;
    let (app, owner) = private_side_chat(&launch).await;
    let failing = Arc::new(FirstDeletesFail {
        service: launch.attached.service.clone(),
        left: AtomicU32::new(6),
        asked: AtomicU32::new(0),
    });
    launch
        .mob()
        .private_owners()
        .follow_member_ends(Arc::new(
            crate::schedule_wiring::EndedPrivateMemberSchedules::over(
                failing.clone(),
                crate::member_key::DefaultMob::new(launch.mob().mob_id().clone()),
            ),
        ))
        .await;
    let before = launch.seen.all().len();
    let schedule = launch.make_schedule(SIDE_NAME, 3600).await;
    launch.expect(
        launch.fired(before).await,
        "the schedule fires into the private side chat while it lives",
    );

    close(&launch, &app, &owner, SIDE_NAME).await;
    journal_followed(&launch, "failed-deletes-mark").await;
    println!(
        "ROW: the side chat is closed and the journal's rows up to its end were followed: \
         deletes asked: {}, still to fail: {}; the schedule is {:?}",
        failing.asked.load(Ordering::SeqCst),
        failing.left.load(Ordering::SeqCst),
        launch.phase(&schedule).await
    );
    launch.expect(
        failing.asked.load(Ordering::SeqCst) >= 3,
        "the row's fault holds: the deletes at the retirement's start were asked and failed",
    );

    let deleted = deleted_within(&launch, &schedule, 45).await;
    println!(
        "ROW: forty-five seconds on at the latest: deletes asked: {}, still to fail: {}; the \
         schedule is {:?}",
        failing.asked.load(Ordering::SeqCst),
        failing.left.load(Ordering::SeqCst),
        launch.phase(&schedule).await
    );
    launch.expect(
        deleted,
        format!(
            "the schedule whose deletes failed at its member's end is deleted once the store \
             takes the write (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    a_later_holder_is_sent_nothing(&launch, SIDE_NAME, &schedule, StoredAtTheSeating::No).await;
    launch.finish().await;
}

/// A private side chat has a schedule that fires into it. The launch's
/// follower of its private members' ends is the gateway's own over a
/// schedule store that refuses every delete it asks, and no fire of the
/// schedule is read from before the side chat's retirement until a shared
/// member is seated under its name ([`fires_kept`]): the schedule is still
/// stored at that seating, whenever its interval puts a fire. The host
/// retires the side chat, since nothing can be asked of the Console
/// meanwhile; a side chat's end by its owner's close on the Console is what
/// other rows of this rig follow. Nothing of the schedule reaches the later
/// member, and the schedule does not stay: its fire addressed to the name
/// is not delivered and ends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_no_end_could_delete_fires_into_no_later_holder_of_its_members_name() {
    let launch = boot("never-deleted").await;
    // The side chat is forked on the Console, and nothing is asked of the
    // Console after that.
    let (_app, _owner) = private_side_chat(&launch).await;
    let failing = Arc::new(FirstDeletesFail {
        service: launch.attached.service.clone(),
        left: AtomicU32::new(u32::MAX),
        asked: AtomicU32::new(0),
    });
    launch
        .mob()
        .private_owners()
        .follow_member_ends(Arc::new(
            crate::schedule_wiring::EndedPrivateMemberSchedules::over(
                failing.clone(),
                crate::member_key::DefaultMob::new(launch.mob().mob_id().clone()),
            ),
        ))
        .await;
    let before = launch.seen.all().len();
    let schedule = launch.make_schedule(SIDE_NAME, 2).await;
    launch.expect(
        launch.fired(before).await,
        "the schedule fires into the private side chat while it lives",
    );

    // No fire of the schedule is read from here until the later holder is
    // seated: one that came due while the side chat retires would end the
    // schedule here.
    let kept = fires_kept(&launch);
    let retired = launch.retire(SIDE_NAME).await;
    launch.expect(
        retired.is_ok() && launch.gone(SIDE_NAME).await,
        format!("the private side chat is retired: {retired:?}"),
    );
    journal_followed(&launch, "never-deleted-mark").await;
    let phase = launch.phase(&schedule).await;
    println!(
        "ROW: the side chat has ended and the journal's rows up to its end were followed: \
         deletes the follower asked: {}; the schedule is {phase:?}",
        failing.asked.load(Ordering::SeqCst)
    );
    launch.expect(
        phase == Some(SchedulePhase::Active),
        format!(
            "the row's fault holds: no delete the follower asked took, and the schedule is \
             stored (it is {phase:?})"
        ),
    );

    a_later_holder_is_sent_nothing(
        &launch,
        SIDE_NAME,
        &schedule,
        StoredAtTheSeating::YesWithItsFiresKept(kept),
    )
    .await;
    launch.finish().await;
}

/// Whether an occurrence of the schedule comes to be delivered and
/// completed ([`eventually`]).
async fn delivers(launch: &Launch, schedule: &str) -> bool {
    eventually(move || async move { delivered_once(launch, schedule).await.then_some(()) })
        .await
        .is_some()
}

/// Whether an occurrence of the schedule has been delivered and completed.
async fn delivered_once(launch: &Launch, schedule: &str) -> bool {
    launch
        .occurrences(schedule)
        .await
        .iter()
        .any(|occurrence| occurrence.contains(" Completed "))
}

/// A schedule is made by a member private to no one for itself, and that
/// member is retired: its schedule stays, as a shared member's does. A
/// member private to a person is then seated under the name and changes
/// the schedule with its own schedule tools (a pause and a resume), and
/// ends. The launch's follower is the gateway's own over a schedule store
/// that refuses every delete it asks, and the launch's record owes a first
/// read from before the private member's retirement until a shared member
/// is seated under the name, so that no fire of the schedule is read
/// meanwhile ([`fires_kept`]), whenever its interval puts one there: the
/// schedule is still stored at that seating. The schedule was made before
/// the private member held the name and last changed while it did: nothing
/// of it reaches the later member, and its fire addressed to the name ends
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_a_private_member_changes_under_a_name_reaches_no_later_holder_of_it() {
    let launch = boot("changed-under").await;
    let failing = Arc::new(FirstDeletesFail {
        service: launch.attached.service.clone(),
        left: AtomicU32::new(u32::MAX),
        asked: AtomicU32::new(0),
    });
    launch
        .mob()
        .private_owners()
        .follow_member_ends(Arc::new(
            crate::schedule_wiring::EndedPrivateMemberSchedules::over(
                failing.clone(),
                crate::member_key::DefaultMob::new(launch.mob().mob_id().clone()),
            ),
        ))
        .await;
    let name = "ledger";

    // A member private to no one makes the schedule and is retired.
    launch.shared("planner", name).await;
    let before = launch.seen.all().len();
    let schedule = launch.make_schedule(name, 2).await;
    launch.expect(
        launch.fired(before).await,
        "the schedule fires into the shared member while it lives",
    );
    let retired = launch.retire(name).await;
    launch.expect(
        retired.is_ok() && launch.gone(name).await,
        format!("the shared member is retired: {retired:?}"),
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        "a shared member's schedule stays when the member is retired",
    );

    // A member private to a person under the name changes the schedule
    // with its own tools, and ends.
    let seated = launch
        .mob()
        .handle()
        .spawn_spec(private_member_spec("planner", name, false))
        .await;
    launch.expect(
        seated.is_ok(),
        format!(
            "a member private to a person is seated under the name: {:?}",
            seated.as_ref().err()
        ),
    );
    for tool in ["meerkat_schedule_pause", "meerkat_schedule_resume"] {
        let answer = launch
            .schedule_read(
                name,
                &format!("{CALL_SCHEDULE_TOOL} tool={tool} id={schedule} please"),
            )
            .await;
        println!(
            "ROW: the private member's {tool} answered: {}",
            answer.chars().take(200).collect::<String>()
        );
    }
    let stored = launch
        .attached
        .service
        .get(&meerkat::ScheduleId::parse(&schedule).expect("schedule id"))
        .await
        .expect("read the schedule");
    println!(
        "ROW: the schedule was created at {} and last changed at {}; it is {:?}",
        stored.config.created_at_utc, stored.config.updated_at_utc, stored.phase
    );
    launch.expect(
        stored.config.updated_at_utc > stored.config.created_at_utc
            && stored.phase == SchedulePhase::Active,
        "the row's order holds: the private member changed the schedule and it is active",
    );
    // No fire of the schedule is read from here until the later holder is
    // seated: one that came due while the private member retires would end
    // the schedule here.
    let kept = fires_kept(&launch);
    let retired = launch.retire(name).await;
    launch.expect(
        retired.is_ok() && launch.gone(name).await,
        format!("the private member is retired: {retired:?}"),
    );
    journal_followed(&launch, "changed-under-mark").await;
    let phase = launch.phase(&schedule).await;
    println!(
        "ROW: the private member ended and the journal's rows up to its end were followed: \
         deletes the follower asked: {}; the schedule is {phase:?}",
        failing.asked.load(Ordering::SeqCst)
    );
    launch.expect(
        phase == Some(SchedulePhase::Active),
        format!(
            "the row's fault holds: no delete the follower asked took, and the schedule is \
             stored (it is {phase:?})"
        ),
    );

    a_later_holder_is_sent_nothing(
        &launch,
        name,
        &schedule,
        StoredAtTheSeating::YesWithItsFiresKept(kept),
    )
    .await;
    launch.finish().await;
}

/// The schedules of members that hold their names fire as before on a
/// launch whose record knows an ended private member. A private side chat
/// ends, and its schedule with it. Then a private member that lives makes
/// a schedule: it fires into that member. Then a shared member is seated
/// under the ended side chat's name and makes a schedule of its own: it
/// fires into that member. Both schedules stay active.
#[tokio::test(flavor = "multi_thread")]
async fn the_schedules_of_members_that_hold_their_names_fire_as_before_once_another_private_member_ended()
 {
    let launch = boot("still-held").await;
    let (app, owner) = private_side_chat(&launch).await;
    let ended = launch.make_schedule(SIDE_NAME, 2).await;
    close(&launch, &app, &owner, SIDE_NAME).await;
    launch.expect(
        launch.deleted(&ended).await,
        format!(
            "the closed private side chat's schedule is deleted (it is {:?})",
            launch.phase(&ended).await
        ),
    );
    journal_followed(&launch, "still-held-mark").await;
    launch.expect(
        launch
            .mob()
            .private_owners()
            .knows_an_ended_private_member(),
        "the launch's record knows an ended private member",
    );

    // A private member that lives: its own schedule fires into it.
    let living = "notes";
    let of_the_living = private_member_with_a_schedule(&launch, living, false).await;
    launch.expect(
        delivers(&launch, &of_the_living).await,
        "an occurrence of the living private member's schedule is delivered",
    );

    // A shared member under the ended side chat's name: its own schedule
    // fires into it.
    launch.shared("planner", SIDE_NAME).await;
    let of_the_later = launch.make_schedule(SIDE_NAME, 2).await;
    launch.expect(
        delivers(&launch, &of_the_later).await,
        "an occurrence of the later holder's own schedule is delivered",
    );
    for (whose, schedule) in [
        ("living private member", &of_the_living),
        ("later holder", &of_the_later),
    ] {
        let phase = launch.phase(schedule).await;
        println!("ROW: the schedule of the {whose} is {phase:?}");
        launch.expect(
            phase == Some(SchedulePhase::Active),
            format!("the schedule of the {whose} stays active (it is {phase:?})"),
        );
    }
    launch.finish().await;
}

/// While the launch's record cannot say who held a name (a first read it
/// owes has not succeeded), a schedule fire addressed to the name is not
/// delivered, and its schedule is kept as it is: nothing is deleted. Once
/// the record's read has succeeded the schedule fires into the member that
/// made it, which holds its name still.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_addressed_to_a_name_is_kept_while_the_record_cannot_say_who_held_it() {
    let launch = boot("not-known").await;
    let (_app, _owner) = private_side_chat(&launch).await;
    let owners = launch.mob().private_owners().clone();

    // The record owes a first read from before the schedule is made, so no
    // fire of it comes before.
    let owed = owners.owe_a_first_read_in_tests();
    let since = launch.seen.all().len();
    let schedule = launch.make_schedule(SIDE_NAME, 2).await;
    // A fire of the schedule is claimed and kept: an occurrence of it
    // stays in its delivery, short of a terminal phase.
    let (launch_ref, schedule_ref) = (&launch, schedule.as_str());
    let kept = eventually(move || async move {
        launch_ref
            .occurrences(schedule_ref)
            .await
            .iter()
            .any(|occurrence| occurrence.contains(" Dispatching "))
            .then_some(())
    })
    .await
    .is_some();
    launch.expect(
        kept,
        "a fire of the schedule is claimed and kept short of a terminal phase",
    );
    let phase = launch.phase(&schedule).await;
    println!(
        "ROW: while the record owes a first read the schedule is {phase:?}; its occurrences: {:?}",
        launch.occurrences(&schedule).await
    );
    launch.expect(
        !launch.fired_since(since) && !delivered_once(&launch, &schedule).await,
        "no fire is delivered while the record cannot say who held the name",
    );
    launch.expect(
        phase == Some(SchedulePhase::Active),
        format!("the schedule is kept as it is while the record cannot say (it is {phase:?})"),
    );

    // The read succeeds: the member that made the schedule holds its name.
    drop(owed);
    let delivered = delivers(&launch, &schedule).await && launch.fired(since).await;
    println!(
        "ROW: once the record's read succeeded the schedule is {:?}; its occurrences: {:?}",
        launch.phase(&schedule).await,
        launch.occurrences(&schedule).await
    );
    launch.expect(
        delivered,
        "the schedule fires into its member once the record can say who held the name",
    );
    launch.finish().await;
}
