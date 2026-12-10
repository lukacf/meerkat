//! What a fire addressed to a name does while the launch's record of who
//! held each name has not read its mob's journal up to the member that
//! holds the name now: the record reads those rows of the journal first,
//! and the fire is then read as it is while the record is current. And what
//! the follower of a private member's end does with a later member's
//! schedule in that state.
//!
//! Each row makes its order by a hold of its own on the launch's reader of
//! its mob's journal, never by a wait, with synthetic schedule texts. Each
//! prints what it read (`ROW: ...`).

use meerkat::SchedulePhase;

use super::*;
use crate::private_owners::{
    EndFollowed, EndedPrivateMember, MemberEndSeat, PrivateMemberEndFollower,
};

/// Whether `met` comes to hold ([`eventually`]); `what` is printed when it
/// never does.
pub(super) async fn comes(what: &str, met: impl Fn() -> bool) -> bool {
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

/// Wait until the launch's reader has followed every row its mob's journal
/// held when this was called: a shared member is seated under `probe`, and
/// the reader, which follows the journal's rows in order, notes that
/// seating after them. No schedule is aimed at `probe`, so nothing but the
/// reader notes its seating.
async fn journal_followed(launch: &Launch, probe: &str) {
    let seated = seat_shared(launch, probe).await;
    launch.expect(
        seated,
        format!("a member is seated to mark the journal ({probe})"),
    );
    let owners = launch.mob().private_owners().clone();
    let noted = comes("the reader notes the marking member's seating", || {
        owners.name_seatings().contains_key(probe)
    })
    .await;
    launch.expect(
        noted,
        "the reader follows the journal up to the marking member",
    );
}

/// A follower of the ends of private members, in the seat that is handed an
/// end after the schedules' follower, that does not answer for the end of
/// the member `at` until the row releases it. The launch's reader of its
/// mob's journal hands an end over in line, so while this follower holds
/// one the reader shows the record no later row of the journal. It keeps
/// the member of every end it is handed.
pub(super) struct HeldReader {
    at: &'static str,
    reached: tokio::sync::Notify,
    released: tokio::sync::Semaphore,
    handed: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl PrivateMemberEndFollower for HeldReader {
    async fn member_ended(&self, ended: &EndedPrivateMember) -> EndFollowed {
        self.handed.lock().unwrap().push(ended.member.clone());
        if ended.member == self.at {
            self.reached.notify_one();
            let _released = self.released.acquire().await;
        }
        EndFollowed::Done
    }
}

impl HeldReader {
    /// Installed over `launch`: its reader will be held at the end of the
    /// member `at`.
    pub(super) async fn at(launch: &Launch, at: &'static str) -> Arc<Self> {
        let reader = Arc::new(Self {
            at,
            reached: tokio::sync::Notify::new(),
            released: tokio::sync::Semaphore::new(0),
            handed: std::sync::Mutex::new(Vec::new()),
        });
        launch
            .mob()
            .private_owners()
            .follow_member_ends_as(MemberEndSeat::QuestionSets, reader.clone())
            .await;
        reader
    }

    /// Whether the reader comes to be held.
    pub(super) async fn holds(&self) -> bool {
        tokio::time::timeout(NEVER, self.reached.notified())
            .await
            .is_ok()
    }

    /// How many ends of `member` this follower was handed.
    fn handed(&self, member: &str) -> usize {
        self.handed
            .lock()
            .unwrap()
            .iter()
            .filter(|handed| handed.as_str() == member)
            .count()
    }

    /// Release the reader, and wait until it has followed the journal as
    /// far as a member seated under `probe` now.
    pub(super) async fn release(&self, launch: &Launch, probe: &str) {
        self.released.add_permits(64);
        journal_followed(launch, probe).await;
    }
}

/// The host seats a member private to no one under `name`: whether it did.
async fn seat_shared(launch: &Launch, name: &str) -> bool {
    let seated = launch
        .mob()
        .handle()
        .spawn_spec(meerkat_mob::SpawnMemberSpec::new(
            "worker",
            AgentIdentity::from(name),
        ))
        .await;
    if let Err(error) = &seated {
        eprintln!("ROW: no member was seated under {name}: {error:?}");
    }
    seated.is_ok()
}

/// The host seats an ephemeral member private to a person under `name`:
/// whether it did.
pub(super) async fn seat_private(launch: &Launch, name: &str) -> bool {
    let seated = launch
        .mob()
        .handle()
        .spawn_spec(private_member_spec("planner", name, false))
        .await;
    if let Err(error) = &seated {
        eprintln!("ROW: no private member was seated under {name}: {error:?}");
    }
    seated.is_ok()
}

/// The host retires `name`, and the roster stops holding it: whether both
/// came.
pub(super) async fn ends(launch: &Launch, name: &str) -> bool {
    let retired = launch.retire(name).await;
    if let Err(unsettled) = &retired {
        eprintln!("ROW: the retirement of {name} did not end: {unsettled:?}");
    }
    retired.is_ok() && launch.gone(name).await
}

/// A schedule the row writes through the launch's schedule service, aimed
/// by a member target at `name` in the launch's mob, sending `text` every
/// `every` seconds from `first_in` seconds from now: the schedule's id.
async fn schedule_for(
    launch: &Launch,
    name: &str,
    text: &str,
    every: u64,
    first_in: i64,
) -> String {
    schedule_with(
        launch,
        name,
        text,
        every,
        first_in,
        meerkat::MisfirePolicy::default(),
    )
    .await
}

/// [`schedule_for`] under the misfire policy `misfire_policy`: a fire that
/// is deferred is asked again while its misfire window is open.
async fn schedule_with(
    launch: &Launch,
    name: &str,
    text: &str,
    every: u64,
    first_in: i64,
    misfire_policy: meerkat::MisfirePolicy,
) -> String {
    let trigger: meerkat::TriggerSpec = serde_json::from_value(json!({
        "type": "interval",
        "start_at_utc": (chrono::Utc::now() + chrono::Duration::seconds(first_in)).to_rfc3339(),
        "every_seconds": every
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
                    content: ContentInput::Text(text.to_owned()),
                    render_metadata: None,
                },
            })),
            misfire_policy,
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

/// One occurrence of `schedule`, for a read of the guard.
async fn an_occurrence_of(launch: &Launch, schedule: &str) -> meerkat::OccurrenceId {
    let id = meerkat::ScheduleId::parse(schedule).expect("schedule id");
    launch
        .attached
        .service
        .list_occurrences(&id)
        .await
        .expect("list the occurrences")
        .into_iter()
        .next()
        .expect("the schedule has an occurrence")
        .occurrence_id
}

/// The launch's guard of the fires addressed to a name, composed as the
/// gateway composes it.
fn guard_of(launch: &Launch) -> crate::schedule_wiring::EndedHolderFires {
    crate::schedule_wiring::EndedHolderFires::new(
        launch.mob().private_owners(),
        crate::member_key::DefaultMob::new(launch.mob().mob_id().clone()),
    )
    .over_host_mobs(launch.runtime.mob_resolver())
}

/// What `fires` reads now for a fire of `schedule` addressed to `name` in
/// the launch's mob, on the occurrence `occurrence`: `deliver`, `kept` or
/// `ended`.
async fn reads(
    fires: &crate::schedule_wiring::EndedHolderFires,
    launch: &Launch,
    schedule: &str,
    occurrence: &meerkat::OccurrenceId,
    name: &str,
) -> &'static str {
    let id = meerkat::ScheduleId::parse(schedule).expect("schedule id");
    fires
        .read_in_tests(
            &launch.attached.service,
            &id,
            occurrence,
            &launch.mob_id,
            name,
        )
        .await
}

/// What the launch's guard of the fires addressed to a name reads now for
/// a fire of `schedule` addressed to `name` in the launch's mob: `deliver`,
/// `kept` or `ended`. It is the read the launch's schedule host makes
/// before a delivery, composed as the gateway composes it and made by the
/// row on the occurrence `occurrence`.
async fn guard_reads(
    launch: &Launch,
    schedule: &str,
    occurrence: &meerkat::OccurrenceId,
    name: &str,
) -> &'static str {
    reads(&guard_of(launch), launch, schedule, occurrence, name).await
}

/// Whether a model request made after the first `since` holds `text`.
fn text_since(launch: &Launch, since: usize, text: &str) -> bool {
    launch
        .seen
        .all()
        .into_iter()
        .skip(since)
        .any(|request| request.all_messages.contains(text))
}

/// Whether the transcript of `session` holds `text`.
async fn transcript_holds(launch: &Launch, session: &SessionId, text: &str) -> bool {
    let page = launch
        .sessions
        .read_history(
            session,
            SessionHistoryQuery {
                offset: 0,
                limit: None,
            },
        )
        .await
        .expect("read the history");
    format!("{:?}", page.messages).contains(text)
}

/// The seatings the launch's record has noted under `name` in its mobs.
fn seatings_noted(
    launch: &Launch,
    name: &str,
) -> Option<Vec<(meerkat_mob::MobId, crate::private_owners::NameSeatings)>> {
    launch
        .mob()
        .private_owners()
        .name_seatings()
        .get(name)
        .cloned()
}

/// Who the launch's record says holds `name` in the launch's mob now, as
/// the seatings it has noted read: `None` where it has noted none.
fn holder_noted(launch: &Launch, name: &str) -> Option<String> {
    let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
    seatings_noted(launch, name)?
        .iter()
        .find(|(mob, _)| mob.as_str() == launch.mob_id)
        .map(|(_, seatings)| format!("{:?}", seatings.held_at(now_ms)))
}

/// A member private to a person with a schedule of its own ends, and a
/// member private to no one is seated under its name, while the launch's
/// reader of its mob's journal is held at the end of an earlier member: the
/// record has been shown neither the retirement nor the new seating. A fire
/// of the schedule is then addressed to the name the later member holds.
/// The record reads those rows of the journal for it: the fire ends the
/// schedule as the ended member's, with the reader still held, and nothing
/// of the schedule reaches the later member.
///
/// The reader is then released and reaches the rows the record has noted
/// already. It notes nothing twice, and it still hands the ended member's
/// end to the followers.
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_private_members_schedule_is_ended_by_its_fire_before_the_reader_shows_its_end() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    let launch = boot("record-behind").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule = private_member_with_a_schedule(&launch, NAME, false).await;

    // An earlier private member ends: its end holds the reader.
    launch.expect(
        seat_private(&launch, EARLIER).await && ends(&launch, EARLIER).await,
        "an earlier private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the earlier member's end",
    );

    // The member with the schedule ends and a shared member takes its name:
    // the reader shows the record neither.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // The next fire is addressed to the later member: it ends the schedule,
    // or its prompt reaches a model request.
    let (launch_ref, schedule_ref) = (&launch, schedule.as_str());
    let settled = eventually(move || async move {
        (launch_ref.phase(schedule_ref).await == Some(SchedulePhase::Deleted)
            || launch_ref.marker_since(since))
        .then_some(())
    })
    .await
    .is_some();
    let ended_by_its_fire = launch.phase(&schedule).await == Some(SchedulePhase::Deleted);
    let holder = holder_noted(&launch, NAME);
    let noted_by_the_read = seatings_noted(&launch, NAME);
    println!(
        "ROW: with the reader held, a fire addressed to the later member settled: {settled}; \
         the schedule is {:?}; its prompt reached a model request: {}; the record says the name \
         is held by {holder:?}; the reader was handed the ended member's end {} times",
        launch.phase(&schedule).await,
        launch.marker_since(since),
        reader.handed(NAME)
    );
    launch.expect(
        ended_by_its_fire,
        format!(
            "the ended member's schedule is ended by its fire addressed to the later member, \
             before the reader has shown the record that member (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule prompt",
    );
    launch.expect(
        holder.as_deref() == Some("Shared"),
        format!(
            "the record has read the journal up to the later member for the fire (it says the \
             name is held by {holder:?})"
        ),
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
    );

    // The reader goes on over the rows the record noted for the fire.
    reader.release(&launch, "record-behind-mark").await;
    let noted_by_both = seatings_noted(&launch, NAME);
    println!(
        "ROW: once the reader has followed the journal it was handed the ended member's end {} \
         times; the seatings noted under the name are as the fire's read left them: {}",
        reader.handed(NAME),
        noted_by_the_read == noted_by_both
    );
    launch.expect(
        noted_by_the_read.is_some() && noted_by_the_read == noted_by_both,
        "a row the record noted for a fire is noted once: the reader that is shown it again \
         changes nothing of the name's seatings",
    );
    launch.expect(
        reader.handed(NAME) > 0,
        "the reader hands the ended member's end to the followers when it reaches its row, \
         though the record had noted that row before",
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
    launch.finish().await;
}

/// A member private to a person ends, and a member private to no one is
/// seated under its name and is given a schedule of its own, while the
/// launch's reader is held at the ended member's end: the record has been
/// shown the retirement and not the new seating. A fire of the later
/// member's schedule is delivered to it, with the reader still held, and
/// the schedule stays stored, also once the reader has gone on.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_members_own_schedule_is_delivered_before_the_reader_shows_its_seating() {
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for the member that holds the name now";
    let launch = boot("record-behind-own").await;
    let reader = HeldReader::at(&launch, NAME).await;
    launch.expect(
        seat_private(&launch, NAME).await && ends(&launch, NAME).await,
        "a private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the private member's end",
    );

    // A shared member takes the name and is given a schedule of its own:
    // the reader does not show the record its seating.
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    let since = launch.seen.all().len();
    let schedule = schedule_for(&launch, NAME, TEXT, 2, 0).await;

    // The schedule's fire is delivered, or ends the schedule.
    let (launch_ref, schedule_ref) = (&launch, schedule.as_str());
    let settled = eventually(move || async move {
        (text_since(launch_ref, since, TEXT)
            || launch_ref.phase(schedule_ref).await == Some(SchedulePhase::Deleted))
        .then_some(())
    })
    .await
    .is_some();
    println!(
        "ROW: with the reader held, a fire of the later member's own schedule settled: \
         {settled}; its text reached a model request: {}; the schedule is {:?}",
        text_since(&launch, since, TEXT),
        launch.phase(&schedule).await
    );
    launch.expect(
        text_since(&launch, since, TEXT),
        "the later member's own schedule is delivered to it before the reader has shown the \
         record its seating",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the later member's schedule stays stored (it is {:?})",
            launch.phase(&schedule).await
        ),
    );

    // The reader goes on: the ended member's end is handed over again.
    reader.release(&launch, "record-behind-own-mark").await;
    println!(
        "ROW: once the reader has followed the journal the later member's schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the later member's schedule is still stored once the reader has followed the \
             journal (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            transcript_holds(&launch, &session, TEXT).await,
            "the member the schedule was made for holds its text",
        );
    }
    launch.finish().await;
}

/// A member private to a person ends, and a member private to no one is
/// seated under its name and is given a schedule that comes due in no row,
/// while the launch's reader is held at the ended member's end. The reader
/// is then released and hands the ended member's end over again before it
/// has shown the record the later member's seating: the follower of that
/// end leaves the later member's schedule as it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_members_schedule_is_left_by_the_follower_of_the_ended_members_end() {
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder that comes due in no row";
    let launch = boot("record-behind-follower").await;
    let reader = HeldReader::at(&launch, NAME).await;
    launch.expect(
        seat_private(&launch, NAME).await && ends(&launch, NAME).await,
        "a private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the private member's end",
    );
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let schedule = schedule_for(&launch, NAME, TEXT, 3600, 3600).await;
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        "the later member's schedule is stored",
    );
    let handed_before = reader.handed(NAME);

    reader.release(&launch, "record-behind-follower-mark").await;
    println!(
        "ROW: the reader was handed the ended member's end {} times while held and {} times in \
         all; the later member's schedule is {:?}",
        handed_before,
        reader.handed(NAME),
        launch.phase(&schedule).await
    );
    launch.expect(
        reader.handed(NAME) > handed_before,
        "the ended member's end is handed over again once the reader goes on",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the follower of the ended member's end leaves the later member's schedule as it \
             is (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.finish().await;
}

/// A member private to no one is seated again while the launch's reader is
/// held at the end of an earlier member: the record has not been shown the
/// new seating. A fire of a schedule made for the member is delivered to
/// it, with the reader still held.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_seated_again_gets_its_fire_before_the_reader_shows_that_seating() {
    const EARLIER: &str = "earlier";
    const DESK: &str = "desk";
    const TEXT: &str = "a synthetic reminder for a member that is seated again";
    let launch = boot("record-behind-reseated").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    launch.shared("planner", DESK).await;
    journal_followed(&launch, "record-behind-reseated-mark-1").await;

    // An earlier private member ends: its end holds the reader.
    launch.expect(
        seat_private(&launch, EARLIER).await && ends(&launch, EARLIER).await,
        "an earlier private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the earlier member's end",
    );

    // The member is seated again: the reader does not show that seating.
    let respawned = launch
        .mob()
        .handle()
        .respawn(AgentIdentity::from(DESK), None)
        .await;
    launch.expect(
        respawned.is_ok(),
        format!("the member is seated again: {:?}", respawned.as_ref().err()),
    );
    let since = launch.seen.all().len();
    let schedule = schedule_for(&launch, DESK, TEXT, 2, 0).await;
    let delivered = comes("the schedule's text reaches its member", || {
        text_since(&launch, since, TEXT)
    })
    .await;
    println!(
        "ROW: with the reader held, the text of a schedule for a member that was seated again \
         reached a model request: {delivered}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        delivered,
        "a fire for a member that was seated again is delivered before the reader has shown \
         the record that seating",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the member's schedule stays stored (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    reader
        .release(&launch, "record-behind-reseated-mark-2")
        .await;
    launch.finish().await;
}

/// While the record is current, a fire is read as before. A fire for a
/// member that holds its name is delivered, also once that member was
/// seated again and the record has read that seating. A fire of a schedule
/// made for a member private to a person that has ended, addressed to a
/// later member of the name, ends the schedule.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_is_read_as_before_while_the_record_is_current() {
    const DESK: &str = "desk";
    const NAME: &str = "ledger";
    const DESK_TEXT: &str = "a synthetic reminder for a member that holds its name";
    const LEDGER_TEXT: &str = "a synthetic reminder for a member that has ended";
    let launch = boot("record-current").await;

    // A member that holds its name.
    launch.shared("planner", DESK).await;
    journal_followed(&launch, "record-current-mark-1").await;
    let since = launch.seen.all().len();
    let desks = schedule_for(&launch, DESK, DESK_TEXT, 2, 0).await;
    let desks_occurrence = an_occurrence_of(&launch, &desks).await;
    let seated_reads = guard_reads(&launch, &desks, &desks_occurrence, DESK).await;
    let delivered = comes("the schedule's text reaches its member", || {
        text_since(&launch, since, DESK_TEXT)
    })
    .await;
    println!(
        "ROW: with the record current, a fire for a member that holds its name reads \
         {seated_reads:?} and its text reached a model request: {delivered}"
    );
    launch.expect(
        seated_reads == "deliver" && delivered,
        format!(
            "a fire for a member that holds its name is delivered (it reads {seated_reads:?}, \
             delivered: {delivered})"
        ),
    );

    // The same member, seated again: the record reads that seating.
    let respawned = launch
        .mob()
        .handle()
        .respawn(AgentIdentity::from(DESK), None)
        .await;
    launch.expect(
        respawned.is_ok(),
        format!("the member is seated again: {:?}", respawned.as_ref().err()),
    );
    journal_followed(&launch, "record-current-mark-2").await;
    let since_again = launch.seen.all().len();
    let again_reads = guard_reads(&launch, &desks, &desks_occurrence, DESK).await;
    let delivered_again = comes("the schedule's text reaches its member again", || {
        text_since(&launch, since_again, DESK_TEXT)
    })
    .await;
    println!(
        "ROW: once the record has read the member's new seating its fire reads {again_reads:?} \
         and its text reached a model request: {delivered_again}"
    );
    launch.expect(
        again_reads == "deliver" && delivered_again,
        format!(
            "a fire for a member that was seated again is delivered once the record has read \
             that seating (it reads {again_reads:?}, delivered: {delivered_again})"
        ),
    );

    // A member private to a person, with a schedule that comes due in no
    // row, ends; a shared member takes its name; the record reads both.
    launch.expect(
        seat_private(&launch, NAME).await,
        "a private member is seated",
    );
    let ledgers = schedule_for(&launch, NAME, LEDGER_TEXT, 3600, 3600).await;
    let ledgers_occurrence = an_occurrence_of(&launch, &ledgers).await;
    launch.expect(ends(&launch, NAME).await, "the private member ends");
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    journal_followed(&launch, "record-current-mark-3").await;
    let ended_reads = guard_reads(&launch, &ledgers, &ledgers_occurrence, NAME).await;
    println!(
        "ROW: with the record current, a fire of the ended private member's schedule addressed \
         to the later holder reads {ended_reads:?}; the schedule is {:?}",
        launch.phase(&ledgers).await
    );
    launch.expect(
        ended_reads == "ended",
        format!("a fire of an ended private member's schedule ends it (it reads {ended_reads:?})"),
    );
    launch.expect(
        launch.deleted(&ledgers).await,
        format!(
            "the ended private member's schedule is deleted (it is {:?})",
            launch.phase(&ledgers).await
        ),
    );
    launch.expect(
        !text_since(&launch, 0, LEDGER_TEXT),
        "no model request holds the ended private member's schedule text",
    );
    launch.finish().await;
}

/// The occurrences of `schedule` the store holds now.
async fn occurrences_of(launch: &Launch, schedule: &str) -> Vec<meerkat::Occurrence> {
    let id = meerkat::ScheduleId::parse(schedule).expect("schedule id");
    launch
        .attached
        .service
        .list_occurrences(&id)
        .await
        .expect("list the occurrences")
}

/// An occurrence of `schedule` due after `after` that is dispatching, once
/// there is one ([`eventually`]): its ordinal.
async fn a_fire_dispatching(
    launch: &Launch,
    schedule: &str,
    after: chrono::DateTime<chrono::Utc>,
) -> Option<u64> {
    eventually(move || async move {
        occurrences_of(launch, schedule)
            .await
            .into_iter()
            .find(|occurrence| {
                occurrence.due_at_utc > after
                    && occurrence.phase == meerkat::OccurrencePhase::Dispatching
            })
            .map(|occurrence| occurrence.occurrence_ordinal.0)
    })
    .await
}

/// The journal of the launch's mob cannot be read when a fire is addressed
/// to a name whose holder the record has not read up to: the fire is kept,
/// its schedule stays stored and nothing of it is delivered. Once the
/// journal can be read, the kept fire is asked again and ends the schedule
/// as the ended member's, with the launch's reader still held.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_is_kept_while_the_journal_cannot_be_read_and_answered_once_it_can() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    let launch = boot("journal-unread").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule = private_member_with_a_schedule(&launch, NAME, false).await;
    let occurrence = an_occurrence_of(&launch, &schedule).await;
    launch.expect(
        seat_private(&launch, EARLIER).await && ends(&launch, EARLIER).await,
        "an earlier private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the earlier member's end",
    );

    // From here on the mob's journal cannot be read on for a name.
    let owners = launch.mob().private_owners().clone();
    owners.fail_reads_on_in_tests(u32::MAX);
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    let taken_at = chrono::Utc::now();
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );

    let read = guard_reads(&launch, &schedule, &occurrence, NAME).await;
    let dispatching = a_fire_dispatching(&launch, &schedule, taken_at).await;
    println!(
        "ROW: while the journal cannot be read, the guard reads a fire addressed to the later \
         member as {read:?}; an occurrence due since is dispatching: {dispatching:?}; the \
         schedule is {:?}; its prompt reached a model request: {}",
        launch.phase(&schedule).await,
        launch.marker_since(since)
    );
    launch.expect(
        read == "kept",
        format!("a fire is kept while the journal cannot be read (it reads {read:?})"),
    );
    launch.expect(
        dispatching.is_some(),
        "a fire that came due is kept short of a terminal phase",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the kept schedule is stored as it was (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !launch.marker_since(since),
        "nothing of the schedule is delivered while the journal cannot be read",
    );

    // The journal can be read again: the kept fire is asked again.
    owners.fail_reads_on_in_tests(0);
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "once the journal can be read the kept fire ends the ended member's schedule (it \
             is {:?})",
            launch.phase(&schedule).await
        ),
    );
    println!(
        "ROW: once the journal can be read the schedule is {:?}; its last occurrences: {:?}",
        launch.phase(&schedule).await,
        launch
            .occurrences(&schedule)
            .await
            .iter()
            .rev()
            .take(5)
            .rev()
            .collect::<Vec<_>>()
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
    );
    launch.expect(
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule prompt",
    );
    reader.release(&launch, "journal-unread-mark").await;
    launch.finish().await;
}

/// One read of a mob's journal for a fire takes a bounded number of rows.
/// Where more rows than that lie between the row up to which the launch's
/// reader has shown the record the journal and the member that holds the
/// name now, the fire is kept:
/// nothing is delivered to the later member, and the schedule is neither
/// ended nor dropped. The read goes on from where it stopped at the next
/// ask, and the fire is then answered as before: it ends the schedule as
/// the ended member's.
///
/// The row has one page of that read hold one row, seats and ends other
/// members between the two seatings under the name, and makes every ask
/// itself: the schedule comes due in no row.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_is_kept_at_the_bound_of_one_read_and_answered_once_the_read_has_gone_on() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member whose end lies many rows back";
    let launch = boot("read-bound").await;
    let reader = HeldReader::at(&launch, EARLIER).await;

    // A member private to a person, whose seating the record has noted,
    // with a schedule.
    launch.expect(
        seat_private(&launch, NAME).await,
        "a private member is seated",
    );
    journal_followed(&launch, "read-bound-mark-1").await;
    let schedule = schedule_for(&launch, NAME, TEXT, 3600, 3600).await;
    let occurrence = an_occurrence_of(&launch, &schedule).await;

    // An earlier private member ends: its end holds the reader.
    launch.expect(
        seat_private(&launch, EARLIER).await && ends(&launch, EARLIER).await,
        "an earlier private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the earlier member's end",
    );

    // The member with the schedule ends, other members are seated and end,
    // and a shared member takes the name: the reader shows the record none
    // of it.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    for between in ["between-1", "between-2", "between-3"] {
        launch.expect(
            seat_shared(&launch, between).await && ends(&launch, between).await,
            format!("another member is seated and ends ({between})"),
        );
    }
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );

    // One read takes four pages of one row from here on.
    launch
        .mob()
        .private_owners()
        .read_on_rows_a_page_in_tests(1);
    let first = guard_reads(&launch, &schedule, &occurrence, NAME).await;
    let stored_at_the_bound = launch.phase(&schedule).await;
    println!(
        "ROW: with more rows before the later member than one read takes, the first fire reads \
         {first:?}; the schedule is {stored_at_the_bound:?}; the record says the name is held by \
         {:?}",
        holder_noted(&launch, NAME)
    );
    launch.expect(
        first == "kept",
        format!("a fire is kept at the bound of one read (it reads {first:?})"),
    );
    launch.expect(
        stored_at_the_bound == Some(SchedulePhase::Active),
        format!("the kept fire's schedule is stored as it was (it is {stored_at_the_bound:?})"),
    );

    // The read goes on at each ask, from where the ask before stopped.
    let (mut answer, mut asks) = (first, 1_u32);
    while answer == "kept" && asks < 64 {
        answer = guard_reads(&launch, &schedule, &occurrence, NAME).await;
        asks += 1;
    }
    println!(
        "ROW: ask {asks} reads {answer:?}; the schedule is {:?}; the record says the name is \
         held by {:?}",
        launch.phase(&schedule).await,
        holder_noted(&launch, NAME)
    );
    launch.expect(
        answer == "ended" && asks > 1,
        format!(
            "once the read has gone on to the later member the fire ends the ended member's \
             schedule (ask {asks} reads {answer:?})"
        ),
    );
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "the ended private member's schedule is deleted (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !text_since(&launch, 0, TEXT),
        "no model request holds the ended private member's schedule text",
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
    );
    reader.release(&launch, "read-bound-mark-2").await;
    launch.finish().await;
}

/// A fire addressed to a name waits a bounded time for its mob to say which
/// member holds the name now. While the mob does not answer the fire is
/// kept: nothing is delivered and nothing is ended, and the guard's read
/// returns within its bound. Once the mob answers, the fire is read as
/// before.
///
/// The row's guard waits a quarter of a second, and its roster's answer
/// does not come until the row lets it.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_is_kept_while_its_mob_does_not_say_in_time_who_holds_the_name() {
    const NAME: &str = "desk";
    const TEXT: &str = "a synthetic reminder for a member whose mob is slow to answer";
    let launch = boot("slow-roster").await;
    launch.shared("planner", NAME).await;
    journal_followed(&launch, "slow-roster-mark").await;
    let schedule = schedule_for(&launch, NAME, TEXT, 3600, 3600).await;
    let occurrence = an_occurrence_of(&launch, &schedule).await;

    let fires = guard_of(&launch).waiting_at_most_in_tests(Duration::from_millis(250));
    let silent = fires.stall_roster_reads_in_tests();
    let asked = std::time::Instant::now();
    let while_silent = reads(&fires, &launch, &schedule, &occurrence, NAME).await;
    let waited = asked.elapsed();
    println!(
        "ROW: while the mob does not say who holds the name the fire reads {while_silent:?}, \
         after {waited:?}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        while_silent == "kept",
        format!(
            "a fire is kept while its mob does not say who holds the name (it reads \
             {while_silent:?})"
        ),
    );
    launch.expect(
        waited < Duration::from_secs(30),
        format!("the wait for the mob is bounded (the read took {waited:?})"),
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the kept fire's schedule is stored as it was (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !text_since(&launch, 0, TEXT),
        "nothing of the schedule is delivered while its fire is kept",
    );

    // The mob answers again.
    silent.store(false, std::sync::atomic::Ordering::SeqCst);
    let once_it_answers = reads(&fires, &launch, &schedule, &occurrence, NAME).await;
    println!("ROW: once the mob answers the fire reads {once_it_answers:?}");
    launch.expect(
        once_it_answers == "deliver",
        format!(
            "once its mob says who holds the name, a fire for a member that holds its name is \
             read as before (it reads {once_it_answers:?})"
        ),
    );
    launch.finish().await;
}

/// The mob of a fire does not hand over a page of its journal: the read the
/// record makes for the fire is waited for a bounded time, by the launch's
/// own schedule host, and the fire is then kept. Its occurrence stays short
/// of a terminal phase, its schedule stays stored and nothing of it is
/// delivered. The host goes on meanwhile: a fire of another schedule, for a
/// member the record is current about, is delivered. Once the journal
/// answers, the kept fire is asked again under its claim and ends the
/// schedule as the ended member's.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_is_kept_while_its_mobs_journal_does_not_answer_and_other_fires_go_on() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const DESK: &str = "desk";
    const DESK_TEXT: &str = "a synthetic reminder for a member that holds its name";
    let launch = boot("journal-silent").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    // A member that holds its name, and a member private to a person with
    // a schedule: the record has noted both seatings.
    launch.shared("planner", DESK).await;
    let schedule = private_member_with_a_schedule(&launch, NAME, false).await;
    journal_followed(&launch, "journal-silent-mark-1").await;
    launch.expect(
        seat_private(&launch, EARLIER).await && ends(&launch, EARLIER).await,
        "an earlier private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the earlier member's end",
    );

    // From here on the mob answers no page of its journal.
    let owners = launch.mob().private_owners().clone();
    owners.stall_reads_on_in_tests(true);
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    let taken_at = chrono::Utc::now();
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    // A schedule for the member that holds its name, due from now on.
    let desks = schedule_for(&launch, DESK, DESK_TEXT, 2, 0).await;

    let dispatching = a_fire_dispatching(&launch, &schedule, taken_at).await;
    let others_go_on = comes(
        "a fire of another schedule is delivered while the journal does not answer",
        || text_since(&launch, since, DESK_TEXT),
    )
    .await;
    println!(
        "ROW: while the journal answers no page, an occurrence of the ended member's schedule \
         due since is dispatching: {dispatching:?}; that schedule is {:?}; its prompt reached a \
         model request: {}; the other schedule is {:?} and its text reached a model request: \
         {others_go_on}",
        launch.phase(&schedule).await,
        launch.marker_since(since),
        launch.phase(&desks).await
    );
    launch.expect(
        dispatching.is_some(),
        "a fire whose mob's journal does not answer is kept short of a terminal phase",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the kept schedule is stored as it was (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !launch.marker_since(since),
        "nothing of the kept schedule is delivered while the journal does not answer",
    );
    launch.expect(
        others_go_on,
        "the schedule host goes on to a fire of another schedule while one fire waits for its \
         mob's journal",
    );

    // The journal answers again: the kept fire is asked again.
    owners.stall_reads_on_in_tests(false);
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "once the journal answers the kept fire ends the ended member's schedule (it is \
             {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
    );
    launch.expect(
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule prompt",
    );
    launch.expect(
        launch.phase(&desks).await == Some(SchedulePhase::Active),
        format!(
            "the other member's schedule is stored as it was (it is {:?})",
            launch.phase(&desks).await
        ),
    );
    reader.release(&launch, "journal-silent-mark-2").await;
    launch.finish().await;
}

/// A journal a unit row reads a record from: its rows in the journal's
/// order, `page` of them at a call at most, with the cursor each call was
/// asked from.
struct Rows {
    rows: Vec<crate::private_owners::MemberJournalStep>,
    page: usize,
    asked_from: std::sync::Mutex<Vec<u64>>,
}

impl Rows {
    fn of(page: usize, rows: Vec<(&str, crate::private_owners::HolderStep)>) -> Self {
        Self {
            rows: rows
                .into_iter()
                .zip(1_u64..)
                .map(
                    |((member, step), cursor)| crate::private_owners::MemberJournalStep {
                        mob_id: UNIT_MOB.to_owned(),
                        member: member.to_owned(),
                        cursor,
                        at_ms: cursor * 100,
                        step,
                    },
                )
                .collect(),
            page,
            asked_from: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// This journal's first `rows` rows only.
    fn first(&self, rows: usize) -> Self {
        Self {
            rows: self.rows.iter().take(rows).cloned().collect(),
            page: self.page,
            asked_from: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl crate::private_owners::MemberSpawnLog for Rows {
    async fn spawns_after(
        &self,
        cursor: u64,
        _limit: usize,
    ) -> Result<Option<crate::private_owners::MemberSpawnPage>, String> {
        self.asked_from.lock().unwrap().push(cursor);
        let steps: Vec<_> = self
            .rows
            .iter()
            .filter(|step| step.cursor > cursor)
            .take(self.page)
            .cloned()
            .collect();
        let next = steps.last().map(|step| step.cursor);
        Ok(next.map(|next| (steps, next)))
    }
}

/// The mob of the unit rows' journals.
const UNIT_MOB: &str = "a-mob";

/// A seating at `generation`, private to no one.
fn seated_at(generation: Option<u64>) -> crate::private_owners::HolderStep {
    crate::private_owners::HolderStep::Seated {
        owner: None,
        ephemeral: false,
        seated_as: crate::private_owners::SeatedAs::default(),
        generation: generation.map(meerkat_mob::Generation::new),
    }
}

/// A record that has read `journal` as a first read does.
async fn record_of(journal: &Rows) -> crate::private_owners::PrivateOwners {
    let owners = crate::private_owners::PrivateOwners::default();
    owners.seeded(journal).await;
    owners
}

/// How far the record has read a name's seatings, against the generation a
/// roster holds a member at. It has not read that far where the newest
/// seating it noted is of an earlier generation, a move of the member where
/// it sits counted, and where it noted no seating under the name at all:
/// the roster holds a member there, so the journal holds that member's
/// seating. It has where it noted that generation or a later one, and
/// nothing says it has not where the newest seating's row carried no
/// generation.
#[tokio::test]
async fn the_record_tells_whether_it_has_read_up_to_the_member_a_roster_holds() {
    use crate::private_owners::HolderStep;
    use meerkat_mob::Generation;

    const NAME: &str = "desk";
    let moved = |from: u64, to: u64| HolderStep::Moved {
        from: Generation::new(from),
        to: Generation::new(to),
    };
    let not_read_up_to = |steps: Vec<HolderStep>, held_now: u64| async move {
        let journal = Rows::of(512, steps.into_iter().map(|step| (NAME, step)).collect());
        record_of(&journal)
            .await
            .has_not_read_up_to(UNIT_MOB, NAME, Generation::new(held_now))
    };

    assert!(
        not_read_up_to(vec![], 1).await,
        "nothing is noted under the name a roster holds a member under: that member's \
         seating is a row the record has not read"
    );
    assert!(
        not_read_up_to(vec![HolderStep::Retired], 1).await,
        "an end alone is noted under the name: no seating is, so the member's is unread"
    );
    assert!(
        !not_read_up_to(vec![seated_at(Some(0))], 0).await,
        "the seating of the member the roster holds is noted"
    );
    assert!(
        not_read_up_to(vec![seated_at(Some(0))], 1).await,
        "the newest seating noted is older than the member the roster holds"
    );
    assert!(
        !not_read_up_to(vec![seated_at(Some(0)), seated_at(Some(1))], 1).await,
        "a later seating under the name is noted"
    );
    assert!(
        not_read_up_to(vec![seated_at(Some(0)), seated_at(Some(1))], 2).await,
        "the newest of two seatings is older than the member the roster holds"
    );
    assert!(
        !not_read_up_to(vec![seated_at(Some(0)), moved(0, 1)], 1).await,
        "a move of the member where it sits is counted"
    );
    assert!(
        not_read_up_to(vec![seated_at(Some(0)), moved(0, 1)], 2).await,
        "a moved member is still older than a later one"
    );
    assert!(
        not_read_up_to(vec![seated_at(Some(0)), moved(5, 6)], 1).await,
        "a move that does not start from the seating's generation moves nothing"
    );
    assert!(
        !not_read_up_to(vec![seated_at(None)], 7).await,
        "a seating whose row carried no generation says nothing"
    );
    assert!(
        !not_read_up_to(vec![seated_at(Some(3)), seated_at(None)], 7).await,
        "the newest seating's row carried no generation: nothing is said"
    );
}

/// A read of a journal on for a name: it starts at the newest row the
/// record has noted under the name, notes the rows of that name alone,
/// stops at the member the roster holds, takes a bounded number of pages at
/// a call and goes on from where it stopped at the next, fails as the
/// journal fails, and leaves the record as the journal has it where the
/// journal holds no seating of that member.
#[tokio::test]
async fn a_read_of_the_journal_on_for_a_name_is_bounded_and_notes_that_name_alone() {
    use crate::private_owners::{HolderStep, ReadOn};
    use meerkat_mob::Generation;

    const NAME: &str = "desk";
    const OTHER: &str = "mark";
    let held_now = Generation::new(1);

    // One page holds the whole journal: the name's rows are noted, the
    // other name's are not.
    let journal = Rows::of(
        512,
        vec![
            (NAME, seated_at(Some(0))),
            (OTHER, seated_at(Some(0))),
            (NAME, HolderStep::Retired),
            (OTHER, HolderStep::Retired),
            (NAME, seated_at(Some(1))),
            (OTHER, seated_at(Some(1))),
        ],
    );
    let owners = record_of(&journal.first(1)).await;
    assert!(owners.has_not_read_up_to(UNIT_MOB, NAME, held_now));
    assert_eq!(
        owners
            .read_on_up_to_in_tests(&journal, UNIT_MOB, NAME, held_now)
            .await,
        Ok(ReadOn::Read),
        "the journal is read up to the member the roster holds"
    );
    assert!(
        !owners.has_not_read_up_to(UNIT_MOB, NAME, held_now),
        "the record has read up to that member"
    );
    assert!(
        !owners.name_seatings().contains_key(OTHER),
        "nothing is noted of another name"
    );
    assert_eq!(
        *journal.asked_from.lock().unwrap(),
        vec![1],
        "the read starts at the newest row noted under the name, and stops at the member"
    );
    let noted = owners.name_seatings_noted();
    assert_eq!(
        owners
            .read_on_up_to_in_tests(&journal, UNIT_MOB, NAME, held_now)
            .await,
        Ok(ReadOn::Read),
        "a record that has read that far reads nothing"
    );
    assert_eq!(
        (
            journal.asked_from.lock().unwrap().len(),
            owners.name_seatings_noted()
        ),
        (1, noted),
        "no further call of the journal, and nothing noted"
    );

    // One row to a page: a call takes four pages, the next goes on.
    let long = Rows::of(
        1,
        vec![
            (NAME, seated_at(Some(0))),
            (OTHER, seated_at(Some(0))),
            (OTHER, HolderStep::Retired),
            (OTHER, seated_at(Some(1))),
            (OTHER, HolderStep::Retired),
            (OTHER, seated_at(Some(2))),
            (NAME, seated_at(Some(1))),
        ],
    );
    let owners = record_of(&long.first(1)).await;
    assert_eq!(
        owners
            .read_on_up_to_in_tests(&long, UNIT_MOB, NAME, held_now)
            .await,
        Ok(ReadOn::More),
        "more rows than one read takes: the read is not done"
    );
    assert!(owners.has_not_read_up_to(UNIT_MOB, NAME, held_now));
    assert_eq!(
        *long.asked_from.lock().unwrap(),
        vec![1, 2, 3, 4],
        "one call takes four pages"
    );
    assert_eq!(
        owners
            .read_on_up_to_in_tests(&long, UNIT_MOB, NAME, held_now)
            .await,
        Ok(ReadOn::Read),
        "the next call goes on from where the first stopped"
    );
    assert!(!owners.has_not_read_up_to(UNIT_MOB, NAME, held_now));
    assert_eq!(
        *long.asked_from.lock().unwrap(),
        vec![1, 2, 3, 4, 5, 6],
        "the second call starts at the cursor the first reached"
    );

    // A journal that fails, then answers.
    let owners = record_of(&journal.first(1)).await;
    owners.fail_reads_on_in_tests(1);
    assert!(
        owners
            .read_on_up_to_in_tests(&journal, UNIT_MOB, NAME, held_now)
            .await
            .is_err(),
        "a journal that cannot be read fails the read"
    );
    assert!(owners.has_not_read_up_to(UNIT_MOB, NAME, held_now));
    assert_eq!(
        owners
            .read_on_up_to_in_tests(&journal, UNIT_MOB, NAME, held_now)
            .await,
        Ok(ReadOn::Read),
        "the read after the failed one is the journal's own"
    );

    // A journal that holds no seating of the member the roster holds.
    let without = Rows::of(
        512,
        vec![(NAME, seated_at(Some(0))), (OTHER, seated_at(Some(0)))],
    );
    let owners = record_of(&without.first(1)).await;
    assert_eq!(
        owners
            .read_on_up_to_in_tests(&without, UNIT_MOB, NAME, held_now)
            .await,
        Ok(ReadOn::Read),
        "the journal says no more of the name"
    );
    assert!(
        owners.has_not_read_up_to(UNIT_MOB, NAME, held_now),
        "the record is left as the journal has it"
    );
    assert_eq!(
        owners
            .read_on_up_to_in_tests(&without, UNIT_MOB, NAME, held_now)
            .await,
        Ok(ReadOn::Read)
    );
    assert_eq!(
        *without.asked_from.lock().unwrap(),
        vec![1, 2, 2],
        "the next read for the name starts at the cursor the last one reached"
    );
}

/// A seating private to a person, of an ephemeral member.
fn seated_privately() -> crate::private_owners::HolderStep {
    crate::private_owners::HolderStep::Seated {
        owner: Some("console-caller:v1:aa".to_owned()),
        ephemeral: true,
        seated_as: crate::private_owners::SeatedAs::default(),
        generation: Some(meerkat_mob::Generation::new(0)),
    }
}

/// A read of a journal on for a name to the journal's end, which is what a
/// reader asks for that finds no member under the name. It notes what the
/// journal holds of the name past what the record was shown, a seating and
/// an end alike, also under a name the record has noted nothing under, and
/// nothing of another name. Every call asks the journal: nothing but a call
/// says where it ends. It takes a bounded number of pages at a call and goes
/// on from where it stopped at the next, and it fails as the journal fails.
#[tokio::test]
async fn a_read_of_the_journal_on_to_its_end_notes_a_seating_and_an_end_the_record_was_not_shown() {
    use crate::private_owners::{HolderStep, HolderThen, ReadOn};

    const NAME: &str = "desk";
    const OTHER: &str = "mark";

    // The record was shown the journal's first row alone: nothing is noted
    // under the name, whose private member was seated and has ended since.
    // Another name's private member has ended since as well.
    let journal = Rows::of(
        512,
        vec![
            (OTHER, seated_privately()),
            (NAME, seated_privately()),
            (NAME, HolderStep::Retired),
            (OTHER, HolderStep::Retired),
        ],
    );
    // A moment between the private member's seating and its end, by the
    // times the rows carry, and one after the other name's seating.
    let while_seated = 250;
    let while_the_other_was_seated = 150;
    let owners = record_of(&journal.first(1)).await;
    assert!(
        !owners.name_seatings().contains_key(NAME),
        "the record has noted nothing under the name"
    );
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, while_seated),
        HolderThen::NoEndedPrivateMember,
        "asked as it stands, the record knows no private member under the name"
    );
    assert_eq!(
        owners
            .read_on_to_the_end_in_tests(&journal, UNIT_MOB, NAME)
            .await,
        Ok(ReadOn::Read),
        "the journal is read on to its end"
    );
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, while_seated),
        HolderThen::EndedPrivateMember,
        "the seating and the end the journal holds are noted: the record says an ended \
         private member held the name then"
    );
    assert_eq!(
        owners.holder_then(UNIT_MOB, OTHER, while_the_other_was_seated),
        HolderThen::NoEndedPrivateMember,
        "nothing is noted of another name: the end of its member, which the journal holds \
         too, is not"
    );
    let noted = owners.name_seatings_noted();
    assert_eq!(
        *journal.asked_from.lock().unwrap(),
        vec![0, 4],
        "a name with nothing noted under it is read from the journal's first row here (the \
         journal names no mob, so no mark is kept for it), up to the journal's end"
    );
    assert_eq!(
        owners
            .read_on_to_the_end_in_tests(&journal, UNIT_MOB, NAME)
            .await,
        Ok(ReadOn::Read)
    );
    assert_eq!(
        (
            journal.asked_from.lock().unwrap()[2..].to_vec(),
            owners.name_seatings_noted()
        ),
        (vec![4], noted),
        "the next read asks the journal again, from where the last one ended, and notes \
         nothing where the journal gained nothing"
    );

    // The record was shown the private member's seating, and not its end.
    let owners = record_of(&journal.first(2)).await;
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, while_seated),
        HolderThen::NoEndedPrivateMember,
        "the record has not seen the private member end"
    );
    assert_eq!(
        owners
            .read_on_to_the_end_in_tests(&journal, UNIT_MOB, NAME)
            .await,
        Ok(ReadOn::Read)
    );
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, while_seated),
        HolderThen::EndedPrivateMember,
        "the end the journal holds is noted"
    );
    assert_eq!(
        *journal.asked_from.lock().unwrap().last().unwrap(),
        4,
        "the read ended where the journal ends"
    );

    // One row to a page: a call takes four pages, the next goes on.
    let long = Rows::of(
        1,
        vec![
            (NAME, seated_privately()),
            (OTHER, seated_at(Some(0))),
            (OTHER, HolderStep::Retired),
            (OTHER, seated_at(Some(1))),
            (OTHER, HolderStep::Retired),
            (NAME, HolderStep::Retired),
        ],
    );
    // By the times those rows carry: after the seating, before the end.
    let while_seated = 150;
    let owners = record_of(&long.first(1)).await;
    assert_eq!(
        owners
            .read_on_to_the_end_in_tests(&long, UNIT_MOB, NAME)
            .await,
        Ok(ReadOn::More),
        "more rows before the journal's end than one read takes: the read is not done"
    );
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, while_seated),
        HolderThen::NoEndedPrivateMember,
        "the end lies past the pages the first call took"
    );
    assert_eq!(*long.asked_from.lock().unwrap(), vec![1, 2, 3, 4]);
    assert_eq!(
        owners
            .read_on_to_the_end_in_tests(&long, UNIT_MOB, NAME)
            .await,
        Ok(ReadOn::Read),
        "the next call goes on from where the first stopped, to the journal's end"
    );
    assert_eq!(*long.asked_from.lock().unwrap(), vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, while_seated),
        HolderThen::EndedPrivateMember
    );

    // A journal that fails, then answers.
    let owners = record_of(&journal.first(2)).await;
    owners.fail_reads_on_in_tests(1);
    assert!(
        owners
            .read_on_to_the_end_in_tests(&journal, UNIT_MOB, NAME)
            .await
            .is_err(),
        "a journal that cannot be read fails the read"
    );
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, 250),
        HolderThen::NoEndedPrivateMember,
        "nothing is noted by the read that failed"
    );
    assert_eq!(
        owners
            .read_on_to_the_end_in_tests(&journal, UNIT_MOB, NAME)
            .await,
        Ok(ReadOn::Read),
        "the read after the failed one is the journal's own"
    );
    assert_eq!(
        owners.holder_then(UNIT_MOB, NAME, 250),
        HolderThen::EndedPrivateMember
    );
}

/// The rows on what a fire addressed to a name reaches once the guard has
/// read it and let it through, on this rig.
#[path = "console_private_member_schedule_let_through_tests.rs"]
mod let_through;
