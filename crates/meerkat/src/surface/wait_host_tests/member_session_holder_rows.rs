//! The holder of an item that is named by a session owner key, where the
//! session host's own record of that session says it is a mob member's.
//!
//! Such a holder is woken as that member is, and not as a session. The
//! session host is asked whose member's session the holder's is, by the
//! recovery a schedule's session target already has, and where its record
//! names a member the wake goes the way of a holder named by its member
//! owner key: it is delivered only in the realm of that member's own mob, by
//! the mob's host, inside a fired occurrence, to the member's current
//! session. The mob's host is asked first which member it wakes as a holder
//! under the member's id; where it wakes none, nobody is woken, the wait is
//! told and the wake ends as undeliverable once the wait's deadline plus the
//! fixed age has passed. The session host is asked to deliver nothing to the
//! session the claim names.
//!
//! A session whose record names no member is woken as a session, as before,
//! and so is a waiter that is a member's session: the rule is the holder's
//! alone. While the record cannot be read the wake stays owed and is asked
//! for again, and no session is woken in the member's place.
//!
//! The wake is a member's in what it says and in who judges it. What it says
//! is judged for the key the claim wrote, as for every wake, and once more
//! for the member under its member owner key. A host's schedule mandate gate
//! judges it as a member's wake, before the mob's host is asked anything.

use super::plain_named_holder_rows::{
    a_wait_that_timed_out_on_an_item_held_by, an_occurrence_of_the_one_carrier, fixture_in,
    fixture_over_in, holders_key, holders_wake, may_end_at, member_key, realm_of, stored_in,
    the_wait_as_the_waiter_reads_it,
};
use super::*;

/// A member of the mob `mob`, seated in a session of its own: the mob's host
/// holds it under `member` in that session, and the session host's record of
/// the session says whose it is. Answers the session.
fn a_members_session(fx: &Fixture, mob: &str, member: &str) -> SessionId {
    let session = SessionId::new();
    fx.mobs.enroll(mob, member, &session);
    fx.sessions.record_as_a_members(&session, mob, member);
    session
}

/// How many wakes the session host delivered to `session`.
fn woken_as_a_session(fx: &Fixture, session: &SessionId) -> usize {
    fx.sessions
        .delivered()
        .iter()
        .filter(|wake| wake.session_id == *session)
        .count()
}

/// A holder that is a member's session is woken as that member. A claim
/// names the session of the member `scout` of the mob `crew` as its owner,
/// in the realm of that mob, and another session waits on the item. When the
/// wait's deadline passes the holder is woken once, by its mob's host, with
/// the words and the facts of a holder's wake, and the session host is asked
/// to deliver to the waiter alone. A further pass delivers nothing.
#[tokio::test]
async fn a_holder_that_is_a_members_session_is_woken_as_that_member_in_the_realm_of_its_mob() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = a_members_session(&fx, "crew", "scout");
    let (waiter, wait_id, fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, session_owner(&scout))
            .await;

    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered,
        "the holder's wake is recorded as delivered"
    );
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the holder is woken once, by its mob's host: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert!(
        delivered[0].prompt.starts_with("A wait on work item ")
            && delivered[0]
                .prompt
                .contains(", which was held under your name then, ended: "),
        "the words of a holder's wake: {:?}",
        delivered[0].prompt
    );
    let facts = member_wake_facts(&delivered[0]);
    assert_eq!(facts["recipient"], json!("owner"), "{facts}");
    assert_eq!(facts["reason"], json!("deadline_passed"), "{facts}");
    assert_eq!(facts["realm_id"], json!(realm), "{facts}");

    let woken = fx.sessions.delivered();
    assert_eq!(
        woken.len(),
        1,
        "the session host delivers to the waiter alone: {woken:?}"
    );
    assert_eq!(woken[0].session_id, waiter);
    assert!(
        fx.sessions.member_asked_of(&scout) >= 1,
        "the session host is asked whose member's session the holder's is"
    );

    let again = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert!(
        again.delivered.is_empty() && again.still_owed.is_empty(),
        "nothing is owed any more: {again:?}"
    );
    assert_eq!(fx.mobs.delivered().len(), 1, "never a second wake");
    assert_eq!(woken_as_a_session(&fx, &scout), 0, "never as a session");
}

/// The member is woken, not the session the claim names. The member `scout`
/// held an item under the key of an earlier session of its own and has since
/// moved to another: the session host's record of the earlier session still
/// says whose it was, and the mob's host holds the member in its current
/// session. The wake reaches the current session through the mob's host, and
/// the session host is asked to deliver nothing to the earlier one.
#[tokio::test]
async fn a_member_that_moved_to_a_later_session_is_woken_at_its_current_session() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let earlier = SessionId::new();
    let current = SessionId::new();
    fx.sessions.record_as_a_members(&earlier, "crew", "scout");
    fx.mobs.enroll("crew", "scout", &current);
    let (waiter, wait_id, _fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, session_owner(&earlier))
            .await;

    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the member is woken once, by its mob's host: {delivered:?}"
    );
    assert_eq!(
        delivered[0].session_id, current,
        "at the member's current session"
    );
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
    let woken = fx.sessions.delivered();
    assert!(
        woken.iter().all(|wake| wake.session_id == waiter),
        "the session host delivers nothing to the session the claim names: {woken:?}"
    );
}

/// How the claim of a row that compares the two names its holder.
#[derive(Clone, Copy, Debug)]
enum HeldUnder {
    /// The session owner key of a session whose record says it is the
    /// member's.
    ItsSession,
    /// The member's member owner key.
    ItsMemberKey,
}

/// What can be read of a holder's wake that this host delivers to nobody:
/// by the wait's waiter, in a host's passes, and by what the hosts were
/// asked.
#[derive(Debug, PartialEq, Eq)]
struct NotWoken {
    /// The reason and the words the last pass before the time the wake may
    /// end at leaves it owed with; `None` where that pass left no wake owed
    /// under the holder's key.
    left_owed: Option<(WorkWaitWakeOwedReason, String)>,
    /// The holder's wake as the wait's waiter reads it then.
    read_before_the_age: Value,
    /// The wake ended as undeliverable in the pass at that time, and under
    /// no other name.
    ended_as_undeliverable: bool,
    /// The holder's wake as the wait's waiter reads it after that pass.
    read_after_the_age: Value,
    /// What the mob host was asked, in order.
    asked: Vec<&'static str>,
    /// How many deliveries were asked of the mob host.
    deliveries_asked: usize,
    /// How many members were woken.
    members_woken: usize,
    /// How many wakes the session host delivered to the member's session.
    woken_as_a_session: usize,
}

/// A session waits, an hour ahead, on an item the member `scout` of the mob
/// `crew` holds, named as `held_under` says, in `realm`, and the host stops.
/// The mob's host holds the member and answers which member a holder's key
/// names; in the realm of the member's own mob it answers for this member
/// that it wakes no member as a holder. A pass four seconds before the time
/// the wake may end at times the wait out; where it arms a carrier, an
/// occurrence of that carrier delivers what is owed then and again at the
/// time the wake may end at, and where it arms none a pass outside any
/// occurrence follows at that time.
async fn a_holder_this_host_wakes_nobody_for(realm: &str, held_under: HeldUnder) -> NotWoken {
    let fx = fixture_in(realm);
    fx.mobs.enroll("crew", "ranger", &SessionId::new());
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    let scout = a_members_session(&fx, "crew", "scout");
    if realm == realm_of("crew") {
        fx.mobs.wake_no_holder_under("crew", "scout");
    }
    let holder = match held_under {
        HeldUnder::ItsSession => session_owner(&scout),
        HeldUnder::ItsMemberKey => member_key("crew", "scout"),
    };
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", holder)
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let ends_at = may_end_at(&stored_in(&fx, realm, &wait_id).await);
    let owner_wake_as_read = |row: Value| row["owner_wake"].clone();

    let early = ends_at - chrono::Duration::seconds(4);
    clock.set(early);
    let timed_out = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let own = match fx.carriers().await.len() {
        0 => None,
        _ => Some(an_occurrence_of_the_one_carrier(&fx).await),
    };
    let before = match &own {
        Some(own) => adapter
            .deliver_owed_workgraph_wakes_within(own)
            .await
            .expect("the adapter serves waits"),
        None => timed_out,
    };
    let left_owed = before
        .still_owed
        .iter()
        .find(|owed| owed.wake_key == key)
        .map(|owed| (owed.reason, owed.detail.clone()));
    let read_before_the_age =
        owner_wake_as_read(the_wait_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await);

    clock.set(ends_at);
    let at_the_age = match &own {
        Some(own) => adapter
            .deliver_owed_workgraph_wakes_within(own)
            .await
            .expect("the adapter serves waits"),
        None => adapter
            .deliver_owed_workgraph_wakes()
            .await
            .expect("the adapter serves waits"),
    };
    NotWoken {
        left_owed,
        read_before_the_age,
        ended_as_undeliverable: at_the_age.ended_undeliverable == vec![key]
            && at_the_age.ended_owner_not_found.is_empty()
            && at_the_age.delivered.is_empty()
            && at_the_age.still_owed.is_empty(),
        read_after_the_age: owner_wake_as_read(
            the_wait_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await,
        ),
        asked: fx.mobs.asked(),
        deliveries_asked: fx.mobs.attempts().len(),
        members_woken: fx.mobs.delivered().len(),
        woken_as_a_session: woken_as_a_session(&fx, &scout),
    }
}

/// A holder that is a member's session is woken only in the realm of that
/// member's own mob. In the realm of another mob, and in a realm that is no
/// mob's, this host delivers its wake to nobody: no mob host is asked, the
/// session host is asked for no delivery, the wait is told, the wake stays
/// owed until the wait's deadline plus the fixed age and then ends as
/// undeliverable, and the waiter reads that. The mob holds the member all
/// the while. The waiter reads of it what it reads of the same member named
/// by its member owner key.
#[tokio::test]
async fn a_holder_that_is_a_members_session_is_not_woken_outside_the_realm_of_its_mob() {
    for realm in [realm_of("patrol"), REALM.to_string()] {
        let found = a_holder_this_host_wakes_nobody_for(&realm, HeldUnder::ItsSession).await;
        let (reason, words) = found
            .left_owed
            .clone()
            .unwrap_or_else(|| panic!("in realm {realm}, the wake is left owed: {found:?}"));
        assert_eq!(
            reason,
            WorkWaitWakeOwedReason::NoMemberWokenHere,
            "in realm {realm}, before the age the wake is left owed as one this host delivers \
             to nobody: {found:?}"
        );
        assert!(
            !words.contains("crew") && !words.contains("scout"),
            "in realm {realm}, the words name neither the mob nor the member: {words}"
        );
        assert_eq!(
            found.read_before_the_age,
            json!("owed"),
            "in realm {realm}: {found:?}"
        );
        assert!(
            found.ended_as_undeliverable,
            "in realm {realm}, the wake ends as undeliverable at the age: {found:?}"
        );
        assert_eq!(
            found.read_after_the_age,
            json!("undeliverable"),
            "in realm {realm}, the waiter reads that the holder was not woken: {found:?}"
        );
        assert!(
            found.asked.is_empty() && found.deliveries_asked == 0 && found.members_woken == 0,
            "in realm {realm}, no mob host is asked and no member is woken: {found:?}"
        );
        assert_eq!(
            found.woken_as_a_session, 0,
            "in realm {realm}, the session the claim names is not woken either: {found:?}"
        );

        let by_its_key = a_holder_this_host_wakes_nobody_for(&realm, HeldUnder::ItsMemberKey).await;
        assert_eq!(
            (
                &found.read_before_the_age,
                found.ended_as_undeliverable,
                &found.read_after_the_age,
                &found.asked,
                found.deliveries_asked,
                found.members_woken,
            ),
            (
                &by_its_key.read_before_the_age,
                by_its_key.ended_as_undeliverable,
                &by_its_key.read_after_the_age,
                &by_its_key.asked,
                by_its_key.deliveries_asked,
                by_its_key.members_woken,
            ),
            "in realm {realm}, a member's session reads as the member's key does"
        );
    }
}

/// In the realm of its own mob, a holder that is a member's session is asked
/// for as a holder named by its member owner key is: the mob's host says
/// whether it wakes a member as a holder under the member's id, and where it
/// wakes none nobody is woken. The mob host is asked for no delivery though
/// the mob holds the member, the session host is asked to deliver nothing to
/// the member's session, the wait is told, the wake stays owed until the
/// wait's deadline plus the fixed age and then ends as undeliverable, and the
/// waiter reads that. Everything that can be read of it is what is read of
/// the same member named by its member owner key, the words included, and
/// the words name neither the mob nor the member.
#[tokio::test]
async fn a_holder_that_is_a_members_session_is_not_woken_where_its_mob_host_wakes_no_holder_under_it()
 {
    let realm = realm_of("crew");
    let found = a_holder_this_host_wakes_nobody_for(&realm, HeldUnder::ItsSession).await;
    let (reason, words) = found
        .left_owed
        .clone()
        .unwrap_or_else(|| panic!("the wake is left owed: {found:?}"));
    assert_eq!(
        reason,
        WorkWaitWakeOwedReason::NoMemberWokenHere,
        "before the age the wake is left owed as one this host wakes no member for: {found:?}"
    );
    assert!(
        !words.contains("crew") && !words.contains("scout"),
        "the words name neither the mob nor the member: {words}"
    );
    assert_eq!(found.read_before_the_age, json!("owed"), "{found:?}");
    assert!(
        found.ended_as_undeliverable,
        "the wake ends as undeliverable at the age: {found:?}"
    );
    assert_eq!(
        found.read_after_the_age,
        json!("undeliverable"),
        "the waiter reads that the holder was not woken: {found:?}"
    );
    assert_eq!(
        found.asked,
        [ASKED_KEYING, ASKED_KEYING],
        "each occurrence asks which member the mob's host wakes as a holder, and nothing \
         else: {found:?}"
    );
    assert_eq!(
        (
            found.deliveries_asked,
            found.members_woken,
            found.woken_as_a_session
        ),
        (0, 0, 0),
        "no delivery is asked, no member is woken and no session is: {found:?}"
    );

    let by_its_key = a_holder_this_host_wakes_nobody_for(&realm, HeldUnder::ItsMemberKey).await;
    assert_eq!(
        found, by_its_key,
        "a member's session reads as the member's key does"
    );
}

/// While the session host cannot read the record of the holder's session,
/// the wake stays owed to be asked for again and nobody is woken: not the
/// session the claim names, and no member. Once the record can be read and
/// names the member, the wake is delivered to that member by its mob's host,
/// inside an occurrence of the wait's carrier.
#[tokio::test]
async fn a_holder_whose_sessions_record_cannot_be_read_now_stays_owed_and_is_then_woken_as_its_member()
 {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let scout = a_members_session(&fx, "crew", "scout");
    fx.sessions
        .record_unread
        .lock()
        .expect("sessions whose record cannot be read")
        .push(scout.clone());
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", session_owner(&scout))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let late = stored_in(&fx, &realm, &wait_id).await.deadline_at + chrono::Duration::seconds(2);

    clock.set(late);
    let unread = adapter
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    let owed: Vec<_> = unread
        .still_owed
        .iter()
        .filter(|owed| owed.wake_key == key)
        .map(|owed| owed.reason)
        .collect();
    assert_eq!(
        owed,
        [WorkWaitWakeOwedReason::NotWakeableNow],
        "while the record cannot be read the wake stays owed, to be asked for again: {unread:?}"
    );
    assert!(
        !unread.delivered.contains(&key) && unread.ended_undeliverable.is_empty(),
        "nothing is delivered and nothing ends: {unread:?}"
    );
    assert_eq!(
        (woken_as_a_session(&fx, &scout), fx.mobs.delivered().len()),
        (0, 0),
        "nobody is woken while the record cannot be read"
    );

    fx.sessions
        .record_unread
        .lock()
        .expect("sessions whose record cannot be read")
        .clear();
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        armed.carriers_armed.len(),
        1,
        "the member's wake waits for the wait's carrier: {armed:?}"
    );
    let own = an_occurrence_of_the_one_carrier(&fx).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&own)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.delivered, vec![key.clone()], "{pass:?}");
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the member is woken once: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, key);
    assert_eq!(
        woken_as_a_session(&fx, &scout),
        0,
        "the session host delivered nothing to the member's session"
    );
}

/// What the session host states of the session itself stands while its
/// record cannot be read for a member. A holder's session that has ended
/// ends its wake as undeliverable at once, as before: nothing is asked for
/// again, and nobody is woken.
#[tokio::test]
async fn a_holder_whose_session_has_ended_ends_its_wake_though_its_record_cannot_be_read() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let holder = SessionId::new();
    for sessions in [&fx.sessions.record_unread, &fx.sessions.ended] {
        sessions
            .lock()
            .expect("sessions the row sets apart")
            .push(holder.clone());
    }
    let (waiter, wait_id, _fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, session_owner(&holder))
            .await;

    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Undeliverable,
        "the wake of a holder whose session has ended is undeliverable"
    );
    let woken = fx.sessions.delivered();
    assert!(
        woken.iter().all(|wake| wake.session_id == waiter),
        "only the waiter is woken: {woken:?}"
    );
    assert!(
        fx.mobs.asked().is_empty() && fx.mobs.delivered().is_empty(),
        "no mob host is asked and no member is woken"
    );
}

/// A session whose record names no member is asked for and woken as a
/// session, as before: the session host says nothing of a member, and no mob
/// host is asked.
#[tokio::test]
async fn a_holder_that_is_a_session_no_member_has_is_asked_for_and_woken_as_a_session() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    let holder = SessionId::new();
    let (_waiter, wait_id, _fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, session_owner(&holder))
            .await;

    assert_eq!(
        woken_as_a_session(&fx, &holder),
        1,
        "the holder is woken once, as a session"
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
    assert!(
        fx.sessions.member_asked_of(&holder) >= 1,
        "the session host is asked whose member's session the holder's is"
    );
    assert!(
        fx.mobs.asked().is_empty() && fx.mobs.delivered().is_empty(),
        "no mob host is asked and no member is woken"
    );
}

/// The rule is the holder's alone. A session whose record says it is a
/// member's opens a wait as a session, and the item closes: the waiter is
/// woken as a session, by the session host, and the session host is not
/// asked whose member's session it is.
#[tokio::test]
async fn a_waiter_that_is_a_members_session_is_woken_as_a_session() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let scout = a_members_session(&fx, "crew", "scout");
    let item = fx.open_item("report the member's session waits for").await;
    let receipt = open_wait(&fx.tools_of_session(&scout), &item, soon(60_000)).await;
    let wait_id = wait_id_of(&receipt);
    fx.close(&item).await;
    until("the waiter is woken", || {
        !fx.sessions.delivered().is_empty()
    })
    .await;
    host.shutdown().await;

    let woken = fx.sessions.delivered();
    assert_eq!(woken.len(), 1, "the waiter is woken once: {woken:?}");
    assert_eq!(woken[0].session_id, scout, "as a session");
    assert_eq!(woken[0].key, format!("workgraph-wait:{wait_id}:waiter"));
    assert_eq!(
        fx.sessions.member_asked_of(&scout),
        0,
        "a waiter's session is not asked for as a holder's is"
    );
    assert!(
        fx.mobs.asked().is_empty() && fx.mobs.delivered().is_empty(),
        "no mob host is asked and no member is woken"
    );
}

/// The record decides who is woken, and nothing of what the wake says. What a
/// wake says is judged by the audiences the host gives the key the claim
/// wrote, as for every wake, and for the member a holder's session is once
/// more by those the host gives that member under its member owner key, as
/// the member's own tool calls are bound: the member is told what both are
/// given. Whether anything is said is the member's own standing, because
/// the member is the party that is told.
///
/// Three members each hold an item under the key of their session, and each
/// item is then made confidential to an audience. The host gives that
/// audience to the session key of the first and not to the member, to the
/// second member and not to the key of its session, and to the third member
/// and the key of its session. The first member is not given the item and
/// is told nothing of it: its mob host is handed no delivery for it, and
/// the pass leaves its wake owed for the reason that the holder is not
/// given the item, in words that name neither the item nor the holder. The
/// second member is given the item and the key of its session is not: it is
/// woken once and told that a wait on the item ended and nothing more, with
/// no cause in the words, the reason `item_not_readable` and no time of the
/// wait's end in the facts. The third is woken once and told the cause. No
/// session of the three is woken as a session.
#[tokio::test]
async fn the_wake_of_a_holder_that_is_a_members_session_says_what_its_key_and_the_member_are_both_given()
 {
    use meerkat_workgraph::{
        WorkAudience, WorkGraphAudienceGrant, WorkGraphAudienceMembership, WorkGraphError,
        WorkItemId,
    };

    /// The host's membership source: the owner keys it gives the audience.
    struct GivenTheAudience {
        audience: WorkAudience,
        to: Vec<WorkOwnerKey>,
    }

    #[async_trait]
    impl WorkGraphAudienceMembership for GivenTheAudience {
        async fn grant_for(
            &self,
            caller: &WorkOwnerKey,
        ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
            Ok(if self.to.contains(caller) {
                WorkGraphAudienceGrant::member_of([self.audience.clone()])
            } else {
                WorkGraphAudienceGrant::outside_every_audience()
            })
        }
    }

    let realm = realm_of("crew");
    let store = MemoryWorkGraphStore::new();
    store
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    let fx = fixture_over_in(Arc::new(store), &realm);
    let finance = WorkAudience::new("finance").expect("an audience name");
    let scout = a_members_session(&fx, "crew", "scout");
    let guide = a_members_session(&fx, "crew", "guide");
    let clerk = a_members_session(&fx, "crew", "clerk");
    let key_of = |session: &SessionId| {
        WorkOwnerKey::session(session.to_string()).expect("a session owner key")
    };
    let member = |name: &str| WorkOwnerKey::mob_agent("crew", name).expect("a member owner key");
    let judging = fx
        .wg
        .clone()
        .with_audience_membership(Arc::new(GivenTheAudience {
            audience: finance.clone(),
            to: vec![
                key_of(&scout),
                member("guide"),
                key_of(&clerk),
                member("clerk"),
            ],
        }));
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = fx.mobs.clone();
    let adapter = Arc::new(
        SharedScheduleTargetAdapter::new(fx.schedules.clone(), session_host, mob_host)
            .with_workgraph_waits_judged_by(&judging),
    );
    let writer = fx
        .wg
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance.clone()]));

    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    // The mob takes no delivery until the pass below: each holder's wake is
    // delivered, or left owed, by that pass and by nothing before it.
    fx.mobs.unavailable.store(true, Ordering::SeqCst);
    let mut held = Vec::new();
    for (name, session) in [("scout", &scout), ("guide", &guide), ("clerk", &clerk)] {
        let item = fx
            .item_claimed_by(
                &format!("report {name} runs late on"),
                session_owner(session),
            )
            .await;
        let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(1500)).await;
        // The item becomes confidential after the wait is open and before
        // its deadline: the wait's wakes are judged as the item stands then.
        let id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("an item id");
        let current = writer.get(None, None, id).await.expect("read the item");
        writer
            .set_audience(
                None,
                None,
                current.id.clone(),
                current.revision,
                Some(finance.clone()),
            )
            .await
            .expect("the item, moved into the audience");
        held.push((name, session.clone(), current.id, receipt));
    }
    // The timer of the wait opened last runs once every deadline has
    // passed. The pass made by hand below runs inside its occurrence.
    let (_, _, _, last) = &held[2];
    let fired = fx.completed_occurrence_of(&timer_of(last)).await;
    host.shutdown().await;
    for (name, _, _, receipt) in &held {
        let wait = stored_in(&fx, &realm, &wait_id_of(receipt)).await;
        assert!(
            matches!(wait.status, WorkWaitStatus::TimedOut { owner: Some(_), .. }),
            "the wait on the item the session of {name} holds timed out: {:?}",
            wait.status
        );
    }
    assert!(
        fx.mobs.delivered().is_empty(),
        "the mob took no delivery before the pass: {:?}",
        fx.mobs.delivered()
    );
    fx.mobs.unavailable.store(false, Ordering::SeqCst);
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");

    // The two holders whose member is given the item are woken once each,
    // and each is told what the key of its session and the member are both
    // given.
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        2,
        "the two holders whose member is given the item are woken, once each: {delivered:?}; \
         the pass: {pass:?}"
    );
    let mut told = Vec::new();
    for (name, session, item_id, receipt) in &held[1..] {
        let wake = delivered
            .iter()
            .find(|delivery| delivery.session_id == *session)
            .unwrap_or_else(|| panic!("the member {name} is woken: {delivered:?}"));
        let facts = member_wake_facts(wake);
        let (words, _facts_line) = wake
            .prompt
            .rsplit_once('\n')
            .expect("words, then the facts line");
        let only_that_it_ended = words == format!("A wait on work item {item_id} ended.");
        let the_cause = words.contains(", ended: its deadline passed and the item ");
        told.push((
            *name,
            only_that_it_ended,
            the_cause,
            facts["reason"].clone(),
            facts.get("ended_at").is_some(),
        ));
        assert_eq!(
            holders_wake(&fx, &realm, &wait_id_of(receipt)).await,
            WorkWaitWakeState::Delivered,
            "the wake of the holder that is the session of {name} is recorded as delivered"
        );
    }
    assert_eq!(
        told,
        [
            ("guide", true, false, json!("item_not_readable"), false),
            ("clerk", false, true, json!("deadline_passed"), true),
        ],
        "per holder: told only that the wait ended, told the cause, the reason and whether the \
         facts hold the time the wait ended at; the host gives the audience to the second member \
         and not to the key of its session, and to the third member and the key of its session"
    );

    // The first holder: the key of its session is given the item, and the
    // member that session is, is not. The member is told nothing.
    let (name, session, item_id, receipt) = &held[0];
    let wait_id = wait_id_of(receipt);
    let owed = owed_under(&pass, &holders_key(&wait_id));
    assert_eq!(
        owed.reason,
        WorkWaitWakeOwedReason::HolderNotGivenItem,
        "the wake of the holder that is the session of {name}: {owed:?}"
    );
    assert!(
        !owed.detail.contains(&item_id.to_string())
            && !owed.detail.contains(name)
            && !owed.detail.contains(&session.to_string()),
        "the words of the pass name neither the item nor the holder: {owed:?}"
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed,
        "the wake of the holder that is the session of {name} stays owed until it ends at its age"
    );
    for (name, session, _, _) in &held {
        assert_eq!(
            woken_as_a_session(&fx, session),
            0,
            "the session of {name} is not woken as a session"
        );
    }
}

// ---- What the hosts are handed for a holder that is a member's session ----

/// What a pass left behind for the holder of an item a session waits on,
/// where the claim names the holder by the key of a session that is a
/// member's.
struct HandedForAMembersSession {
    fx: Fixture,
    /// The session the claim names: the one `scout` of the mob `crew` is in.
    session: SessionId,
    item_id: String,
    wait_id: String,
    /// What the mob host was handed to deliver.
    handed: Vec<MemberDelivery>,
    /// What the mob host was asked before the pass made by hand, in order.
    asked_before_the_pass: Vec<&'static str>,
    /// What the mob host was asked in that pass, in order.
    asked_in_the_pass: Vec<&'static str>,
    pass: WorkWaitDeliveryPass,
}

/// What the hosts are handed for the holder of an item a session waits on,
/// once the wait's deadline has passed, where the claim names the holder by
/// the key of a session that is a member's. `scout` of the mob `crew` is in
/// a session of its own, which the claim names, on a store the host opted
/// into named audiences and with no membership source, so neither the key
/// of that session nor the member belongs to an audience. With
/// `confidential`, the item is made confidential to an audience after the
/// wait is open. The mob takes no delivery until the wait has timed out and
/// the host has stopped; one pass made by hand inside the timer's fired
/// occurrence then delivers what the wait owes. The mob host is one that
/// answers which member it wakes as a holder, so every question it is asked
/// is recorded, that one included.
async fn handed_for_a_holder_that_is_a_members_session(
    confidential: bool,
) -> HandedForAMembersSession {
    use meerkat_workgraph::{WorkAudience, WorkGraphAudienceGrant, WorkItemId};

    let realm = realm_of("crew");
    let store = MemoryWorkGraphStore::new();
    store
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    let fx = fixture_over_in(Arc::new(store), &realm);
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = a_members_session(&fx, "crew", "scout");
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    // The mob takes no delivery yet: the holder's wake is delivered by the
    // pass below and by nothing before it.
    fx.mobs.unavailable.store(true, Ordering::SeqCst);
    let item = fx
        .item_claimed_by("figures its holder runs late on", session_owner(&session))
        .await;
    let waiter = SessionId::new();
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    let id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("an item id");
    if confidential {
        // The item becomes confidential after the wait is open: a wake is
        // judged as the item stands when it is delivered.
        let finance = WorkAudience::new("finance").expect("an audience name");
        let writer = fx
            .wg
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance.clone()]));
        let current = writer
            .get(None, None, id.clone())
            .await
            .expect("read the item");
        writer
            .set_audience(None, None, current.id, current.revision, Some(finance))
            .await
            .expect("the item, moved into the audience");
    }
    let fired = fx.completed_occurrence_of(&timer_of(&receipt)).await;
    host.shutdown().await;
    let wait = stored_in(&fx, &realm, &wait_id).await;
    assert!(
        matches!(wait.status, WorkWaitStatus::TimedOut { owner: Some(_), .. }),
        "the wait timed out while its item was held: {:?}",
        wait.status
    );
    assert!(
        fx.mobs.delivered().is_empty(),
        "the mob took no delivery before the pass: {:?}",
        fx.mobs.delivered()
    );

    fx.mobs.unavailable.store(false, Ordering::SeqCst);
    let asked_before_the_pass = fx.mobs.asked();
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    let handed = fx.mobs.delivered();
    let asked_in_the_pass = fx.mobs.asked()[asked_before_the_pass.len()..].to_vec();
    HandedForAMembersSession {
        fx,
        session,
        item_id: id.to_string(),
        wait_id,
        handed,
        asked_before_the_pass,
        asked_in_the_pass,
        pass,
    }
}

/// What the host hands a mob's host for a holder that is a member's session
/// holds nothing of an item that member is not given.
///
/// The claim names a session, the session host's record says the session is
/// a member's, and the wake goes to that member through its mob's host. The
/// member is the party that is told, so the member is the one judged: where
/// it is not given the item, its mob host is handed no delivery at all, as
/// for a member named by its member owner key or by its name, and the
/// session the claim names is not woken in its place. The member is judged
/// before its mob host is asked anything: the session host's record named
/// it, so the mob host is asked nothing for a member that is told nothing,
/// not even which member it wakes as a holder.
///
/// The row lists what of the item the handed content holds and expects
/// nothing.
#[tokio::test]
async fn nothing_of_an_item_is_handed_to_the_mob_host_of_a_holders_session_whose_member_is_not_given_it()
 {
    let HandedForAMembersSession {
        fx,
        session,
        item_id,
        handed,
        asked_before_the_pass,
        asked_in_the_pass,
        pass,
        ..
    } = handed_for_a_holder_that_is_a_members_session(true).await;

    let mut held = Vec::new();
    for delivery in &handed {
        let words: Vec<&str> = delivery
            .prompt
            .lines()
            .filter(|line| !line.starts_with("Work wait wake: "))
            .collect();
        if words.iter().any(|line| line.contains(&item_id)) {
            held.push(format!("its words name the item: {words:?}"));
        }
        let facts = delivery
            .prompt
            .lines()
            .find_map(|line| line.strip_prefix("Work wait wake: "));
        if let Some(facts) = facts {
            let facts: Value = serde_json::from_str(facts).expect("the facts are one JSON object");
            for member in ["item_id", "recipient", "deadline_at"] {
                if let Some(value) = facts.get(member) {
                    held.push(format!("its facts line keeps `{member}`: {value}"));
                }
            }
        }
    }
    assert!(
        held.is_empty(),
        "the mob host of a member that is not given the item was handed content that holds:\n{}\n\
         the pass: {pass:?}",
        held.join("\n")
    );
    assert!(
        handed.is_empty(),
        "the mob host of a member that is not given the item is handed no delivery: {handed:?}"
    );
    assert!(
        asked_before_the_pass.is_empty() && asked_in_the_pass.is_empty(),
        "the mob host of a member that is not given the item is asked nothing: before the pass \
         {asked_before_the_pass:?}, in it {asked_in_the_pass:?}"
    );
    assert_eq!(
        woken_as_a_session(&fx, &session),
        0,
        "the session the claim names is not woken in the member's place"
    );
}

/// The control of the row above: where the item has no audience, the mob
/// host of the member the holder's session is, is handed the whole wake:
/// the words of a holder's wake with the item's id, and all the facts. The
/// store is one the host opted into named audiences, so the member is
/// judged, as a caller of no audience; on a store that keeps no audiences
/// the same content is held by
/// `a_holder_that_is_a_members_session_is_woken_as_that_member_in_the_realm_of_its_mob`.
/// Judging the member before its mob host is asked changes neither: the mob
/// host of a member that is given the item is asked, in the pass, which
/// member it wakes as a holder, whether it holds the mob, and to deliver, in
/// that order.
#[tokio::test]
async fn without_an_audience_the_mob_host_of_a_holders_session_is_handed_the_whole_wake() {
    let HandedForAMembersSession {
        fx,
        session,
        item_id,
        handed,
        asked_in_the_pass,
        pass,
        ..
    } = handed_for_a_holder_that_is_a_members_session(false).await;

    assert_eq!(
        asked_in_the_pass,
        [ASKED_KEYING, ASKED_HOLDING, ASKED_DELIVERY],
        "what the mob host of a member that is given the item is asked in the pass"
    );
    let [delivery] = &handed[..] else {
        panic!("the member's mob host is handed one delivery: {handed:?}; the pass: {pass:?}");
    };
    let (words, _facts_line) = delivery
        .prompt
        .rsplit_once('\n')
        .expect("words, then the facts line");
    assert_eq!(
        words,
        format!(
            "A wait on work item {item_id}, which was held under your name then, ended: its \
             deadline passed and the item was still open then."
        )
    );
    let facts = member_wake_facts(delivery);
    assert_eq!(facts["item_id"], json!(item_id), "{facts}");
    assert_eq!(facts["reason"], json!("deadline_passed"), "{facts}");
    assert_eq!(facts["recipient"], json!("owner"), "{facts}");
    let mut members: Vec<&str> = facts
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "deadline_at",
            "ended_at",
            "item_id",
            "namespace",
            "realm_id",
            "reason",
            "recipient",
            "wait_id"
        ],
        "the facts of a member that is given the item: {facts}"
    );
    assert_eq!(
        woken_as_a_session(&fx, &session),
        0,
        "the session is not woken as a session"
    );
}

/// The question whose member's session a holder's session is carries
/// nothing of the wake.
///
/// The session host is asked it before anybody is judged: which party would
/// be told is what its answer says. The request is a session target, which
/// has an action, and the action of this question is fixed words that name
/// nothing, whatever the holder is given: the answer's identity is all that
/// is read back, and the wake's own words are bound only for the party that
/// is told, once it has been judged.
///
/// The item of the row has no audience, so the key of the session and the
/// member are both given it and the member is woken with the whole wake.
/// The question the session host was asked for that wake names neither the
/// item nor the wait.
#[tokio::test]
async fn the_question_whose_members_session_a_holders_session_is_carries_nothing_of_the_wake() {
    let HandedForAMembersSession {
        fx,
        session,
        item_id,
        wait_id,
        handed,
        pass,
        ..
    } = handed_for_a_holder_that_is_a_members_session(false).await;
    assert_eq!(
        handed.len(),
        1,
        "the member is woken once: {handed:?}; the pass: {pass:?}"
    );

    let asked = fx.sessions.question_actions_about(&session);
    assert!(
        fx.sessions.member_asked_of(&session) >= 1 && !asked.is_empty(),
        "the session host is asked whose member's session the holder's is: {asked:?}"
    );
    let naming: Vec<&String> = asked
        .iter()
        .filter(|action| action.contains(&item_id) || action.contains(&wait_id))
        .collect();
    assert!(
        naming.is_empty(),
        "a question about the holder's session carried the item's id or the wait's: {naming:?}"
    );
}

/// While the record of a holder's session cannot be read, the session host
/// is handed nothing of the wake. Which party would be told is not known
/// then, so nobody has been judged and nobody is told anything: the
/// question whose member's session it is, and the probe that asks how the
/// session stands, both carry fixed words that name nothing.
#[tokio::test]
async fn while_the_record_of_a_holders_session_cannot_be_read_the_session_host_is_handed_nothing_of_the_wake()
 {
    use meerkat_workgraph::WorkItemId;

    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let scout = a_members_session(&fx, "crew", "scout");
    fx.sessions
        .record_unread
        .lock()
        .expect("sessions whose record cannot be read")
        .push(scout.clone());
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", session_owner(&scout))
        .await;
    let item_id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("an item id");
    let item_id = item_id.to_string();
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let late = stored_in(&fx, &realm, &wait_id).await.deadline_at + chrono::Duration::seconds(2);

    clock.set(late);
    let unread = adapter
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        owed_under(&unread, &key).reason,
        WorkWaitWakeOwedReason::NotWakeableNow,
        "while the record cannot be read the wake stays owed: {unread:?}"
    );
    assert_eq!(
        (woken_as_a_session(&fx, &scout), fx.mobs.delivered().len()),
        (0, 0),
        "nobody is woken while the record cannot be read"
    );

    let asked = fx.sessions.question_actions_about(&scout);
    assert!(
        asked.len() >= 2,
        "the session host is asked whose member's session the holder's is, and how the session \
         stands: {asked:?}"
    );
    let naming: Vec<&String> = asked
        .iter()
        .filter(|action| action.contains(&item_id) || action.contains(&wait_id))
        .collect();
    assert!(
        naming.is_empty(),
        "a question about the holder's session carried the item's id or the wait's: {naming:?}"
    );
}

/// The schedule mandate gate comes before the mob's host is asked anything
/// for a holder that is a member's session, as for a holder named by its
/// name. Two sessions wait, under a host that binds the agent its service
/// commissions for, on items a member of the realm's mob holds under the key
/// of its session. The timer of the first wait is then redefined under
/// another agent's mandate, so the host's gate refuses that wait's wakes; the
/// second wait's timer stands. Outside an occurrence and inside one, the
/// refused holder's wake stays owed with the mandate's reason and the mob
/// host is asked nothing for it: the one question which member it wakes as a
/// holder, the one whether the mob is held and the one delivery are the
/// passed wake's, whose holder is woken once, as the member. Past the wait's
/// deadline plus the age the refused wake is still owed, so its wait was told
/// nothing. The session the claims name is woken as a session at no time.
#[tokio::test]
async fn the_wake_of_a_holder_that_is_a_members_session_the_mandate_gate_refuses_asks_the_mob_host_nothing()
 {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let clock = SetClock::at(Utc::now());
    let bound = super::mandate_gate_rows::governed_adapter_observing_at(
        &fx,
        &schedules,
        Some(&agent),
        &clock,
    );
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&bound), "wait-host-tests");
    let scout = a_members_session(&fx, "crew", "scout");
    let far = Utc::now() + chrono::Duration::hours(1);
    let mut waits = Vec::new();
    for title in [
        "report whose timer another agent redefined",
        "report whose timer stands",
    ] {
        let item = fx.item_claimed_by(title, session_owner(&scout)).await;
        let receipt = open_wait(&fx.tools_of_session(&SessionId::new()), &item, far).await;
        let timer = meerkat_schedule::ScheduleId::parse(&timer_of(&receipt)).expect("timer id");
        waits.push((wait_id_of(&receipt), timer));
    }
    host.shutdown().await;
    let [(refused_wait, refused_timer), (passed_wait, _)] = &waits[..] else {
        panic!("two waits");
    };
    let (refused, passed) = (holders_key(refused_wait), holders_key(passed_wait));
    super::mandate_gate_rows::redefined_under_another_mandate(&fx, refused_timer).await;
    let ends_at = may_end_at(&stored_in(&fx, &realm, refused_wait).await);
    let reason_of = |pass: &WorkWaitDeliveryPass, key: &str| {
        pass.still_owed
            .iter()
            .find(|owed| owed.wake_key == key)
            .map(|owed| owed.reason)
    };

    // An hour before the time a wake that ages may end at, both waits time
    // out and owe the holder a wake.
    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let outside = bound
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let outside_an_occurrence = (
        reason_of(&outside, &refused),
        reason_of(&outside, &passed),
        outside.carriers_armed.len(),
        fx.mobs.asked(),
    );
    let carried = an_occurrence_of_the_one_carrier(&fx).await;
    let inside = bound
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    let inside_an_occurrence = (
        reason_of(&inside, &refused),
        inside.delivered.clone(),
        fx.mobs.asked(),
    );
    let woken: Vec<(SessionId, String)> = fx
        .mobs
        .delivered()
        .into_iter()
        .map(|delivery| (delivery.session_id, delivery.key))
        .collect();

    // A second past that time.
    let late = ends_at + chrono::Duration::seconds(1);
    clock.set(late);
    let past = bound
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    let past_the_age = (
        reason_of(&past, &refused),
        holders_wake(&fx, &realm, refused_wait).await,
        past.ended_undeliverable.clone(),
        fx.mobs.asked(),
    );

    let mandate = Some(WorkWaitWakeOwedReason::ScheduleMandateRefused);
    let the_passed_wakes = vec![ASKED_KEYING, ASKED_HOLDING, ASKED_DELIVERY];
    assert_eq!(
        (
            outside_an_occurrence,
            inside_an_occurrence,
            woken,
            past_the_age
        ),
        (
            (
                mandate,
                Some(WorkWaitWakeOwedReason::AwaitsCarrier),
                1,
                Vec::<&'static str>::new(),
            ),
            (mandate, vec![passed.clone()], the_passed_wakes.clone()),
            vec![(scout.clone(), passed)],
            (
                mandate,
                WorkWaitWakeState::Owed,
                Vec::<String>::new(),
                the_passed_wakes,
            ),
        ),
        "outside an occurrence: the refused wake's reason, the passed wake's reason, carriers \
         armed, what the mob host was asked; inside the carrier's occurrence: the refused \
         wake's reason, the wakes delivered, what the mob host was asked; the members woken; \
         past the age: the refused wake's reason, how it stands, what ended as undeliverable, \
         what the mob host was asked"
    );
    assert_eq!(
        woken_as_a_session(&fx, &scout),
        0,
        "the session the claims name is woken as a session at no time"
    );
}

/// The stored record of a holder's session is read once while its wake stays
/// owed. A claim names the session of the member `scout` of the mob `crew`
/// as its holder in the realm of another mob, so this host delivers the wake
/// to nobody and it stays owed until the time it may end at. Three passes
/// before that time leave it owed for the same reason, and the session host
/// is asked whose member's session it is in the first of them alone.
#[tokio::test]
async fn the_record_of_a_holders_session_is_read_once_while_its_wake_stays_owed() {
    let realm = realm_of("patrol");
    let fx = fixture_in(&realm);
    let scout = a_members_session(&fx, "crew", "scout");
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", session_owner(&scout))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let late = stored_in(&fx, &realm, &wait_id).await.deadline_at + chrono::Duration::seconds(2);
    clock.set(late);

    let mut left_owed_for = Vec::new();
    let mut asked = Vec::new();
    for pass in 0..3 {
        let made = match pass {
            0 => adapter.observe_and_deliver_workgraph_wakes(late).await,
            _ => adapter.deliver_owed_workgraph_wakes().await,
        }
        .expect("the adapter serves waits");
        left_owed_for.push(
            made.still_owed
                .iter()
                .find(|owed| owed.wake_key == key)
                .map(|owed| owed.reason),
        );
        asked.push(fx.sessions.member_asked_of(&scout));
    }

    assert_eq!(
        left_owed_for,
        [Some(WorkWaitWakeOwedReason::NoMemberWokenHere); 3],
        "each pass leaves the wake owed as one this host delivers to nobody"
    );
    assert_eq!(
        asked,
        [1, 1, 1],
        "how often the session host was asked whose member's session the holder's is, after \
         each pass: once, in the first"
    );
    assert_eq!(
        (woken_as_a_session(&fx, &scout), fx.mobs.delivered().len()),
        (0, 0),
        "nobody is woken"
    );
}

/// That the record of a session names no member is not remembered: the
/// record of a session the store does not hold yet can come to name one. A
/// claim names a session this host never delivers a wake to, whose record
/// names no member. Two passes leave its wake owed, and each asks whose
/// member's session it is. The record then names a member of the realm's
/// mob: the next pass asks again and finds the member, and the wake is
/// delivered to it by its mob's host, inside an occurrence of the wait's
/// carrier. The session is woken as a session at no time.
#[tokio::test]
async fn a_session_whose_record_names_no_member_is_asked_for_again_at_every_pass() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let holder = SessionId::new();
    fx.sessions
        .never_delivered
        .lock()
        .expect("sessions this host never delivers to")
        .push(holder.clone());
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", session_owner(&holder))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let late = stored_in(&fx, &realm, &wait_id).await.deadline_at + chrono::Duration::seconds(2);
    clock.set(late);

    let mut left_owed_for = Vec::new();
    let mut asked = Vec::new();
    for pass in 0..2 {
        let made = match pass {
            0 => adapter.observe_and_deliver_workgraph_wakes(late).await,
            _ => adapter.deliver_owed_workgraph_wakes().await,
        }
        .expect("the adapter serves waits");
        left_owed_for.push(
            made.still_owed
                .iter()
                .find(|owed| owed.wake_key == key)
                .map(|owed| owed.reason),
        );
        asked.push(fx.sessions.member_asked_of(&holder));
    }
    assert_eq!(
        left_owed_for,
        [Some(WorkWaitWakeOwedReason::NeverDeliveredHere); 2],
        "while the record names no member the wake is the session's, which this host never \
         delivers to"
    );
    assert_eq!(
        asked,
        [1, 2],
        "each pass asks again whose member's session the holder's is"
    );

    fx.mobs.enroll("crew", "scout", &holder);
    fx.sessions.record_as_a_members(&holder, "crew", "scout");
    let found = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        fx.sessions.member_asked_of(&holder),
        3,
        "the pass after the record names a member asks again"
    );
    assert!(
        !found.delivered.contains(&key) && found.ended_undeliverable.is_empty(),
        "a member's wake waits for an occurrence of the wait's carrier: {found:?}"
    );
    let own = an_occurrence_of_the_one_carrier(&fx).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&own)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.delivered, vec![key.clone()], "{pass:?}");
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the member is woken once, by its mob's host: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, holder);
    assert_eq!(delivered[0].key, key);
    assert_eq!(
        woken_as_a_session(&fx, &holder),
        0,
        "the session is woken as a session at no time"
    );
}

/// What this host remembers of a holder's session goes when the wake ends.
/// A member's session holds an item in the realm of another mob: the pass
/// that times the wait out leaves the wake owed and the host remembers the
/// member the record named. The pass at the time the wake may end at ends
/// it as undeliverable, and nothing is remembered of it any more. A holder
/// that is woken as its member in the run of the wait's timer leaves nothing
/// remembered either.
#[tokio::test]
async fn what_is_remembered_of_a_holders_session_goes_when_its_wake_ends() {
    let realm = realm_of("patrol");
    let fx = fixture_in(&realm);
    let scout = a_members_session(&fx, "crew", "scout");
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", session_owner(&scout))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let ends_at = may_end_at(&stored_in(&fx, &realm, &wait_id).await);

    let early = ends_at - chrono::Duration::seconds(4);
    clock.set(early);
    let timed_out = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert!(
        timed_out.still_owed.iter().any(|owed| owed.wake_key == key),
        "before the age the wake stays owed: {timed_out:?}"
    );
    assert_eq!(
        adapter.workgraph_wait_holders_members_remembered(),
        Some(1),
        "while the wake is owed the member its holder's session is is remembered"
    );

    clock.set(ends_at);
    let at_the_age = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        at_the_age.ended_undeliverable,
        vec![key],
        "the wake ends as undeliverable at the age: {at_the_age:?}"
    );
    assert_eq!(
        adapter.workgraph_wait_holders_members_remembered(),
        Some(0),
        "nothing is remembered of a wake that ended"
    );

    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = a_members_session(&fx, "crew", "scout");
    let (_waiter, wait_id, _fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, session_owner(&scout))
            .await;
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered,
        "the holder is woken as its member"
    );
    assert_eq!(
        adapter.workgraph_wait_holders_members_remembered(),
        Some(0),
        "nothing is remembered of a wake that was delivered"
    );
}

/// What a host remembers of a holder's session goes when another host ends
/// the wake. Two hosts serve the same stores. A member's session holds an
/// item in the realm of another mob. The first host's pass times the wait
/// out, leaves the holder's wake owed and remembers the member the record
/// named. At the time the wake may end at the second host's pass ends it as
/// undeliverable. The first host's next pass finds no such wake owed, and
/// remembers nothing of it any more.
#[tokio::test]
async fn what_is_remembered_of_a_holders_session_goes_when_another_host_ends_its_wake() {
    let realm = realm_of("patrol");
    let fx = fixture_in(&realm);
    let scout = a_members_session(&fx, "crew", "scout");
    let clock = SetClock::at(Utc::now());
    let first = fx.adapter_observing_at(&clock);
    let second = fx.adapter_observing_at(&clock);
    let host = fx.start(&first);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", session_owner(&scout))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let ends_at = may_end_at(&stored_in(&fx, &realm, &wait_id).await);

    let early = ends_at - chrono::Duration::seconds(4);
    clock.set(early);
    let timed_out = first
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert!(
        timed_out.still_owed.iter().any(|owed| owed.wake_key == key),
        "before the age the wake stays owed: {timed_out:?}"
    );
    assert_eq!(
        (
            first.workgraph_wait_holders_members_remembered(),
            second.workgraph_wait_holders_members_remembered(),
        ),
        (Some(1), Some(0)),
        "the host whose pass resolved the wake remembers its holder's member, and the other \
         host nothing"
    );

    clock.set(ends_at);
    let by_the_second = second
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        by_the_second.ended_undeliverable,
        vec![key.clone()],
        "the second host ends the wake as undeliverable at the age: {by_the_second:?}"
    );
    let by_the_first = first
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        by_the_first
            .still_owed
            .iter()
            .all(|owed| owed.wake_key != key)
            && by_the_first.ended_undeliverable.is_empty(),
        "the first host finds no such wake owed: {by_the_first:?}"
    );
    assert_eq!(
        (
            first.workgraph_wait_holders_members_remembered(),
            second.workgraph_wait_holders_members_remembered(),
        ),
        (Some(0), Some(0)),
        "neither host remembers anything of a wake that ended"
    );
    assert_eq!(
        (woken_as_a_session(&fx, &scout), fx.mobs.delivered().len()),
        (0, 0),
        "nobody is woken"
    );
}

/// What a pass keeps of a holder's wake while the record of the holder's
/// session cannot be read is fixed words. They name no session, and nothing
/// of the session host's own words stands in them: the error of a read of a
/// stored session is not written into what a pass keeps.
#[tokio::test]
async fn the_words_kept_while_the_record_of_a_holders_session_cannot_be_read_are_fixed() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let scout = a_members_session(&fx, "crew", "scout");
    fx.sessions
        .record_unread
        .lock()
        .expect("sessions whose record cannot be read")
        .push(scout.clone());
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", session_owner(&scout))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let late = stored_in(&fx, &realm, &wait_id).await.deadline_at + chrono::Duration::seconds(2);
    clock.set(late);

    let unread = adapter
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    let kept: Vec<(WorkWaitWakeOwedReason, &str)> = unread
        .still_owed
        .iter()
        .filter(|owed| owed.wake_key == key)
        .map(|owed| (owed.reason, owed.detail.as_str()))
        .collect();
    assert_eq!(
        kept,
        [(
            WorkWaitWakeOwedReason::NotWakeableNow,
            "the record of the holder's session cannot be read now"
        )],
        "the reason and the words kept of the holder's wake: {unread:?}"
    );
}
