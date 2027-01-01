//! The holder of an item that is named by a plain agent name, as an agent
//! that claims an item as itself writes it: `{kind: agent, id: <its name>}`,
//! with no mob in it.
//!
//! The members of a mob write to the WorkGraph realm of their mob and to no
//! other, so the realm a wait is in names the mob such a holder is a member
//! of. At the wait's deadline the holder is woken once, as a member named by
//! its canonical owner key is: the name is resolved in the mob of the wait's
//! realm, by that mob's host, inside a fired occurrence, and nowhere else. A
//! namesake in another mob is not woken. The claim names the holder: a
//! member that claims under the name of another member makes that member
//! the holder, and that member is woken, not the one that made the call. A
//! name that names no member of that mob, and a plain agent name in a realm
//! that is no mob's, wake nobody: the wait is told, the wake ends as
//! undeliverable once the wait's deadline plus the fixed age has passed, and
//! the waiter reads that end in the status of its wait. A name is resolved
//! only until that time. A holder named by its member owner key is woken
//! only in the realm of its own mob. An owner of a kind no host wakes (a
//! principal, a label, a mob) is left as before: its wake stays owed and
//! listed.

use super::*;

/// The realm the members of the mob `mob` build in, and so the one realm
/// their WorkGraph tools write to.
pub(super) fn realm_of(mob: &str) -> String {
    meerkat_core::mob_realm_id(mob)
        .expect("the realm of a mob")
        .as_str()
        .to_string()
}

/// The stores of one host whose WorkGraph tools write to `realm`.
pub(super) fn fixture_in(realm: &str) -> Fixture {
    fixture_over_in(Arc::new(MemoryWorkGraphStore::new()), realm)
}

/// The stores of one host over the WorkGraph store `wg_store`, whose
/// WorkGraph tools write to `realm`.
pub(super) fn fixture_over_in(wg_store: Arc<dyn WorkGraphStore>, realm: &str) -> Fixture {
    let schedule_store = Arc::new(MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
    Fixture {
        wg: WorkGraphService::with_scope(
            Arc::clone(&wg_store),
            realm,
            WorkNamespace::new(NAMESPACE).expect("namespace"),
        ),
        wg_store,
        schedules: ScheduleService::new(schedule_store),
        sessions: Arc::new(RecordingSessionHost::default()),
        mobs: Arc::new(RecordingMobHost::default()),
    }
}

/// The wait `wait_id` of `realm`, as the store holds it.
pub(super) async fn stored_in(fx: &Fixture, realm: &str, wait_id: &str) -> WorkWait {
    fx.wg_store
        .get_wait(
            realm,
            &WorkNamespace::new(NAMESPACE).expect("namespace"),
            &WorkWaitId::new(wait_id).expect("wait id"),
        )
        .await
        .expect("read the wait")
        .expect("the wait is stored")
}

/// How the wake the wait `wait_id` of `realm` owes the item's holder stands.
pub(super) async fn holders_wake(fx: &Fixture, realm: &str, wait_id: &str) -> WorkWaitWakeState {
    stored_in(fx, realm, wait_id)
        .await
        .wake_state(WorkWaitWakeRecipientKind::Owner)
}

/// The owner key an agent writes when it claims an item under a name alone.
fn agent_named(name: &str) -> Value {
    json!({ "kind": "agent", "id": name })
}

/// The key of the wake the wait `wait_id` owes the item's holder.
pub(super) fn holders_key(wait_id: &str) -> String {
    format!("workgraph-wait:{wait_id}:owner")
}

/// The time a wake that ages may end at, counted as the wait counts it: from
/// the whole millisecond at or after the deadline.
pub(super) fn may_end_at(wait: &WorkWait) -> DateTime<Utc> {
    wait.deadline_at + owner_not_found_age() + chrono::Duration::milliseconds(1)
}

/// A fired occurrence of the one live carrier, as a pass made by hand
/// delivers inside it; no driver fires it.
pub(super) async fn an_occurrence_of_the_one_carrier(fx: &Fixture) -> Occurrence {
    let carriers = fx.carriers().await;
    let [carrier] = &carriers[..] else {
        panic!("one live carrier: {carriers:?}");
    };
    Occurrence::planned_from_schedule(carrier, meerkat_schedule::OccurrenceOrdinal(0), Utc::now())
        .expect("an occurrence of the carrier")
}

/// One call through the tools an agent is given, answered as its JSON.
async fn dispatched(
    tools: &CurrentSessionWorkGraphToolDispatcher,
    name: &str,
    args: Value,
) -> Value {
    let args = RawValue::from_string(args.to_string()).expect("raw tool arguments");
    let outcome = tools
        .dispatch(ToolCallView {
            id: "call-plain-named-holder-row",
            name,
            args: &args,
        })
        .await
        .unwrap_or_else(|error| panic!("{name} through an agent's tools: {error:?}"));
    serde_json::from_str(&outcome.result.text_content()).expect("the tool's answer as JSON")
}

/// The word for the wake the wait `wait_id` owes the item's holder, as the
/// waiting session reads it through the status tool an agent is given.
async fn holders_wake_as_the_waiter_reads_it(
    fx: &Fixture,
    waiter: &SessionId,
    wait_id: &str,
) -> Value {
    let read = dispatched(
        &fx.tools_of_session(waiter),
        "workgraph_wait_status",
        json!({ "wait_id": wait_id }),
    )
    .await;
    let rows = read["waits"].as_array().expect("the waits of the answer");
    assert_eq!(rows.len(), 1, "the waiter reads its one wait: {read}");
    rows[0]["owner_wake"].clone()
}

/// A session waits, under a running host, on an item `holder` has claimed,
/// and the wait's deadline passes ([`a_wait_that_timed_out_on`]).
pub(super) async fn a_wait_that_timed_out_on_an_item_held_by(
    fx: &Fixture,
    adapter: &Arc<SharedScheduleTargetAdapter>,
    realm: &str,
    holder: Value,
) -> (SessionId, String, Occurrence) {
    let item = fx
        .item_claimed_by("report its holder runs late on", holder)
        .await;
    a_wait_that_timed_out_on(fx, adapter, realm, &item).await
}

/// A session waits, under a running host, on the claimed item `item`, and
/// the wait's deadline passes: the wait's timer fires and completes its run,
/// in which the host delivers what the wait owes, and the host stops.
/// Answers the waiting session, the wait's id and the timer's occurrence.
async fn a_wait_that_timed_out_on(
    fx: &Fixture,
    adapter: &Arc<SharedScheduleTargetAdapter>,
    realm: &str,
    item: &Value,
) -> (SessionId, String, Occurrence) {
    let host = fx.start(adapter);
    let waiter = SessionId::new();
    let receipt = open_wait(&fx.tools_of_session(&waiter), item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    let fired = fx.completed_occurrence_of(&timer_of(&receipt)).await;
    host.shutdown().await;
    let wait = stored_in(fx, realm, &wait_id).await;
    assert!(
        matches!(wait.status, WorkWaitStatus::TimedOut { owner: Some(_), .. }),
        "the wait timed out while its item was held: {:?}",
        wait.status
    );
    (waiter, wait_id, fired)
}

/// A member that claims as itself. It claims an item under its plain name,
/// in the realm of its mob, and another session waits on the item. When the
/// wait's deadline passes, the holder is woken once, in its member's current
/// session, with the words and the facts of a holder's wake, and the waiter
/// is woken as before. A further pass delivers nothing.
#[tokio::test]
async fn a_holder_named_by_its_plain_name_in_its_mobs_realm_is_woken_once_at_the_deadline() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    let (waiter, wait_id, fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, agent_named("scout")).await;

    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered,
        "the holder's wake is recorded as delivered"
    );
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the holder is woken once: {delivered:?}"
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
    assert_eq!(woken.len(), 1, "the waiter is woken as before: {woken:?}");
    assert_eq!(woken[0].session_id, waiter);

    let again = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert!(
        again.delivered.is_empty() && again.still_owed.is_empty(),
        "nothing is owed any more: {again:?}"
    );
    assert_eq!(fx.mobs.delivered().len(), 1, "never a second wake");
}

/// The realm decides the mob. Two mobs of the host each hold a member under
/// the holder's name; the item is in the realm of one of them. The member of
/// that mob is woken, and its namesake in the other mob is not.
#[tokio::test]
async fn a_name_two_mobs_hold_wakes_the_member_of_the_mob_whose_realm_the_item_is_in() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let of_the_crew = SessionId::new();
    let of_the_patrol = SessionId::new();
    fx.mobs.enroll("crew", "scout", &of_the_crew);
    fx.mobs.enroll("patrol", "scout", &of_the_patrol);
    let (_waiter, wait_id, _fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, agent_named("scout")).await;

    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "one member is woken, once: {delivered:?}"
    );
    assert_eq!(
        delivered[0].session_id, of_the_crew,
        "the member of the mob whose realm the item is in, not its namesake"
    );
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
}

/// The claim names the holder, and who made the call does not. One member of
/// a mob claims an item under the name of another member, through the tools
/// a member is given, and a session waits on the item. At the deadline the
/// member the claim names is woken once, in its own current session; the
/// member that made the call holds nothing and is not woken.
#[tokio::test]
async fn a_claim_one_member_makes_under_the_name_of_another_wakes_the_member_it_names() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = SessionId::new();
    let guide = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    fx.mobs.enroll("crew", "guide", &guide);
    let created = fx.open_item("report its holder runs late on").await;
    let scouts_tools =
        fx.tools_of_owner(WorkOwnerKey::mob_agent("crew", "scout").expect("member key"));
    // An agent's write answers a receipt: the wait names the item by its id.
    dispatched(
        &scouts_tools,
        "workgraph_claim",
        json!({
            "id": created["id"],
            "expected_revision": created["revision"],
            "owner": { "key": agent_named("guide") },
        }),
    )
    .await;
    let (_waiter, wait_id, _fired) =
        a_wait_that_timed_out_on(&fx, &adapter, &realm, &created).await;
    let status = serde_json::to_value(&stored_in(&fx, &realm, &wait_id).await.status)
        .expect("the wait's status as JSON");
    assert_eq!(
        status["owner"],
        agent_named("guide"),
        "the item is held under the name the claim wrote: {status}"
    );

    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "one member is woken, once: {delivered:?}"
    );
    assert_eq!(
        delivered[0].session_id, guide,
        "the member the claim names, not the member that made the call"
    );
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
}

/// A holder's name that names no member wakes nobody, and its wake has an
/// end the waiter can read. The wait's timer fires under a running host
/// whose clock stands four seconds before the time the wake may end at: the
/// mob host is asked inside that occurrence, nobody is woken, the wake stays
/// owed and the wait's one carrier is armed for the time the wake may end
/// at. At that time the carrier's own occurrence asks no host again and the
/// wake ends as undeliverable; the pass that follows deletes the carrier.
/// The waiter reads the holder's wake as owed before that time and as
/// undeliverable after it. The test makes no pass of its own.
async fn a_name_that_names_no_member_ends_as_undeliverable_at_the_age(
    fx: &Fixture,
    adapter: &Arc<SharedScheduleTargetAdapter>,
    clock: &SetClock,
    realm: &str,
    holder: Value,
) {
    let host = fx.start(adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", holder)
        .await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(600)).await;
    let wait_id = wait_id_of(&receipt);
    let ends_at = may_end_at(&stored_in(fx, realm, &wait_id).await);
    clock.set(ends_at - chrono::Duration::seconds(4));

    fx.until_the_timer_completed(&timer_of(&receipt)).await;
    let mut armed_for_the_age = None;
    for _ in 0..500 {
        if let [carrier] = &fx.carriers().await[..]
            && let Some(to_fire) = fx
                .schedules
                .list_occurrences(&carrier.schedule_id)
                .await
                .expect("occurrences of the carrier")
                .into_iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::Pending)
        {
            armed_for_the_age = Some(to_fire.due_at_utc);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let due_at =
        armed_for_the_age.expect("the wait's carrier is armed for the time its wake may end at");
    assert!(
        (due_at - Utc::now()).num_milliseconds() > 1_500,
        "the carrier is armed for the time the wake ages out, not for a redrive: {due_at}"
    );
    assert_eq!(
        holders_wake(fx, realm, &wait_id).await,
        WorkWaitWakeState::Owed,
        "before the age the wake stays owed"
    );
    assert_eq!(
        holders_wake_as_the_waiter_reads_it(fx, &waiter, &wait_id).await,
        json!("owed"),
        "and the waiter reads it so"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody is woken");

    // The time comes.
    clock.set(ends_at);
    for _ in 0..1500 {
        if holders_wake(fx, realm, &wait_id).await == WorkWaitWakeState::Undeliverable {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        holders_wake(fx, realm, &wait_id).await,
        WorkWaitWakeState::Undeliverable,
        "the wake ends as undeliverable once the deadline plus the age has passed"
    );
    assert_eq!(
        holders_wake_as_the_waiter_reads_it(fx, &waiter, &wait_id).await,
        json!("undeliverable"),
        "the waiter reads that the holder was not woken"
    );
    fx.until_no_carrier_is_live().await;
    assert_eq!(
        fx.carriers_ever().await.len(),
        1,
        "one carrier carried it all"
    );
    assert!(
        fx.mobs.delivered().is_empty() && fx.mobs.attempts().is_empty(),
        "no member was woken and no delivery was asked: {:?}",
        fx.mobs.attempts()
    );
    let woken = fx.sessions.delivered();
    assert_eq!(
        woken.len(),
        1,
        "the waiter alone was woken, once: {woken:?}"
    );
    assert_eq!(woken[0].session_id, waiter);
    host.shutdown().await;
}

/// The mob of the wait's realm holds no member under the holder's name, and
/// another mob of the host does: the namesake is not woken, and the wake
/// ends as undeliverable at the age.
#[tokio::test]
async fn a_name_no_member_of_the_realms_mob_has_wakes_nobody_and_ends_as_undeliverable_at_the_age()
{
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    fx.mobs.enroll("patrol", "ghost", &SessionId::new());
    a_name_that_names_no_member_ends_as_undeliverable_at_the_age(
        &fx,
        &adapter,
        &clock,
        &realm,
        agent_named("ghost"),
    )
    .await;
}

/// A host that has no mobs gives a holder named by a plain name an end too:
/// its mob host holds no member of any name.
#[tokio::test]
async fn a_host_without_mobs_ends_the_wake_of_a_plain_named_holder_as_undeliverable_at_the_age() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> =
        Arc::new(NoopScheduleMobHost::new("this host has no mobs"));
    let adapter = Arc::new(
        SharedScheduleTargetAdapter::new(fx.schedules.clone(), session_host, mob_host)
            .with_workgraph_waits_observed_by(Arc::clone(&fx.wg_store), clock.source()),
    );
    a_name_that_names_no_member_ends_as_undeliverable_at_the_age(
        &fx,
        &adapter,
        &clock,
        &realm,
        agent_named("scout"),
    )
    .await;
}

/// A holder this host wakes no member for, by its owner key and the wait's
/// realm alone: no mob host is asked. A session opens the wait an hour ahead
/// and the host stops. A pass four seconds before the time the wake may end
/// at times the wait out, wakes the waiter, leaves the holder's wake owed
/// and arms the wait's carrier for that time; a pass at that time ends the
/// wake as undeliverable, and a later pass finds nothing owed and no carrier
/// live. Nobody but the waiter is woken.
async fn a_holder_no_host_wakes_ends_as_undeliverable_at_the_age(
    fx: &Fixture,
    realm: &str,
    holder: Value,
) {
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
    let ends_at = may_end_at(&stored_in(fx, realm, &wait_id).await);
    let the_holders_wake = || holders_wake(fx, realm, &wait_id);

    let early = ends_at - chrono::Duration::seconds(4);
    clock.set(early);
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        pass.delivered,
        vec![format!("workgraph-wait:{wait_id}:waiter")],
        "the waiter is woken: {pass:?}"
    );
    assert!(
        pass.ended_undeliverable.is_empty() && pass.ended_owner_not_found.is_empty(),
        "too early: nothing ends: {pass:?}"
    );
    let owed = owed_under(&pass, &key);
    assert_eq!(owed.recipient, WorkWaitWakeTargetKind::OtherOwner);
    assert_eq!(
        owed.reason,
        WorkWaitWakeOwedReason::NoMemberWokenHere,
        "{pass:?}"
    );
    assert!(
        !pass.owes_a_redrive(),
        "nothing is asked for again after a pause: {pass:?}"
    );
    assert_eq!(the_holders_wake().await, WorkWaitWakeState::Owed);
    assert_eq!(
        pass.carriers_armed.len(),
        1,
        "the wait's carrier is armed for the time the wake may end at: {pass:?}"
    );
    let carriers = fx.carriers().await;
    let [carrier] = &carriers[..] else {
        panic!("one live carrier: {carriers:?}");
    };
    let to_fire = fx.occurrences_not_ended(carrier).await;
    assert_eq!(to_fire.len(), 1, "{to_fire:?}");
    assert!(
        (to_fire[0].due_at_utc - Utc::now()).num_milliseconds() > 1_500,
        "the carrier is armed for the age, not for now: {}",
        to_fire[0].due_at_utc
    );

    // The time comes.
    clock.set(ends_at);
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        pass.ended_undeliverable,
        vec![key],
        "the wake ends as undeliverable: {pass:?}"
    );
    assert!(
        pass.ended_owner_not_found.is_empty()
            && pass.delivered.is_empty()
            && pass.still_owed.is_empty(),
        "and under no other name: {pass:?}"
    );
    assert_eq!(the_holders_wake().await, WorkWaitWakeState::Undeliverable);
    assert_eq!(
        holders_wake_as_the_waiter_reads_it(fx, &waiter, &wait_id).await,
        json!("undeliverable"),
        "the waiter reads that the holder was not woken"
    );

    let later = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        later.still_owed.is_empty()
            && later.ended_undeliverable.is_empty()
            && later.carriers_armed.is_empty(),
        "a later pass finds nothing owed: {later:?}"
    );
    assert!(
        fx.carriers().await.is_empty(),
        "no carrier stays live for a wake that ended"
    );
    assert!(
        fx.mobs.asked().is_empty() && fx.mobs.attempts().is_empty(),
        "no mob host was asked: {:?}",
        fx.mobs.asked()
    );
    let woken = fx.sessions.delivered();
    assert_eq!(
        woken.len(),
        1,
        "the waiter alone was woken, once: {woken:?}"
    );
    assert_eq!(woken[0].session_id, waiter);
}

/// A plain agent name in a realm that is no mob's names no member: a mob the
/// host holds has a member under that name, and it is not woken.
#[tokio::test]
async fn a_plain_agent_name_in_a_realm_that_is_no_mobs_wakes_nobody_and_ends_as_undeliverable_at_the_age()
 {
    let fx = fixture();
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    a_holder_no_host_wakes_ends_as_undeliverable_at_the_age(&fx, REALM, agent_named("scout")).await;
    assert!(fx.mobs.delivered().is_empty(), "the namesake is not woken");
}

/// Not changed: an owner of a kind this host delivers no wake to (a
/// principal, a label, a mob) is not woken, and its wake stays owed and
/// listed, however old. In the realm of a mob as in any other, where the
/// mob holds a member under the owner's id: a key of another kind does not
/// name it. A pass a day past the wait's deadline plus the age tells the
/// wait nothing: nothing ends, no carrier is armed, no mob host is asked,
/// and the waiter still reads the holder's wake as owed.
#[tokio::test]
async fn a_holder_of_a_kind_no_host_wakes_stays_owed_and_listed_however_old() {
    for realm in [REALM.to_string(), realm_of("crew")] {
        for kind in ["principal", "label", "mob"] {
            let fx = fixture_in(&realm);
            fx.mobs.enroll("crew", "scout", &SessionId::new());
            let clock = SetClock::at(Utc::now());
            let adapter = fx.adapter_observing_at(&clock);
            let host = fx.start(&adapter);
            let waiter = SessionId::new();
            let item = fx
                .item_claimed_by(
                    "report its holder runs late on",
                    json!({ "kind": kind, "id": "scout" }),
                )
                .await;
            let far = Utc::now() + chrono::Duration::hours(1);
            let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
            host.shutdown().await;
            let key = holders_key(&wait_id);
            let late =
                may_end_at(&stored_in(&fx, &realm, &wait_id).await) + chrono::Duration::days(1);
            clock.set(late);
            for pass_name in ["the pass that times the wait out", "a later pass"] {
                let pass = adapter
                    .observe_and_deliver_workgraph_wakes(late)
                    .await
                    .expect("the adapter serves waits");
                assert_eq!(
                    owed_under(&pass, &key).reason,
                    WorkWaitWakeOwedReason::NotDeliveredByThisHost,
                    "a {kind} key in realm {realm}, {pass_name}: {pass:?}"
                );
                assert!(
                    pass.ended_undeliverable.is_empty()
                        && pass.ended_owner_not_found.is_empty()
                        && pass.carriers_armed.is_empty()
                        && !pass.owes_a_redrive(),
                    "a {kind} key in realm {realm}, {pass_name}: nothing ends, nothing is armed \
                     and nothing is asked for again: {pass:?}"
                );
            }
            assert_eq!(
                holders_wake(&fx, &realm, &wait_id).await,
                WorkWaitWakeState::Owed
            );
            assert_eq!(
                holders_wake_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await,
                json!("owed"),
                "the waiter still reads the wake of a {kind} holder as owed, in realm {realm}"
            );
            assert!(
                fx.mobs.asked().is_empty() && fx.mobs.delivered().is_empty(),
                "a {kind} key names no member, in realm {realm}"
            );
        }
    }
}

/// Outside a fired occurrence a holder named by a plain name in a mob's
/// realm is a possible member: its wake waits for the wait's carrier, the
/// carrier is armed, the mob host is asked nothing and the wait is told
/// nothing. The pass here observes three days after the wait's deadline,
/// inside the age. Inside the carrier's occurrence the name is resolved and
/// its member is woken once.
#[tokio::test]
async fn outside_a_fired_occurrence_a_plain_named_holder_waits_for_the_carrier_and_the_wait_is_told_nothing()
 {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("scout"))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);

    let late = stored_in(&fx, &realm, &wait_id).await.deadline_at + chrono::Duration::days(3);
    clock.set(late);
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    assert!(
        pass.ended_undeliverable.is_empty() && pass.ended_owner_not_found.is_empty(),
        "the wait is told nothing outside an occurrence: {pass:?}"
    );
    assert_eq!(
        owed_under(&pass, &key).reason,
        WorkWaitWakeOwedReason::AwaitsCarrier,
        "the holder's wake waits for the carrier: {pass:?}"
    );
    assert_eq!(pass.awaiting_carrier, 1, "{pass:?}");
    assert_eq!(
        pass.carriers_armed.len(),
        1,
        "the wait's carrier is armed: {pass:?}"
    );
    assert!(
        fx.mobs.asked().is_empty() && fx.mobs.attempts().is_empty(),
        "the mob host is asked nothing outside an occurrence: {:?}",
        fx.mobs.asked()
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed
    );

    let carried = an_occurrence_of_the_one_carrier(&fx).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.delivered, vec![key.clone()], "{pass:?}");
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, key);
    assert_eq!(
        delivered[0].carrier_schedule,
        carried.schedule_id.to_string()
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
}

/// Control: a holder named by its member owner key is woken once at the
/// deadline, in the realm of its own mob.
#[tokio::test]
async fn a_holder_named_by_its_member_key_is_woken_once_at_the_deadline_in_the_realm_of_its_mob() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    let (_waiter, wait_id, _fired) = a_wait_that_timed_out_on_an_item_held_by(
        &fx,
        &adapter,
        &realm,
        member_key("crew", "scout"),
    )
    .await;

    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
}

/// The owner key of the member `member` of the mob `mob`, as a claim under
/// it writes it.
pub(super) fn member_key(mob: &str, member: &str) -> Value {
    let key = WorkOwnerKey::mob_agent(mob, member).expect("member key");
    json!({ "kind": "agent", "id": key.id })
}

/// The row of the wait `wait_id` as the waiting session reads it through the
/// status tool an agent is given, without what is this wait's alone: its
/// ids and its times.
pub(super) async fn the_wait_as_the_waiter_reads_it(
    fx: &Fixture,
    waiter: &SessionId,
    wait_id: &str,
) -> Value {
    let read = dispatched(
        &fx.tools_of_session(waiter),
        "workgraph_wait_status",
        json!({ "wait_id": wait_id }),
    )
    .await;
    let rows = read["waits"].as_array().expect("the waits of the answer");
    assert_eq!(rows.len(), 1, "the waiter reads its one wait: {read}");
    let mut row = rows[0].clone();
    if let Some(members) = row.as_object_mut() {
        for of_this_wait in [
            "wait_id",
            "item_id",
            "deadline_at",
            "created_at",
            "ended_at",
        ] {
            members.remove(of_this_wait);
        }
    }
    row
}

/// What can be read of the wake a holder named by a member owner key is
/// owed outside the realm of its mob: by the wait's waiter, and in a host's
/// pass.
#[derive(Debug, PartialEq, Eq)]
struct OutsideTheRealmOfItsMob {
    /// The wake as a pass before the time it may end at leaves it: the kind
    /// of its recipient, the reason and the words.
    left_owed: (WorkWaitWakeTargetKind, WorkWaitWakeOwedReason, String),
    /// The wait as its waiter reads it then.
    read_before_the_age: Value,
    /// The wake ended as undeliverable in the pass at that time, and under
    /// no other name.
    ended_as_undeliverable: bool,
    /// The wait as its waiter reads it after that pass.
    read_after_the_age: Value,
    /// Whether a mob host was asked anything, or to deliver.
    a_mob_host_was_asked: bool,
    /// How many members were woken.
    members_woken: usize,
}

/// A session waits, an hour ahead, on an item the member `scout` of the mob
/// `crew` holds under its member owner key, in `realm`, which is not the
/// realm of that mob, and the host stops. A pass four seconds before the
/// time the wake may end at times the wait out; a pass at that time follows.
/// With `seated` the mob holds the member; without, no mob holds anybody of
/// that name.
async fn a_member_key_holder_outside_the_realm_of_its_mob(
    realm: &str,
    seated: bool,
) -> OutsideTheRealmOfItsMob {
    let fx = fixture_in(realm);
    if seated {
        fx.mobs.enroll("crew", "scout", &SessionId::new());
    }
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by(
            "report its holder runs late on",
            member_key("crew", "scout"),
        )
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let ends_at = may_end_at(&stored_in(&fx, realm, &wait_id).await);

    let early = ends_at - chrono::Duration::seconds(4);
    clock.set(early);
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let owed = owed_under(&pass, &key);
    let left_owed = (owed.recipient, owed.reason, owed.detail.clone());
    let read_before_the_age = the_wait_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await;

    clock.set(ends_at);
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    OutsideTheRealmOfItsMob {
        left_owed,
        read_before_the_age,
        ended_as_undeliverable: pass.ended_undeliverable == vec![key]
            && pass.ended_owner_not_found.is_empty()
            && pass.delivered.is_empty()
            && pass.still_owed.is_empty(),
        read_after_the_age: the_wait_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await,
        a_mob_host_was_asked: !fx.mobs.asked().is_empty() || !fx.mobs.attempts().is_empty(),
        members_woken: fx.mobs.delivered().len(),
    }
}

/// A holder named by its member owner key is woken only in the realm of its
/// own mob. In the realm of another mob, and in a realm that is no mob's,
/// this host delivers its wake to nobody: the key and the realm decide, and
/// no mob host is asked. The wait is told, the wake stays owed until the
/// wait's deadline plus the fixed age and then ends as undeliverable, and
/// the waiter reads that. The mob holds the member all the while.
#[tokio::test]
async fn a_holder_named_by_its_member_key_is_not_woken_outside_the_realm_of_its_mob() {
    for realm in [realm_of("patrol"), REALM.to_string()] {
        let found = a_member_key_holder_outside_the_realm_of_its_mob(&realm, true).await;
        assert_eq!(
            (found.left_owed.0, found.left_owed.1),
            (
                WorkWaitWakeTargetKind::MobAgentOwner,
                WorkWaitWakeOwedReason::NoMemberWokenHere
            ),
            "in realm {realm}, before the age the wake is left owed as one this host delivers \
             to nobody: {found:?}"
        );
        assert_eq!(
            found.read_before_the_age["owner_wake"],
            json!("owed"),
            "in realm {realm}: {found:?}"
        );
        assert!(
            found.ended_as_undeliverable,
            "in realm {realm}, the wake ends as undeliverable at the age: {found:?}"
        );
        assert_eq!(
            found.read_after_the_age["owner_wake"],
            json!("undeliverable"),
            "in realm {realm}, the waiter reads that the holder was not woken: {found:?}"
        );
        assert!(
            !found.a_mob_host_was_asked && found.members_woken == 0,
            "in realm {realm}, no mob host is asked and no member is woken: {found:?}"
        );
    }
}

/// Outside the realm of its mob, what can be read of the wake of a holder
/// named by a member owner key is the same whether the mob holds a member
/// of that name or nobody does: the waiter's reads and the pass's words are
/// equal, in the realm of another mob as in a realm that is no mob's. No
/// roster is read for the decision.
#[tokio::test]
async fn outside_the_realm_of_its_mob_a_member_key_reads_the_same_for_a_member_and_for_nobody() {
    let mut words = Vec::new();
    for realm in [realm_of("patrol"), REALM.to_string()] {
        let seated = a_member_key_holder_outside_the_realm_of_its_mob(&realm, true).await;
        let nobody = a_member_key_holder_outside_the_realm_of_its_mob(&realm, false).await;
        assert_eq!(
            seated, nobody,
            "in realm {realm}, a member the mob holds and a name nobody holds read the same"
        );
        assert_eq!(
            seated.left_owed.1,
            WorkWaitWakeOwedReason::NoMemberWokenHere,
            "in realm {realm}: {seated:?}"
        );
        words.push(seated.left_owed.2);
    }
    assert_eq!(
        words[0], words[1],
        "one text for the realm of another mob and for a realm that is no mob's"
    );
}

/// What the host of the order row answers about the members of its mob:
/// each is seated in the one seat, and an offer to one applies.
struct SeatedMembers {
    seat: crate::WorkMemberSeat,
    members: Vec<WorkOwnerKey>,
}

#[async_trait]
impl crate::WorkOrderHostFacts for SeatedMembers {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        self.members.contains(key).then_some(self.seat).into()
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> crate::WorkOfferApplyFact {
        if self.members.contains(key) {
            crate::WorkOfferApplyFact::NotDeclared
        } else {
            crate::WorkOfferApplyFact::NotApplied
        }
    }

    async fn exchange_generation(
        &self,
        _exchange: &crate::WorkExchangeId,
        _usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        crate::WorkExchangeAnswer::NotDeclared
    }

    async fn seat_end(
        &self,
        key: &WorkOwnerKey,
        seat: crate::WorkMemberSeat,
    ) -> crate::WorkSeatEndFact {
        if self.members.contains(key) && seat == self.seat {
            crate::WorkSeatEndFact::Stands
        } else {
            crate::WorkSeatEndFact::CannotTell
        }
    }

    fn commit_while_current(
        &self,
        _answers: &[crate::WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        commit();
        true.into()
    }
}

/// The holder of an item that an accepted work order assigned is woken as
/// before. A member of a mob accepts an order another member of its mob
/// offered it: the accept creates the item in the graph it is made in, the
/// realm of their mob, and claims it for the acceptor under its member owner
/// key. A session waits on that item and the wait's deadline passes: the
/// acceptor is woken once, as the holder of an item of its own mob's realm.
#[tokio::test]
async fn the_holder_of_an_item_an_accepted_order_assigned_is_woken_once_at_the_deadline() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scouts_session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scouts_session);
    let guide = WorkOwnerKey::mob_agent("crew", "guide").expect("member key");
    let scout = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let seat = crate::WorkMemberSeat::new(
        "0190a7c8-1111-4222-8333-444455556666"
            .parse()
            .expect("a mob incarnation"),
        1,
    );
    let facts: Arc<dyn crate::WorkOrderHostFacts> = Arc::new(SeatedMembers {
        seat,
        members: vec![guide.clone(), scout.clone()],
    });
    let service_of = |member: &WorkOwnerKey| {
        fx.wg
            .clone()
            .bound_to(crate::WorkActor::mob_member(member.clone(), seat).expect("a member actor"))
            .with_order_host_facts(Arc::clone(&facts))
    };
    let input_key = |text: &str| crate::WorkAdmissionKey::new(text).expect("an input key");
    let committed =
        |step: &str, outcome: Result<crate::WorkOrderOutcome, crate::WorkOrderError>| match outcome
        {
            Ok(crate::WorkOrderOutcome::Committed { receipt, .. }) => receipt,
            other => panic!("{step}: expected a committed step, got {other:?}"),
        };

    let offered = committed(
        "the guide's offer to the scout",
        service_of(&guide)
            .offer_order(
                crate::OfferWorkOrderRequest::assign(
                    crate::WorkOrderDesignation::local(scout.clone()),
                    crate::ProposedWorkItem::new("report the order assigns"),
                ),
                input_key("offer-1"),
            )
            .await,
    );
    let accepted = committed(
        "the scout's accept",
        service_of(&scout)
            .order_input(
                crate::WorkOrderInputRequest::new(
                    offered.order_id.clone(),
                    offered.order_version,
                    crate::WorkOrderInput::accept(),
                ),
                input_key("accept-1"),
            )
            .await,
    );
    let item_id = accepted
        .item
        .as_ref()
        .expect("the accept made the ordered item")
        .item_id
        .clone();
    let ordered = serde_json::to_value(
        fx.wg
            .get(None, None, item_id)
            .await
            .expect("the ordered item is read"),
    )
    .expect("the ordered item as JSON");
    assert_eq!(
        (&ordered["realm_id"], &ordered["owner"]["key"]),
        (&json!(realm), &json!({ "kind": "agent", "id": scout.id })),
        "the accept made the item in the realm of the acceptor's mob and claimed it under the \
         acceptor's member owner key: {ordered}"
    );

    let (_waiter, wait_id, _fired) =
        a_wait_that_timed_out_on(&fx, &adapter, &realm, &ordered).await;
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the holder of the ordered item is woken once: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scouts_session);
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
}

/// Control: a holder that is a session is woken once at the deadline, in the
/// realm of a mob as in any other.
#[tokio::test]
async fn a_holder_that_is_a_session_is_woken_once_at_the_deadline_in_a_mobs_realm() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let holder = SessionId::new();
    let (waiter, wait_id, _fired) =
        a_wait_that_timed_out_on_an_item_held_by(&fx, &adapter, &realm, session_owner(&holder))
            .await;

    let woken = fx.sessions.delivered();
    assert_eq!(woken.len(), 2, "{woken:?}");
    for (session, recipient) in [(&waiter, "waiter"), (&holder, "owner")] {
        let wake = woken
            .iter()
            .find(|wake| wake.session_id == *session)
            .unwrap_or_else(|| panic!("the {recipient} is woken: {woken:?}"));
        assert_eq!(wake.key, format!("workgraph-wait:{wait_id}:{recipient}"));
    }
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
    assert!(fx.mobs.asked().is_empty(), "no mob host is asked");
}

/// A mob host that holds the mob and cannot read its membership now is asked
/// again, as a member that cannot be woken now is: the wait's carrier is
/// armed again after the host's pause, and its occurrence asks once more.
/// When the mob host can read its membership the holder is woken once, and
/// one carrier carried every ask.
#[tokio::test]
async fn a_mob_host_that_cannot_read_its_membership_now_is_asked_again_until_it_names_the_holder() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    fx.mobs.membership_unread.store(true, Ordering::SeqCst);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("scout"))
        .await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);

    until("the mob host is asked again, by the host itself", || {
        fx.mobs.asked_for(ASKED_NAMING) >= 3
    })
    .await;
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed,
        "the wake stays owed while the membership cannot be read"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody is woken meanwhile");
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "no delivery is asked for a name no member is named for yet"
    );

    fx.mobs.membership_unread.store(false, Ordering::SeqCst);
    until("the holder is woken", || !fx.mobs.delivered().is_empty()).await;
    for _ in 0..1500 {
        if holders_wake(&fx, &realm, &wait_id).await == WorkWaitWakeState::Delivered {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
    fx.until_no_carrier_is_live().await;
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the holder is woken once: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        fx.carriers_ever().await.len(),
        1,
        "one carrier carried every ask"
    );
    host.shutdown().await;
}

/// A member seated under the holder's name after the mob host answered that
/// the name names no member is woken by the next occurrence that asks: the
/// wait was told, and nothing ended before the age.
#[tokio::test]
async fn a_member_seated_under_the_name_later_is_woken_by_the_next_occurrence_that_asks() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("ranger"))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);

    let early = may_end_at(&stored_in(&fx, &realm, &wait_id).await) - chrono::Duration::hours(1);
    clock.set(early);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let carried = an_occurrence_of_the_one_carrier(&fx).await;

    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        owed_under(&pass, &key).reason,
        WorkWaitWakeOwedReason::NoMemberWokenHere,
        "no member is named: {pass:?}"
    );
    assert!(pass.ended_undeliverable.is_empty(), "{pass:?}");
    assert!(
        !pass.owes_a_redrive(),
        "a name that names no member is not asked for again after a pause: {pass:?}"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody is woken");

    let ranger = SessionId::new();
    fx.mobs.enroll("crew", "ranger", &ranger);
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.delivered, vec![key.clone()], "{pass:?}");
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, ranger);
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
}

/// A wait in the realm of a mob no host holds: the mob host states no fact
/// about the name and, asked, that it does not hold the mob. Before the age
/// the wake is left to age as a member's wake of such a mob is. At the age
/// no host is asked for a holder named by a name alone: the wake ends as
/// undeliverable, as every such holder's does, and no delivery was asked.
#[tokio::test]
async fn a_plain_named_holder_in_the_realm_of_a_mob_no_host_holds_ends_as_undeliverable_at_the_age()
{
    let realm = realm_of("elsewhere");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("scout"))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let ends_at = may_end_at(&stored_in(&fx, &realm, &wait_id).await);

    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let carried = an_occurrence_of_the_one_carrier(&fx).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        owed_under(&pass, &key).reason,
        WorkWaitWakeOwedReason::RecipientMobUnknown,
        "{pass:?}"
    );
    assert!(
        pass.ended_owner_not_found.is_empty() && pass.ended_undeliverable.is_empty(),
        "too early: {pass:?}"
    );

    clock.set(ends_at);
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.ended_undeliverable, vec![key], "{pass:?}");
    assert!(pass.ended_owner_not_found.is_empty(), "{pass:?}");
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Undeliverable
    );
    assert_eq!(
        (
            fx.mobs.asked_for(ASKED_NAMING),
            fx.mobs.asked_for(ASKED_HOLDING),
            fx.mobs.asked_for(ASKED_DELIVERY),
        ),
        (1, 1, 0),
        "the occurrence before the age asks which member is named, then whether the mob is \
         held; at the age nothing is asked; never a delivery: {:?}",
        fx.mobs.asked()
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody was woken");
}

/// The question whether a mob is held carries nothing of the wake. A mob
/// host that states no fact about a holder's name is asked whether it holds
/// the mob of the wait's realm. No member is known then whom the name would
/// name, so nobody has been judged. The request is an identity target,
/// which has an action, and the action of this question is fixed words that
/// name nothing: neither the item nor the wait. The answer says whether the
/// mob is held and nothing is read back of the action.
#[tokio::test]
async fn the_question_whether_a_mob_is_held_for_a_holders_name_carries_nothing_of_the_wake() {
    use meerkat_workgraph::WorkItemId;

    let realm = realm_of("elsewhere");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("scout"))
        .await;
    let item_id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("an item id");
    let item_id = item_id.to_string();
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let early = may_end_at(&stored_in(&fx, &realm, &wait_id).await) - chrono::Duration::hours(1);

    clock.set(early);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let carried = an_occurrence_of_the_one_carrier(&fx).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        owed_under(&pass, &key).reason,
        WorkWaitWakeOwedReason::RecipientMobUnknown,
        "{pass:?}"
    );

    let asked = fx.mobs.holding_question_actions();
    assert_eq!(
        asked.len(),
        1,
        "the mob host is asked once whether it holds the mob: {asked:?}"
    );
    let naming: Vec<&String> = asked
        .iter()
        .filter(|action| action.contains(&item_id) || action.contains(&wait_id))
        .collect();
    assert!(
        naming.is_empty(),
        "the question whether the mob is held carried the item's id or the wait's: {naming:?}"
    );
}

/// A mob host that wraps another and passes on neither the question which
/// member a name names nor whether it holds a mob states no fact. Inside
/// the age the wake of a holder named by its name stays owed with a reason
/// that does not age: nothing ends it, the wait is told nothing, no carrier
/// is armed for an age and no redrive is owed. Once the wait's deadline plus
/// the age has passed, a holder named by a name alone is woken by no host:
/// the next pass ends the wake as undeliverable. The host under the wrapper
/// is asked nothing, and nobody is woken.
#[tokio::test]
async fn a_mob_host_that_does_not_say_which_member_is_named_keeps_the_wake_owed_until_the_age() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(ForwardingMobHost {
        inner: fx.mobs.clone(),
    });
    let adapter = Arc::new(
        SharedScheduleTargetAdapter::new(fx.schedules.clone(), session_host, mob_host)
            .with_workgraph_waits_observed_by(Arc::clone(&fx.wg_store), clock.source()),
    );
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("scout"))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let ends_at = may_end_at(&stored_in(&fx, &realm, &wait_id).await);

    let inside = ends_at - chrono::Duration::hours(1);
    clock.set(inside);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(inside)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let carried = an_occurrence_of_the_one_carrier(&fx).await;
    for pass_name in ["the first occurrence", "a later occurrence"] {
        let pass = adapter
            .deliver_owed_workgraph_wakes_within(&carried)
            .await
            .expect("the adapter serves waits");
        assert!(
            pass.ended_owner_not_found.is_empty()
                && pass.ended_undeliverable.is_empty()
                && pass.delivered.is_empty(),
            "{pass_name} ends nothing: {pass:?}"
        );
        assert_eq!(
            owed_under(&pass, &key).reason,
            WorkWaitWakeOwedReason::RecipientMobUnanswered,
            "{pass_name}: {pass:?}"
        );
        assert!(!pass.owes_a_redrive(), "{pass_name}: {pass:?}");
    }
    let outside = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        outside.ended_undeliverable.is_empty()
            && outside.ended_owner_not_found.is_empty()
            && outside.carriers_armed.is_empty(),
        "a pass outside an occurrence ends nothing and arms nothing for an age: {outside:?}"
    );
    assert_eq!(
        owed_under(&outside, &key).reason,
        WorkWaitWakeOwedReason::RecipientMobUnanswered
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed
    );

    // The age passes: no host is asked for a holder named by a name alone.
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
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Undeliverable
    );
    assert!(
        fx.mobs.asked().is_empty(),
        "the wrapper passes no question on: {:?}",
        fx.mobs.asked()
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody was woken");
}

/// What a mob host answers about a holder's name reaches no log line beside
/// the mob's name or the holder's. The pass inside a fired occurrence that
/// leaves the wake owed, for a name that names no member and for a mob host
/// that states no fact about the name, reports the wake under its own key
/// with its reason. The holder's name is in no line of the pass's log, and
/// the mob's name is in no line that names the wake.
#[tokio::test]
async fn the_log_of_a_plain_named_holders_wake_left_owed_names_neither_the_mob_nor_the_name() {
    const MOB: &str = "mob-zebra-417";
    const NAME: &str = "member-quokka-938";
    for (host_says, held, reason) in [
        (
            "the name names no member",
            true,
            WorkWaitWakeOwedReason::NoMemberWokenHere,
        ),
        (
            "it does not hold the mob",
            false,
            WorkWaitWakeOwedReason::RecipientMobUnknown,
        ),
    ] {
        let realm = realm_of(MOB);
        let fx = fixture_in(&realm);
        let clock = SetClock::at(Utc::now());
        let adapter = fx.adapter_observing_at(&clock);
        let host = fx.start(&adapter);
        if held {
            fx.mobs.enroll(MOB, "another-member", &SessionId::new());
        }
        let waiter = SessionId::new();
        let item = fx
            .item_claimed_by("report its holder runs late on", agent_named(NAME))
            .await;
        let far = Utc::now() + chrono::Duration::hours(1);
        let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
        host.shutdown().await;
        let key = holders_key(&wait_id);
        let early =
            may_end_at(&stored_in(&fx, &realm, &wait_id).await) - chrono::Duration::hours(1);
        clock.set(early);
        adapter
            .observe_and_deliver_workgraph_wakes(early)
            .await
            .expect("the adapter serves waits");
        let carried = an_occurrence_of_the_one_carrier(&fx).await;

        let (pass, log) =
            super::mob_holding_rows::log_of(adapter.deliver_owed_workgraph_wakes_within(&carried))
                .await;
        let pass = pass.expect("the adapter serves waits");
        assert_eq!(
            owed_under(&pass, &key).reason,
            reason,
            "{host_says}: {pass:?}"
        );
        assert!(
            pass.reported.contains(&key),
            "{host_says}: the wake is reported: {pass:?}"
        );
        let about_the_wake: Vec<&str> = log.lines().filter(|line| line.contains(&key)).collect();
        assert!(
            !about_the_wake.is_empty(),
            "{host_says}: the log names the wake: {log}"
        );
        assert!(
            !log.contains(NAME),
            "{host_says}: no line of the log holds the holder's name: {log}"
        );
        assert!(
            about_the_wake.iter().all(|line| !line.contains(MOB)),
            "{host_says}: no line about the wake names the mob: {about_the_wake:?}"
        );
    }
}

/// What a mob host's delivery answers about the member a holder's name names
/// reaches no detail of a pass and no log line: for a resolved name the pass
/// writes fixed words of its own. The mob host of this row names the mob and
/// the member in each answer: a lane that refuses the delivery, and a lane
/// that finds no target. Neither the holder's name, which is the member's id
/// here, nor the mob's name is in a detail the pass leaves the wake owed
/// with, and neither is in a line of the log about the wake.
#[tokio::test]
async fn the_log_of_a_resolved_holders_wake_holds_nothing_the_mob_host_answered() {
    const MOB: &str = "mob-zebra-417";
    const NAME: &str = "member-quokka-938";
    for the_lane in ["refuses the delivery", "finds no target"] {
        let realm = realm_of(MOB);
        let fx = fixture_in(&realm);
        let clock = SetClock::at(Utc::now());
        let adapter = fx.adapter_observing_at(&clock);
        let host = fx.start(&adapter);
        let member = SessionId::new();
        fx.mobs.enroll(MOB, NAME, &member);
        if the_lane == "refuses the delivery" {
            *fx.mobs.refuse_with.lock().expect("refusal") =
                Some(DeliveryFailureReason::RuntimeRejected);
        } else {
            // The roster holds the member and its retirement is recorded.
            fx.mobs.remove(MOB, NAME);
            fx.mobs.enroll(MOB, NAME, &member);
        }
        let waiter = SessionId::new();
        let item = fx
            .item_claimed_by("report its holder runs late on", agent_named(NAME))
            .await;
        let far = Utc::now() + chrono::Duration::hours(1);
        let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
        host.shutdown().await;
        let key = holders_key(&wait_id);
        let early =
            may_end_at(&stored_in(&fx, &realm, &wait_id).await) - chrono::Duration::hours(1);
        clock.set(early);
        adapter
            .observe_and_deliver_workgraph_wakes(early)
            .await
            .expect("the adapter serves waits");
        let carried = an_occurrence_of_the_one_carrier(&fx).await;

        let (pass, log) =
            super::mob_holding_rows::log_of(adapter.deliver_owed_workgraph_wakes_within(&carried))
                .await;
        let pass = pass.expect("the adapter serves waits");
        assert_eq!(
            fx.mobs.asked(),
            vec![ASKED_NAMING, ASKED_HOLDING, ASKED_DELIVERY],
            "a lane that {the_lane}: the name was resolved and the delivery asked"
        );
        let about_the_wake: Vec<&str> = log.lines().filter(|line| line.contains(&key)).collect();
        if the_lane == "refuses the delivery" {
            assert_eq!(
                owed_under(&pass, &key).reason,
                WorkWaitWakeOwedReason::NotWakeableNow,
                "a lane that {the_lane}: {pass:?}"
            );
        } else {
            assert_eq!(
                pass.ended_undeliverable,
                vec![key.clone()],
                "a lane that {the_lane}: {pass:?}"
            );
            assert!(
                !about_the_wake.is_empty(),
                "a lane that {the_lane}: the log names the wake: {log}"
            );
        }
        let details: Vec<&str> = pass
            .still_owed
            .iter()
            .filter(|owed| owed.wake_key == key)
            .map(|owed| owed.detail.as_str())
            .collect();
        assert!(
            details
                .iter()
                .all(|detail| !detail.contains(NAME) && !detail.contains(MOB)),
            "a lane that {the_lane}: no detail of the pass holds the member's id or the mob: \
             {details:?}"
        );
        assert!(
            !log.contains(NAME),
            "a lane that {the_lane}: no line of the log holds the member's id: {log}"
        );
        assert!(
            about_the_wake.iter().all(|line| !line.contains(MOB)),
            "a lane that {the_lane}: no line about the wake names the mob: {about_the_wake:?}"
        );
    }
}

/// The mob host is asked again for a name it answered names no member only
/// by an occurrence of the wait's own schedules. Two waits are owed in one
/// store: one on an item held under a name no member has, and one whose
/// timer fires later. The first wait's carrier asks the mob host once. A
/// fired occurrence of the other wait's timer leaves the first wait's wake as
/// it was found and asks nothing: a mob that is stored and not loaded is not
/// loaded again for a name it does not hold. The first wait's own carrier
/// asks again.
#[tokio::test]
async fn an_occurrence_of_another_waits_schedule_does_not_ask_again_for_a_name_that_names_no_member()
 {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("ranger"))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    // Another wait of the same store, which stays waiting: its timer is the
    // other schedule.
    let other_item = fx.open_item("report somebody else waits for").await;
    let later = Utc::now() + chrono::Duration::days(30);
    let other = open_wait(&fx.tools_of_session(&SessionId::new()), &other_item, later).await;
    host.shutdown().await;
    let key = holders_key(&wait_id);

    let early = may_end_at(&stored_in(&fx, &realm, &wait_id).await) - chrono::Duration::hours(1);
    clock.set(early);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let own = an_occurrence_of_the_one_carrier(&fx).await;
    let others = Occurrence::planned_from_schedule(
        &fx.schedules
            .get(&meerkat_schedule::ScheduleId::parse(&timer_of(&other)).expect("timer id"))
            .await
            .expect("the other wait's timer is stored"),
        meerkat_schedule::OccurrenceOrdinal(0),
        Utc::now(),
    )
    .expect("an occurrence of the other wait's timer");

    let mut asked = Vec::new();
    for (occurrence, whose) in [
        (&own, "the wait's own carrier"),
        (&others, "another wait's timer"),
        (&others, "another wait's timer, again"),
        (&own, "the wait's own carrier, again"),
    ] {
        let pass = adapter
            .deliver_owed_workgraph_wakes_within(occurrence)
            .await
            .expect("the adapter serves waits");
        assert_eq!(
            owed_under(&pass, &key).reason,
            WorkWaitWakeOwedReason::NoMemberWokenHere,
            "{whose}: {pass:?}"
        );
        assert!(
            pass.ended_undeliverable.is_empty() && !pass.owes_a_redrive(),
            "{whose}: nothing ends before the age and nothing is redriven: {pass:?}"
        );
        asked.push(fx.mobs.asked_for(ASKED_NAMING));
    }
    assert_eq!(
        asked,
        [1, 1, 1, 2],
        "how often the mob host was asked which member the name names, after each occurrence"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody was woken");
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed
    );
}

// ---- A holder named by a name alone is woken only within the age ----

/// Wakes that are already owed when a host starts are treated by the same
/// rule as every other: a holder named by a name alone is woken only where
/// the host can name it before the wait's deadline plus the fixed age has
/// passed. Two waits of one store are owed a wake to the same holder, a
/// member its mob holds; one deadline is more than the age ago, the other
/// three days ago. The host's first pass ends the old wake as
/// undeliverable: no mob host is asked for it, no carrier is armed for it,
/// and its waiter reads that the holder was not woken. The young wake waits
/// for its carrier, and the member is woken once inside that occurrence.
#[tokio::test]
async fn wakes_owed_to_a_plain_named_holder_when_a_host_starts_end_past_the_age_and_are_delivered_inside_it()
 {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    let waiter = SessionId::new();
    let mut waits = Vec::new();
    for (title, deadline_after) in [
        (
            "report its holder ran late on long ago",
            chrono::Duration::hours(1),
        ),
        (
            "report its holder ran late on lately",
            chrono::Duration::hours(1) + chrono::Duration::days(5),
        ),
    ] {
        let item = fx.item_claimed_by(title, agent_named("scout")).await;
        let deadline = Utc::now() + deadline_after;
        waits.push(wait_id_of(
            &open_wait(&fx.tools_of_session(&waiter), &item, deadline).await,
        ));
    }
    host.shutdown().await;
    let (old, young) = (holders_key(&waits[0]), holders_key(&waits[1]));

    // Three days after the later deadline, and so eight after the earlier.
    let start = stored_in(&fx, &realm, &waits[1]).await.deadline_at + chrono::Duration::days(3);
    clock.set(start);
    let first = adapter
        .observe_and_deliver_workgraph_wakes(start)
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        first.ended_undeliverable,
        vec![old],
        "the wake whose age has passed ends in the first pass: {first:?}"
    );
    assert_eq!(
        owed_under(&first, &young).reason,
        WorkWaitWakeOwedReason::AwaitsCarrier,
        "the wake inside the age waits for its carrier: {first:?}"
    );
    assert_eq!(
        first.carriers_armed.len(),
        1,
        "one carrier is armed, for the wake inside the age: {first:?}"
    );
    assert!(
        fx.mobs.asked().is_empty() && fx.mobs.attempts().is_empty(),
        "no mob host is asked for a wake whose age has passed: {:?}",
        fx.mobs.asked()
    );
    assert_eq!(
        holders_wake_as_the_waiter_reads_it(&fx, &waiter, &waits[0]).await,
        json!("undeliverable"),
        "the waiter reads that the holder was not woken"
    );

    let carried = an_occurrence_of_the_one_carrier(&fx).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.delivered, vec![young.clone()], "{pass:?}");
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the holder is woken once, for the wake inside the age: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, young);
    assert_eq!(
        (
            holders_wake(&fx, &realm, &waits[0]).await,
            holders_wake(&fx, &realm, &waits[1]).await,
        ),
        (
            WorkWaitWakeState::Undeliverable,
            WorkWaitWakeState::Delivered
        )
    );
}

/// What became of the wake of a holder named by a name alone whose mob could
/// not be read at the wait's deadline, once the mob can be read again.
#[derive(Debug, PartialEq, Eq)]
struct AfterTheMobRunsAgain {
    /// While the mob could not be read the wake stayed owed, to be asked for
    /// again, and the wait was told nothing.
    asked_again_meanwhile: bool,
    /// The wake's keys the pass after it delivered and ended as
    /// undeliverable.
    delivered: Vec<String>,
    ended_undeliverable: Vec<String>,
    /// How the wake stands then, and how its waiter reads it.
    stands: WorkWaitWakeState,
    read_by_the_waiter: Value,
    /// How many members were woken.
    members_woken: usize,
    /// How often the mob host was asked which member the name names: once
    /// while it could not read the mob, and after that as the row says.
    asked_which_member: usize,
}

/// A session waits on an item the member `scout` of the mob `crew` holds
/// under its name alone. An hour after the deadline the wait's carrier fires
/// and the mob host cannot read the mob's membership. `later` after the
/// deadline it can, and the carrier's occurrence asks again.
async fn a_plain_named_holder_whose_mob_runs_again(
    later: chrono::Duration,
) -> AfterTheMobRunsAgain {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    fx.mobs.membership_unread.store(true, Ordering::SeqCst);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by("report its holder runs late on", agent_named("scout"))
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let deadline = stored_in(&fx, &realm, &wait_id).await.deadline_at;

    let soon_after = deadline + chrono::Duration::hours(1);
    clock.set(soon_after);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(soon_after)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let carried = an_occurrence_of_the_one_carrier(&fx).await;
    let meanwhile = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    let asked_again_meanwhile = owed_under(&meanwhile, &key).reason
        == WorkWaitWakeOwedReason::NotWakeableNow
        && meanwhile.owes_a_redrive()
        && meanwhile.ended_undeliverable.is_empty()
        && meanwhile.ended_owner_not_found.is_empty();

    // The mob runs again.
    fx.mobs.membership_unread.store(false, Ordering::SeqCst);
    clock.set(deadline + later);
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&carried)
        .await
        .expect("the adapter serves waits");
    AfterTheMobRunsAgain {
        asked_again_meanwhile,
        delivered: pass.delivered.clone(),
        ended_undeliverable: pass.ended_undeliverable.clone(),
        stands: holders_wake(&fx, &realm, &wait_id).await,
        read_by_the_waiter: holders_wake_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await,
        members_woken: fx.mobs.delivered().len(),
        asked_which_member: fx.mobs.asked_for(ASKED_NAMING),
    }
    .with_keys_named(&key)
}

impl AfterTheMobRunsAgain {
    /// The same with the wake's key written as `the holder's wake`, so two
    /// rows of different waits compare.
    fn with_keys_named(mut self, key: &str) -> Self {
        for keys in [&mut self.delivered, &mut self.ended_undeliverable] {
            for named in keys.iter_mut() {
                if named == key {
                    *named = "the holder's wake".to_string();
                }
            }
        }
        self
    }
}

/// A mob that could not be read at the deadline and runs again three days
/// after it: the holder named by a name alone is inside the age, the mob
/// host names its member, and the member is woken once.
#[tokio::test]
async fn a_plain_named_holder_whose_mob_runs_again_inside_the_age_is_woken_once() {
    assert_eq!(
        a_plain_named_holder_whose_mob_runs_again(chrono::Duration::days(3)).await,
        AfterTheMobRunsAgain {
            asked_again_meanwhile: true,
            delivered: vec!["the holder's wake".to_string()],
            ended_undeliverable: Vec::new(),
            stands: WorkWaitWakeState::Delivered,
            read_by_the_waiter: json!("delivered"),
            members_woken: 1,
            asked_which_member: 2,
        }
    );
}

/// The same mob runs again thirty days after the deadline: the age has
/// passed, so the holder named by a name alone is not woken. No mob host is
/// asked again, the wait is told, the wake ends as undeliverable and the
/// waiter reads that. A member named by its member owner key has no such
/// limit.
#[tokio::test]
async fn a_plain_named_holder_whose_mob_runs_again_past_the_age_is_not_woken() {
    assert_eq!(
        a_plain_named_holder_whose_mob_runs_again(chrono::Duration::days(30)).await,
        AfterTheMobRunsAgain {
            asked_again_meanwhile: true,
            delivered: Vec::new(),
            ended_undeliverable: vec!["the holder's wake".to_string()],
            stands: WorkWaitWakeState::Undeliverable,
            read_by_the_waiter: json!("undeliverable"),
            members_woken: 0,
            asked_which_member: 1,
        }
    );
}

/// The schedule mandate gate comes before the question which member a
/// holder's name names. Two sessions wait, under a host that binds the agent
/// its service commissions for, on items a member of the realm's mob holds
/// under its name alone. The timer of the first wait is then redefined under
/// another agent's mandate, so the host's gate refuses that wait's wakes;
/// the second wait's timer stands. Outside an occurrence and inside one, the
/// refused holder's wake stays owed with the mandate's reason and the mob
/// host is asked nothing for it: the one question which member the name
/// names, the one whether the mob is held and the one delivery are the
/// passed wake's, whose holder is woken once. Past the wait's deadline plus
/// the age the refused wake is still owed, so its wait was told nothing.
#[tokio::test]
async fn a_plain_named_holders_wake_the_mandate_gate_refuses_asks_the_mob_host_nothing() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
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
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    let far = Utc::now() + chrono::Duration::hours(1);
    let mut waits = Vec::new();
    for title in [
        "report whose timer another agent redefined",
        "report whose timer stands",
    ] {
        let item = fx.item_claimed_by(title, agent_named("scout")).await;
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
    let the_passed_wakes = vec![ASKED_NAMING, ASKED_HOLDING, ASKED_DELIVERY];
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
            vec![(scout, passed)],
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
}

/// A waiter named by a name alone is resolved as a holder is. A raw call
/// names the waiter by an agent key that holds a name alone, in the realm
/// of a mob. The receipt speaks of the key's form, which this host delivers
/// no wake to. When the item closes, the member of that mob the name names
/// is woken once, through the wait's carrier, with the words of a waiter's
/// wake.
#[tokio::test]
async fn a_waiter_named_by_its_plain_name_in_its_mobs_realm_is_woken_once_when_the_item_closes() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    let item = fx.open_item("report a member waits for").await;
    let tools =
        fx.tools_of_owner(serde_json::from_value(agent_named("scout")).expect("an agent key"));
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&tools, &item, far).await;
    let wait_id = wait_id_of(&receipt);
    assert_eq!(
        receipt["waiter_wake"],
        json!("owed_only"),
        "the receipt speaks of the form of the waiter's key: {receipt}"
    );

    fx.close(&item).await;
    until("the waiter is woken", || !fx.mobs.delivered().is_empty()).await;
    for _ in 0..1500 {
        let wait = stored_in(&fx, &realm, &wait_id).await;
        if wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        stored_in(&fx, &realm, &wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Delivered
    );
    fx.until_no_carrier_is_live().await;
    host.shutdown().await;
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the waiter is woken once: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, format!("workgraph-wait:{wait_id}:waiter"));
    assert!(
        delivered[0].prompt.starts_with("Your wait on work item "),
        "the words of a waiter's wake: {:?}",
        delivered[0].prompt
    );
    assert_eq!(
        fx.carriers_ever().await.len(),
        1,
        "one carrier carried the wake"
    );
}

/// The name decides who is woken, and nothing of what the wake says. What a
/// wake says is judged by the audiences the host gives the key the claim
/// wrote, as for every wake, and for a member a name names once more by
/// those the host gives that member under its member owner key, as the
/// member's own tool calls are bound: the member is told what both are
/// given. Whether anything is said is the member's own standing, because
/// the member is the party that is told.
///
/// Three members each hold an item under their names, and each item is then
/// made confidential to an audience. The host gives that audience to the
/// name of the first and not to the member, to the second member and not to
/// its name, and to the third member and its name. The first member is not
/// given the item and is told nothing of it: its mob host is handed no
/// delivery for it, and the pass leaves its wake owed for the reason that
/// the holder is not given the item, in words that name neither the item
/// nor the holder. The second member is given the item and its name is not:
/// it is woken once and told that a wait on the item ended and nothing
/// more, with no cause in the words, the reason `item_not_readable` and no
/// time of the wait's end in the facts. The third is woken once and told
/// the cause.
#[tokio::test]
async fn the_wake_of_a_named_holder_says_what_its_name_and_the_member_are_both_given() {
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
    let name_of = |name: &str| WorkOwnerKey::agent(name).expect("an agent key");
    let member = |name: &str| WorkOwnerKey::mob_agent("crew", name).expect("a member owner key");
    let judging = fx
        .wg
        .clone()
        .with_audience_membership(Arc::new(GivenTheAudience {
            audience: finance.clone(),
            to: vec![
                name_of("scout"),
                member("guide"),
                name_of("clerk"),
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
    for name in ["scout", "guide", "clerk"] {
        let session = SessionId::new();
        fx.mobs.enroll("crew", name, &session);
        let item = fx
            .item_claimed_by(&format!("report {name} runs late on"), agent_named(name))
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
        held.push((name, session, current.id, receipt));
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
            "the wait on the item {name} holds timed out: {:?}",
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
    // and each is told what its name and the member are both given.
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
            .unwrap_or_else(|| panic!("the member named {name} is woken: {delivered:?}"));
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
            "the wake of the holder named {name} is recorded as delivered"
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
         and not to its name, and to the third member and its name"
    );

    // The first holder: its name is given the item, and the member the name
    // names is not. The member is told nothing.
    let (name, _, item_id, receipt) = &held[0];
    let wait_id = wait_id_of(receipt);
    let owed = owed_under(&pass, &holders_key(&wait_id));
    assert_eq!(
        owed.reason,
        WorkWaitWakeOwedReason::HolderNotGivenItem,
        "the wake of the holder named {name}: {owed:?}"
    );
    assert!(
        !owed.detail.contains(&item_id.to_string()) && !owed.detail.contains(name),
        "the words of the pass name neither the item nor the holder: {owed:?}"
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed,
        "the wake of the holder named {name} stays owed until it ends at its age"
    );
}

// ---- What a holder's mob host is handed of an item the holder is not given ----

/// What the stand-in mob host is handed for the holder of an item a session
/// waits on, once the wait's deadline has passed. `scout` of the mob `crew`
/// holds the item under its member owner key, which another caller wrote
/// into its claim, on a store the host opted into named audiences and with
/// no membership source, so the holder belongs to no audience. With
/// `confidential`, the item is made confidential to an audience after the
/// wait is open. The mob takes no delivery until the wait has timed out and
/// the host has stopped; one pass made by hand inside the timer's fired
/// occurrence then delivers what the wait owes. Answers the item's id, what
/// the mob host was handed, and that pass.
async fn handed_to_the_mob_host_of_a_holder(
    confidential: bool,
) -> (String, Vec<MemberDelivery>, WorkWaitDeliveryPass) {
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
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    // The mob takes no delivery yet: the holder's wake is delivered by the
    // pass below and by nothing before it.
    fx.mobs.unavailable.store(true, Ordering::SeqCst);
    let item = fx
        .item_claimed_by(
            "figures its holder runs late on",
            member_key("crew", "scout"),
        )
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
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    (id.to_string(), fx.mobs.delivered(), pass)
}

/// What the host hands a mob's host for the holder of an item the holder is
/// not given holds nothing of the item.
///
/// The host judges the holder and binds a member's wake from the judged
/// wake: its words, and its facts as the last line of the content. That
/// content is all a mob's host is handed, wherever the member runs. For a
/// member placed on another host it crosses to the member's host and is
/// kept in the member's transcript there, where nothing judges it again:
/// what the member is not to be told has to be left out here, before the
/// content is bound. The stand-in mob host records the content it is
/// handed.
///
/// The row lists what of the item that content holds and expects nothing.
/// A holder whose mob host is handed no delivery at all is told nothing,
/// and that is what the host does: the holder is resolved to nobody.
#[tokio::test]
async fn nothing_of_an_item_its_holder_is_not_given_is_handed_to_the_holders_mob_host() {
    let (item_id, handed, pass) = handed_to_the_mob_host_of_a_holder(true).await;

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
        "the mob host of a holder that is not given the item was handed content that holds:\n{}\n\
         the pass: {pass:?}",
        held.join("\n")
    );
}

/// The control of the row above: where the item has no audience, the
/// holder's mob host is handed the whole wake, as in every release: the
/// words of a holder's wake with the item's id, and all the facts. The
/// store is one the host opted into named audiences, so the holder is
/// judged, as a caller of no audience; on a store that keeps no audiences
/// the same content is held by
/// `a_holder_named_by_its_plain_name_in_its_mobs_realm_is_woken_once_at_the_deadline`.
/// Leaving out of the content what a holder is not given changes neither.
#[tokio::test]
async fn without_an_audience_the_holders_mob_host_is_handed_the_whole_wake_as_before() {
    let (item_id, handed, pass) = handed_to_the_mob_host_of_a_holder(false).await;

    let [delivery] = &handed[..] else {
        panic!("the holder's mob host is handed one delivery: {handed:?}; the pass: {pass:?}");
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
        "the facts of a holder that is given the item: {facts}"
    );
}

/// Make the claimed item `item` confidential to the audience `finance`, as
/// a host does with its own reach, and answer the item's id.
async fn made_confidential(fx: &Fixture, item: &Value) -> meerkat_workgraph::WorkItemId {
    use meerkat_workgraph::{WorkAudience, WorkGraphAudienceGrant, WorkItemId};

    let id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("an item id");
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
    id
}

/// Not changed by the holder's rule: a holder of a kind this host delivers
/// no wake to (a principal, a label, a mob) that is not given the item is
/// left as it always was. Its wake stays owed and listed, however old: a
/// pass a day past the wait's deadline plus the age tells the wait nothing,
/// ends nothing and arms no carrier, and no mob host is asked. That is what
/// `a_holder_of_a_kind_no_host_wakes_stays_owed_and_listed_however_old`
/// holds of an item with no audience. That a holder is told nothing of an
/// item it is not given is decided only where this host would go on to wake
/// the holder.
#[tokio::test]
async fn a_holder_of_a_kind_no_host_wakes_and_not_given_the_item_stays_owed_and_listed_however_old()
{
    let realm = realm_of("crew");
    for kind in ["principal", "label", "mob"] {
        let store = MemoryWorkGraphStore::new();
        store
            .opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let fx = fixture_over_in(Arc::new(store), &realm);
        fx.mobs.enroll("crew", "scout", &SessionId::new());
        let clock = SetClock::at(Utc::now());
        let adapter = fx.adapter_observing_at(&clock);
        let host = fx.start(&adapter);
        let waiter = SessionId::new();
        let item = fx
            .item_claimed_by(
                "figures its holder runs late on",
                json!({ "kind": kind, "id": "scout" }),
            )
            .await;
        let far = Utc::now() + chrono::Duration::hours(1);
        let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
        // The item becomes confidential after the wait is open: its holder
        // belongs to no audience, so the holder is not given it.
        made_confidential(&fx, &item).await;
        host.shutdown().await;
        let key = holders_key(&wait_id);
        let late = may_end_at(&stored_in(&fx, &realm, &wait_id).await) + chrono::Duration::days(1);
        clock.set(late);
        for pass_name in ["the pass that times the wait out", "a later pass"] {
            let pass = adapter
                .observe_and_deliver_workgraph_wakes(late)
                .await
                .expect("the adapter serves waits");
            assert_eq!(
                owed_under(&pass, &key).reason,
                WorkWaitWakeOwedReason::NotDeliveredByThisHost,
                "a {kind} key that is not given the item, {pass_name}: {pass:?}"
            );
            assert!(
                pass.ended_undeliverable.is_empty()
                    && pass.ended_owner_not_found.is_empty()
                    && pass.carriers_armed.is_empty()
                    && !pass.owes_a_redrive(),
                "a {kind} key that is not given the item, {pass_name}: nothing ends, nothing is \
                 armed and nothing is asked for again: {pass:?}"
            );
        }
        assert_eq!(
            holders_wake(&fx, &realm, &wait_id).await,
            WorkWaitWakeState::Owed,
            "the wake of a {kind} holder that is not given the item stays owed"
        );
        assert!(
            fx.mobs.asked().is_empty() && fx.mobs.delivered().is_empty(),
            "a {kind} key names no member"
        );
    }
}

/// Not changed by the holder's rule: a holder's name that names no member
/// is treated as it always was where the item has an audience and the name
/// is not given it. What a name is given does not decide whether its holder
/// is woken, so the mob host of the wait's realm is asked, inside the fired
/// occurrence, which member the name names. It names none: nobody is woken,
/// no delivery is asked, and the wake is left owed for the reason that this
/// host wakes no member for the name, to end at its age. Another mob of the
/// host holds a member under the name, and it is not woken.
#[tokio::test]
async fn a_name_that_names_no_member_is_asked_for_and_wakes_nobody_where_it_is_not_given_the_item()
{
    let realm = realm_of("crew");
    let store = MemoryWorkGraphStore::new();
    store
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    let fx = fixture_over_in(Arc::new(store), &realm);
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    fx.mobs.enroll("patrol", "ghost", &SessionId::new());
    let item = fx
        .item_claimed_by("figures its holder runs late on", agent_named("ghost"))
        .await;
    let waiter = SessionId::new();
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);
    // The item becomes confidential after the wait is open: the name
    // belongs to no audience, so the name is not given it.
    made_confidential(&fx, &item).await;
    fx.completed_occurrence_of(&timer_of(&receipt)).await;
    host.shutdown().await;
    let wait = stored_in(&fx, &realm, &wait_id).await;
    assert!(
        matches!(wait.status, WorkWaitStatus::TimedOut { owner: Some(_), .. }),
        "the wait timed out while its item was held: {:?}",
        wait.status
    );

    assert!(
        fx.mobs.asked_for(ASKED_NAMING) >= 1,
        "the mob host of the wait's realm was asked which member the name names: {:?}",
        fx.mobs.asked()
    );
    assert!(
        fx.mobs.asked_for(ASKED_DELIVERY) == 0 && fx.mobs.delivered().is_empty(),
        "nobody is woken and no delivery is asked: {:?}",
        fx.mobs.asked()
    );
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        owed_under(&pass, &holders_key(&wait_id)).reason,
        WorkWaitWakeOwedReason::NoMemberWokenHere,
        "the wake of a name that names no member: {pass:?}"
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed,
        "the wake stays owed until it ends at its age"
    );
}

// ---- A holder named by its member owner key, where the mob's host says whom it wakes as a holder ----

/// What can be read of the wake a holder named by a member owner key is
/// owed in the realm of its mob, where the mob's host answers that it wakes
/// no member as a holder under the key's id: by the wait's waiter, in a
/// host's passes, and by what the mob host was asked.
#[derive(Debug, PartialEq, Eq)]
struct NoHolderUnderTheKey {
    /// The wake as a fired occurrence before the time it may end at leaves
    /// it: the kind of its recipient, the reason and the words.
    left_owed: (WorkWaitWakeTargetKind, WorkWaitWakeOwedReason, String),
    /// Whether that pass ended anything or asks for a redrive.
    ended_or_redriven_before_the_age: bool,
    /// The wait as its waiter reads it then.
    read_before_the_age: Value,
    /// The wake ended as undeliverable in the occurrence at that time, and
    /// under no other name.
    ended_as_undeliverable: bool,
    /// The wait as its waiter reads it after that occurrence.
    read_after_the_age: Value,
    /// What the mob host was asked, in order.
    asked: Vec<&'static str>,
    /// How many deliveries were asked of the mob host.
    deliveries_asked: usize,
    /// How many members were woken.
    members_woken: usize,
}

/// A session waits, an hour ahead, on an item held under the member owner
/// key of `scout` of the mob `crew`, in the realm of that mob, and the host
/// stops. The mob's host answers which member a holder's key names, and
/// answers for this key that it wakes no member as a holder: with `seated`
/// the mob holds the member all the same, and a delivery to it would be
/// admitted; without, the mob holds nobody under the id. A pass four
/// seconds before the time the wake may end at times the wait out and arms
/// its carrier; an occurrence of that carrier delivers what is owed then,
/// and again at the time the wake may end at.
async fn a_member_key_holder_its_mob_host_wakes_nobody_for(seated: bool) -> NoHolderUnderTheKey {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    fx.mobs.enroll("crew", "ranger", &SessionId::new());
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    if seated {
        fx.mobs.enroll("crew", "scout", &SessionId::new());
        fx.mobs.wake_no_holder_under("crew", "scout");
    }
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by(
            "report its holder runs late on",
            member_key("crew", "scout"),
        )
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    host.shutdown().await;
    let key = holders_key(&wait_id);
    let ends_at = may_end_at(&stored_in(&fx, &realm, &wait_id).await);

    let early = ends_at - chrono::Duration::seconds(4);
    clock.set(early);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let own = an_occurrence_of_the_one_carrier(&fx).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&own)
        .await
        .expect("the adapter serves waits");
    let owed = owed_under(&pass, &key);
    let left_owed = (owed.recipient, owed.reason, owed.detail.clone());
    let ended_or_redriven_before_the_age =
        !pass.ended_undeliverable.is_empty() || pass.owes_a_redrive();
    let read_before_the_age = the_wait_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await;

    clock.set(ends_at);
    let pass = adapter
        .deliver_owed_workgraph_wakes_within(&own)
        .await
        .expect("the adapter serves waits");
    NoHolderUnderTheKey {
        left_owed,
        ended_or_redriven_before_the_age,
        read_before_the_age,
        ended_as_undeliverable: pass.ended_undeliverable == vec![key]
            && pass.ended_owner_not_found.is_empty()
            && pass.delivered.is_empty()
            && pass.still_owed.is_empty(),
        read_after_the_age: the_wait_as_the_waiter_reads_it(&fx, &waiter, &wait_id).await,
        asked: fx.mobs.asked(),
        deliveries_asked: fx.mobs.attempts().len(),
        members_woken: fx.mobs.delivered().len(),
    }
}

/// A mob host can say that it wakes no member as a holder under the id of a
/// holder's member owner key, and then nobody is woken: the host is asked
/// for no delivery though the mob holds the member, the wait is told, the
/// wake stays owed until the wait's deadline plus the fixed age and then
/// ends as undeliverable, and the waiter reads that. Each occurrence that
/// asks puts the one question and no other.
#[tokio::test]
async fn a_holder_named_by_its_member_key_is_not_woken_where_its_mob_host_wakes_no_holder_under_it()
{
    let found = a_member_key_holder_its_mob_host_wakes_nobody_for(true).await;
    assert_eq!(
        (found.left_owed.0, found.left_owed.1),
        (
            WorkWaitWakeTargetKind::MobAgentOwner,
            WorkWaitWakeOwedReason::NoMemberWokenHere
        ),
        "before the age the wake is left owed as one this host wakes no member for: {found:?}"
    );
    assert!(
        !found.ended_or_redriven_before_the_age,
        "nothing ends before the age and nothing is redriven: {found:?}"
    );
    assert_eq!(
        found.read_before_the_age["owner_wake"],
        json!("owed"),
        "{found:?}"
    );
    assert!(
        found.ended_as_undeliverable,
        "the wake ends as undeliverable at the age: {found:?}"
    );
    assert_eq!(
        found.read_after_the_age["owner_wake"],
        json!("undeliverable"),
        "the waiter reads that the holder was not woken: {found:?}"
    );
    assert_eq!(
        found.asked,
        [ASKED_KEYING, ASKED_KEYING],
        "each occurrence asks which member the key names, and nothing else: {found:?}"
    );
    assert_eq!(
        (found.deliveries_asked, found.members_woken),
        (0, 0),
        "no delivery is asked and no member is woken: {found:?}"
    );
}

/// Where the mob's host wakes no member as a holder under a key's id, what
/// can be read of the holder's wake is the same whether the mob holds a
/// member under that id or nobody: the waiter's reads, the passes' words,
/// what ended and what the mob host was asked are equal, and the words name
/// neither the mob nor the id.
#[tokio::test]
async fn a_member_key_its_mob_host_wakes_no_holder_under_reads_the_same_for_a_member_and_for_nobody()
 {
    let seated = a_member_key_holder_its_mob_host_wakes_nobody_for(true).await;
    let nobody = a_member_key_holder_its_mob_host_wakes_nobody_for(false).await;
    assert_eq!(
        seated, nobody,
        "a member the mob holds and an id nobody holds read the same"
    );
    let words = &seated.left_owed.2;
    assert!(
        !words.contains("crew") && !words.contains("scout"),
        "the words name neither the mob nor the id: {words}"
    );
}

/// Whatever member id a mob host's answer names, the wake of a holder
/// named by a member owner key is delivered by the key's own id. A mob host
/// answers for the key of one member that it names a member, and names
/// another member's id. The delivery is asked for the key's own id, and
/// the member the key names is the one woken.
#[tokio::test]
async fn a_holder_named_by_its_member_key_is_woken_by_the_keys_own_id_whatever_id_its_mob_host_names()
 {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    fx.mobs.enroll("crew", "ranger", &SessionId::new());
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    *fx.mobs.keyed_as.lock().expect("the id named for every key") = Some("ranger".to_string());
    let (_waiter, wait_id, _fired) = a_wait_that_timed_out_on_an_item_held_by(
        &fx,
        &adapter,
        &realm,
        member_key("crew", "scout"),
    )
    .await;

    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "one member is woken, once: {delivered:?}"
    );
    assert_eq!(
        delivered[0].session_id, scout,
        "the member the key names is woken, not the member the answer named"
    );
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        fx.mobs.asked_for(ASKED_KEYING),
        1,
        "the mob host was asked once which member the key names"
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
}

/// A mob host that holds the mob and cannot say now which member a holder's
/// member owner key names is asked again, as a member that cannot be woken
/// now is: the wait's carrier is armed again after the host's pause, and its
/// occurrence asks once more. Nothing ends and no delivery is asked
/// meanwhile. When the mob host names the member the holder is woken once,
/// by its key, and one carrier carried every ask.
#[tokio::test]
async fn a_mob_host_that_cannot_say_now_whom_a_member_key_names_is_asked_again_until_it_does() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    fx.mobs.membership_unread.store(true, Ordering::SeqCst);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by(
            "report its holder runs late on",
            member_key("crew", "scout"),
        )
        .await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
    let wait_id = wait_id_of(&receipt);

    until("the mob host is asked again, by the host itself", || {
        fx.mobs.asked_for(ASKED_KEYING) >= 3
    })
    .await;
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed,
        "the wake stays owed while the mob host cannot say"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody is woken meanwhile");
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "no delivery is asked while the mob host cannot say whom the key names"
    );

    fx.mobs.membership_unread.store(false, Ordering::SeqCst);
    until("the holder is woken", || !fx.mobs.delivered().is_empty()).await;
    for _ in 0..1500 {
        if holders_wake(&fx, &realm, &wait_id).await == WorkWaitWakeState::Delivered {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Delivered
    );
    fx.until_no_carrier_is_live().await;
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the holder is woken once: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, holders_key(&wait_id));
    assert_eq!(
        fx.carriers_ever().await.len(),
        1,
        "one carrier carried every ask"
    );
    host.shutdown().await;
}

/// The question is the holder's alone. A member waits, under its member
/// owner key, on an item; its mob's host answers that it wakes no member as
/// a holder under that key's id. When the item closes the member is woken
/// once as the waiter, by its key, and the mob host was never asked which
/// member the key names.
#[tokio::test]
async fn a_waiter_named_by_its_member_key_is_woken_without_the_holders_question() {
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let scout = SessionId::new();
    fx.mobs.enroll("crew", "scout", &scout);
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    fx.mobs.wake_no_holder_under("crew", "scout");
    let item = fx.open_item("report a member waits for").await;
    let tools = fx.tools_of_owner(
        serde_json::from_value(member_key("crew", "scout")).expect("a member owner key"),
    );
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&tools, &item, far).await);

    fx.close(&item).await;
    until("the waiter is woken", || !fx.mobs.delivered().is_empty()).await;
    for _ in 0..1500 {
        let wait = stored_in(&fx, &realm, &wait_id).await;
        if wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(
        stored_in(&fx, &realm, &wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Delivered
    );
    fx.until_no_carrier_is_live().await;
    host.shutdown().await;
    let delivered = fx.mobs.delivered();
    assert_eq!(
        delivered.len(),
        1,
        "the waiter is woken once: {delivered:?}"
    );
    assert_eq!(delivered[0].session_id, scout);
    assert_eq!(delivered[0].key, format!("workgraph-wait:{wait_id}:waiter"));
    assert_eq!(
        fx.mobs.asked_for(ASKED_KEYING),
        0,
        "the mob host is not asked which member a waiter's key names"
    );
}

/// The mob host is asked again for a key it answered names no holder only
/// by an occurrence of the wait's own schedules, as for a holder's name.
/// Two waits are owed in one store: one on an item held under a member
/// owner key the mob's host wakes no holder under, and one whose timer
/// fires later. The first wait's carrier asks the mob host once. A fired
/// occurrence of the other wait's timer leaves the first wait's wake as it
/// was found and asks nothing: a mob that is stored and not loaded is not
/// loaded again for the same answer. The first wait's own carrier asks
/// again.
#[tokio::test]
async fn an_occurrence_of_another_waits_schedule_does_not_ask_again_for_a_key_that_names_no_holder()
{
    let realm = realm_of("crew");
    let fx = fixture_in(&realm);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    fx.mobs.answers_for_keys.store(true, Ordering::SeqCst);
    fx.mobs.wake_no_holder_under("crew", "scout");
    let waiter = SessionId::new();
    let item = fx
        .item_claimed_by(
            "report its holder runs late on",
            member_key("crew", "scout"),
        )
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(&waiter), &item, far).await);
    // Another wait of the same store, which stays waiting: its timer is the
    // other schedule.
    let other_item = fx.open_item("report somebody else waits for").await;
    let later = Utc::now() + chrono::Duration::days(30);
    let other = open_wait(&fx.tools_of_session(&SessionId::new()), &other_item, later).await;
    host.shutdown().await;
    let key = holders_key(&wait_id);

    let early = may_end_at(&stored_in(&fx, &realm, &wait_id).await) - chrono::Duration::hours(1);
    clock.set(early);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let own = an_occurrence_of_the_one_carrier(&fx).await;
    let others = Occurrence::planned_from_schedule(
        &fx.schedules
            .get(&meerkat_schedule::ScheduleId::parse(&timer_of(&other)).expect("timer id"))
            .await
            .expect("the other wait's timer is stored"),
        meerkat_schedule::OccurrenceOrdinal(0),
        Utc::now(),
    )
    .expect("an occurrence of the other wait's timer");

    let mut asked = Vec::new();
    for (occurrence, whose) in [
        (&own, "the wait's own carrier"),
        (&others, "another wait's timer"),
        (&others, "another wait's timer, again"),
        (&own, "the wait's own carrier, again"),
    ] {
        let pass = adapter
            .deliver_owed_workgraph_wakes_within(occurrence)
            .await
            .expect("the adapter serves waits");
        assert_eq!(
            owed_under(&pass, &key).reason,
            WorkWaitWakeOwedReason::NoMemberWokenHere,
            "{whose}: {pass:?}"
        );
        assert!(
            pass.ended_undeliverable.is_empty() && !pass.owes_a_redrive(),
            "{whose}: nothing ends before the age and nothing is redriven: {pass:?}"
        );
        asked.push(fx.mobs.asked_for(ASKED_KEYING));
    }
    assert_eq!(
        asked,
        [1, 1, 1, 2],
        "how often the mob host was asked which member the key names, after each occurrence"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody was woken");
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "no delivery was asked"
    );
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::Owed
    );
}

// ---- A holder whose standing cannot be decided at the pass that would wake it ----

mod undecided_holder {
    use meerkat_workgraph::{
        AttentionListRequest, WorkAttentionBinding, WorkEdge, WorkGraphAudienceGrant,
        WorkGraphAudienceHistory, WorkGraphAudienceKeeping, WorkGraphError, WorkGraphEvent,
        WorkGraphEventFilter, WorkGraphStoreKind, WorkItem, WorkItemFilter, WorkItemId,
        WorkWaitDeadlineObservation, WorkWaitPage, WorkWaitPageCursor, WorkWaitTimerSlot,
        WorkWaitWakeDeliveryOutcome,
    };

    use super::*;

    /// A way a store cannot decide whether a reader is given an item.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Undecided {
        /// It cannot say whether it keeps named audiences.
        WhetherItKeepsAudiences,
        /// The read that judges a reader of one item fails.
        TheReadOfTheItem,
        /// The host cannot obtain a grant for a reader of a private item.
        Membership,
        /// The recipient admitted its input but recording it failed.
        DeliveryRecord,
        /// The record is still unavailable when the audience read fails.
        DeliveryRecordAndAudience,
        /// Fail only the next carrier registration, after schedule creation.
        NextCarrierRecord,
    }

    /// The rows and waits of another store, read and written as they are,
    /// with one thing a row switches: while `undecided` holds a way, this
    /// store cannot decide in that way whether a reader is given an item. A
    /// wait host is composed over it; the tools of the fixture write to the
    /// store it wraps.
    struct StoreThatCannotDecideForAWhile {
        rows: Arc<dyn WorkGraphStore>,
        undecided: Mutex<Option<Undecided>>,
    }

    impl StoreThatCannotDecideForAWhile {
        fn cannot_decide(&self, way: Option<Undecided>) {
            *self.undecided.lock().expect("the switch") = way;
        }

        fn undecided_now(&self) -> Option<Undecided> {
            *self.undecided.lock().expect("the switch")
        }
    }

    #[async_trait]
    impl meerkat_workgraph::WorkGraphAudienceMembership for StoreThatCannotDecideForAWhile {
        async fn grant_for(
            &self,
            _caller: &WorkOwnerKey,
        ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
            if self.undecided_now() == Some(Undecided::Membership) {
                return Err(WorkGraphError::Store("membership unavailable".into()));
            }
            Ok(WorkGraphAudienceGrant::member_of([
                meerkat_workgraph::WorkAudience::new("finance").expect("audience"),
            ]))
        }
    }

    #[async_trait]
    impl WorkGraphStore for StoreThatCannotDecideForAWhile {
        fn kind(&self) -> WorkGraphStoreKind {
            self.rows.kind()
        }

        async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
            self.rows.get_store_time_utc().await
        }

        async fn insert_item(
            &self,
            item: WorkItem,
            event: WorkGraphEvent,
        ) -> Result<WorkItem, WorkGraphError> {
            self.rows.insert_item(item, event).await
        }

        async fn update_item_cas(
            &self,
            item: WorkItem,
            expected_previous_revision: u64,
            event: WorkGraphEvent,
        ) -> Result<WorkItem, WorkGraphError> {
            self.rows
                .update_item_cas(item, expected_previous_revision, event)
                .await
        }

        async fn update_item_and_attention_cas(
            &self,
            item: WorkItem,
            expected_previous_revision: u64,
            item_event: WorkGraphEvent,
            attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        ) -> Result<WorkItem, WorkGraphError> {
            self.rows
                .update_item_and_attention_cas(
                    item,
                    expected_previous_revision,
                    item_event,
                    attention_updates,
                )
                .await
        }

        async fn get_item(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            id: &WorkItemId,
        ) -> Result<Option<WorkItem>, WorkGraphError> {
            self.rows.get_item(realm_id, namespace, id).await
        }

        async fn list_items(
            &self,
            filter: WorkItemFilter,
        ) -> Result<Vec<WorkItem>, WorkGraphError> {
            self.rows.list_items(filter).await
        }

        async fn list_attention_matching_bounded(
            &self,
            filter: AttentionListRequest,
            observed_at: DateTime<Utc>,
            limit: usize,
        ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
            self.rows
                .list_attention_matching_bounded(filter, observed_at, limit)
                .await
        }

        async fn insert_edge(
            &self,
            edge: WorkEdge,
            event: WorkGraphEvent,
        ) -> Result<WorkEdge, WorkGraphError> {
            self.rows.insert_edge(edge, event).await
        }

        async fn list_edges(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
        ) -> Result<Vec<WorkEdge>, WorkGraphError> {
            self.rows.list_edges(realm_id, namespace).await
        }

        async fn list_events(
            &self,
            filter: WorkGraphEventFilter,
        ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
            self.rows.list_events(filter).await
        }

        fn keeps_audiences(&self) -> bool {
            self.rows.keeps_audiences()
        }

        fn audience_keeping(&self) -> WorkGraphAudienceKeeping {
            if matches!(
                self.undecided_now(),
                Some(Undecided::WhetherItKeepsAudiences | Undecided::DeliveryRecordAndAudience)
            ) {
                return WorkGraphAudienceKeeping::NotKnown;
            }
            self.rows.audience_keeping()
        }

        async fn audience_history(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
        ) -> Result<WorkGraphAudienceHistory, WorkGraphError> {
            self.rows.audience_history(realm_id, namespace).await
        }

        async fn reader_is_given_item(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            id: &WorkItemId,
            reader: &WorkGraphAudienceGrant,
        ) -> Result<bool, WorkGraphError> {
            if self.undecided_now() == Some(Undecided::TheReadOfTheItem) {
                return Err(WorkGraphError::Store(
                    "the item could not be read".to_string(),
                ));
            }
            self.rows
                .reader_is_given_item(realm_id, namespace, id, reader)
                .await
        }

        async fn insert_wait(&self, wait: WorkWait) -> Result<WorkWait, WorkGraphError> {
            self.rows.insert_wait(wait).await
        }

        async fn get_wait(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            wait_id: &WorkWaitId,
        ) -> Result<Option<WorkWait>, WorkGraphError> {
            self.rows.get_wait(realm_id, namespace, wait_id).await
        }

        async fn observe_wait_deadline_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            wait_id: &WorkWaitId,
            observed_at: DateTime<Utc>,
        ) -> Result<Option<WorkWaitDeadlineObservation>, WorkGraphError> {
            self.rows
                .observe_wait_deadline_atomically(realm_id, namespace, wait_id, observed_at)
                .await
        }

        async fn record_wait_wake_delivered_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            wait_id: &WorkWaitId,
            recipient: WorkWaitWakeRecipientKind,
        ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
            if matches!(
                self.undecided_now(),
                Some(Undecided::DeliveryRecord | Undecided::DeliveryRecordAndAudience)
            ) {
                return Err(WorkGraphError::Store("delivery record lost".into()));
            }
            self.rows
                .record_wait_wake_delivered_atomically(realm_id, namespace, wait_id, recipient)
                .await
        }

        async fn list_waits_with_undelivered_wakes(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            limit: usize,
        ) -> Result<Vec<WorkWait>, WorkGraphError> {
            self.rows
                .list_waits_with_undelivered_wakes(realm_id, namespace, limit)
                .await
        }

        async fn list_waiting_waits(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            limit: usize,
        ) -> Result<Vec<WorkWait>, WorkGraphError> {
            self.rows
                .list_waiting_waits(realm_id, namespace, limit)
                .await
        }

        async fn list_due_waiting_waits_store_wide(
            &self,
            observed_at: DateTime<Utc>,
            after: Option<&WorkWaitPageCursor>,
            limit: usize,
        ) -> Result<WorkWaitPage, WorkGraphError> {
            self.rows
                .list_due_waiting_waits_store_wide(observed_at, after, limit)
                .await
        }

        async fn list_waits_with_undelivered_wakes_store_wide(
            &self,
            after: Option<&WorkWaitPageCursor>,
            limit: usize,
        ) -> Result<WorkWaitPage, WorkGraphError> {
            self.rows
                .list_waits_with_undelivered_wakes_store_wide(after, limit)
                .await
        }

        fn wait_timer_slot(&self) -> Option<&WorkWaitTimerSlot> {
            self.rows.wait_timer_slot()
        }

        async fn record_wait_wake_undeliverable_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            wait_id: &WorkWaitId,
            recipient: WorkWaitWakeRecipientKind,
        ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
            self.rows
                .record_wait_wake_undeliverable_atomically(realm_id, namespace, wait_id, recipient)
                .await
        }

        async fn record_wait_wake_carrier_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            wait_id: &WorkWaitId,
            carrier_schedule_id: Option<&str>,
        ) -> Result<Option<WorkWait>, WorkGraphError> {
            if carrier_schedule_id.is_some()
                && self.undecided_now() == Some(Undecided::NextCarrierRecord)
            {
                self.cannot_decide(None);
                return Err(WorkGraphError::Store("lost carrier registration".into()));
            }
            self.rows
                .record_wait_wake_carrier_atomically(
                    realm_id,
                    namespace,
                    wait_id,
                    carrier_schedule_id,
                )
                .await
        }

        async fn record_wait_wake_owner_not_found_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            wait_id: &WorkWaitId,
            recipient: WorkWaitWakeRecipientKind,
            observed_at: DateTime<Utc>,
        ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
            self.rows
                .record_wait_wake_owner_not_found_atomically(
                    realm_id,
                    namespace,
                    wait_id,
                    recipient,
                    observed_at,
                )
                .await
        }

        async fn record_wait_wake_never_delivered_here_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            wait_id: &WorkWaitId,
            recipient: WorkWaitWakeRecipientKind,
            observed_at: DateTime<Utc>,
        ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
            self.rows
                .record_wait_wake_never_delivered_here_atomically(
                    realm_id,
                    namespace,
                    wait_id,
                    recipient,
                    observed_at,
                )
                .await
        }
    }

    /// How the claim names the holder of the item.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Holder {
        /// `scout` of the mob `crew`, by its member owner key.
        MemberKey,
        /// `scout` of the mob `crew`, by its name alone.
        PlainName,
        /// A session, by its session owner key.
        Session,
        /// The session of `scout` of the mob `crew`, by its session owner
        /// key: the session host's record of the session says whose
        /// member's session it is.
        MembersSession,
    }

    /// What two passes hand the hosts for the holder of an item a session
    /// waits on. A delivery is told here by its words and its facts.
    struct TwoPasses {
        item_id: String,
        /// What names the holder: the member's name, or the session's id.
        holder_named: String,
        /// What the hosts had been handed for the holder after the pass
        /// made while the store could not decide whether the holder is
        /// given the item.
        handed_while_undecided: Vec<(String, Value)>,
        /// How that pass left the holder's wake owed, where it did.
        left_owed: Option<(WorkWaitWakeOwedReason, String)>,
        /// The holder's wake as the wait records it after that pass.
        wake_while_undecided: WorkWaitWakeState,
        /// What the hosts had been handed for the holder after the pass
        /// made once the store could decide again.
        handed_once_decided: Vec<(String, Value)>,
        /// The holder's wake as the wait records it after that pass.
        wake_once_decided: WorkWaitWakeState,
    }

    /// The holder `holder` holds an item on a store the host opted into
    /// named audiences, and a session waits on the item past its deadline.
    /// The holder may read the item whenever the host can decide access.
    /// The holder's host takes no delivery until the wait
    /// has timed out and the schedule host has stopped. One pass is then
    /// made by hand inside the timer's fired occurrence while the store
    /// cannot decide in the way `way`, and one more once it can.
    async fn two_passes_for_a_holder(holder: Holder, way: Undecided) -> TwoPasses {
        let realm = realm_of("crew");
        let dir = tempfile::tempdir().expect("private workgraph");
        let path = dir.path().join("wakes.sqlite3");
        let rows: Arc<dyn WorkGraphStore> = if way == Undecided::Membership {
            Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open"))
        } else {
            Arc::new(MemoryWorkGraphStore::new())
        };
        rows.opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let fx = fixture_over_in(Arc::clone(&rows), &realm);
        let clock = SetClock::at(Utc::now());
        let build_host = |rows: Arc<dyn WorkGraphStore>| {
            let store = Arc::new(StoreThatCannotDecideForAWhile {
                rows,
                undecided: Mutex::new(None),
            });
            // Only the membership case needs a protected item and a source.
            let judging = WorkGraphService::with_scope(
                Arc::clone(&store) as Arc<dyn WorkGraphStore>,
                &realm,
                WorkNamespace::new(NAMESPACE).expect("namespace"),
            );
            let judging = if way == Undecided::Membership {
                judging.with_audience_membership(store.clone())
            } else {
                judging
            };
            let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
            let mob_host: Arc<dyn SurfaceScheduleMobHost> = fx.mobs.clone();
            let adapter = Arc::new(
                SharedScheduleTargetAdapter::new(fx.schedules.clone(), session_host, mob_host)
                    .with_workgraph_waits_judged_by_observed_by(&judging, clock.source()),
            );
            (store, adapter)
        };
        let (store, adapter) = build_host(rows);
        let host = fx.start(&adapter);
        let holding_session = SessionId::new();
        if holder == Holder::MembersSession {
            // The member is in the session the claim names, and the session
            // host's record of that session says so.
            fx.mobs.enroll("crew", "scout", &holding_session);
            fx.sessions
                .record_as_a_members(&holding_session, "crew", "scout");
        } else {
            fx.mobs.enroll("crew", "scout", &SessionId::new());
        }
        let (holders_key_in_the_claim, holder_named) = match holder {
            Holder::MemberKey => (member_key("crew", "scout"), "scout".to_string()),
            Holder::PlainName => (agent_named("scout"), "scout".to_string()),
            Holder::Session | Holder::MembersSession => {
                (session_owner(&holding_session), holding_session.to_string())
            }
        };
        // What the holder's host has been handed for it: the words and the
        // facts of each delivery. A holder that is a member's session is
        // told by its mob's host; whatever the session host delivered to the
        // session the claim names is listed with it.
        let handed = |fx: &Fixture| -> Vec<(String, Value)> {
            let as_a_session = fx
                .sessions
                .delivered()
                .into_iter()
                .filter(|wake| wake.session_id == holding_session)
                .map(|wake| (wake.prompt.clone(), wake_facts(&wake)));
            if holder == Holder::Session {
                as_a_session.collect()
            } else {
                fx.mobs
                    .delivered()
                    .iter()
                    .map(|delivery| {
                        let (words, _facts_line) = delivery
                            .prompt
                            .rsplit_once('\n')
                            .expect("words, then the facts line");
                        (words.to_string(), member_wake_facts(delivery))
                    })
                    .chain(as_a_session)
                    .collect()
            }
        };
        // The holder's host takes no delivery yet: the holder's wake is
        // delivered by the passes below and by nothing before them.
        if holder == Holder::Session {
            fx.sessions.defer.store(true, Ordering::SeqCst);
        } else {
            fx.mobs.unavailable.store(true, Ordering::SeqCst);
        }
        let item = fx
            .item_claimed_by("figures its holder runs late on", holders_key_in_the_claim)
            .await;
        let item_id: WorkItemId = serde_json::from_value(item["id"].clone()).expect("an item id");
        let item_id = item_id.to_string();
        let waiter = SessionId::new();
        let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(400)).await;
        let wait_id = wait_id_of(&receipt);
        let fired = fx.completed_occurrence_of(&timer_of(&receipt)).await;
        host.shutdown().await;
        let wait = stored_in(&fx, &realm, &wait_id).await;
        assert!(
            matches!(wait.status, WorkWaitStatus::TimedOut { owner: Some(_), .. }),
            "the wait timed out while its item was held: {:?}",
            wait.status
        );
        assert!(
            handed(&fx).is_empty(),
            "the holder's host took no delivery before the passes: {:?}",
            handed(&fx)
        );
        fx.sessions.defer.store(false, Ordering::SeqCst);
        fx.mobs.unavailable.store(false, Ordering::SeqCst);

        if way == Undecided::Membership {
            made_confidential(&fx, &item).await;
        }
        // The capability and item tests exercise name lookup while it
        // is still allowed. After a restart, an unavailable membership
        // must keep a holder's wake owed even past the name cutoff.
        clock.set(
            if holder == Holder::PlainName && way != Undecided::Membership {
                wait.deadline_at
            } else {
                may_end_at(&wait)
            },
        );
        // Throw away the original host's cache after a real timer
        // occurrence. For a protected item reread the durable wait on a
        // new SQLite connection, including both delivery outcomes.
        let (store, adapter) = if way == Undecided::Membership {
            drop(adapter);
            drop(store);
            build_host(Arc::new(
                meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("reopen"),
            ))
        } else {
            (store, adapter)
        };
        store.cannot_decide(Some(way));
        let while_undecided = adapter
            .deliver_owed_workgraph_wakes_within(&fired)
            .await
            .expect("the adapter serves waits");
        assert!(while_undecided.ended_undeliverable.is_empty());
        assert!(while_undecided.ended_owner_not_found.is_empty());
        assert!(while_undecided.owes_a_redrive());
        let handed_while_undecided = handed(&fx);
        let key = holders_key(&wait_id);
        let left_owed = while_undecided
            .still_owed
            .iter()
            .find(|owed| owed.wake_key == key)
            .map(|owed| (owed.reason, owed.detail.clone()));
        let wake_while_undecided = holders_wake(&fx, &realm, &wait_id).await;

        assert_eq!(
            fx.phase_of(&timer_of(&receipt)).await,
            meerkat_schedule::SchedulePhase::Active
        );
        let after_failure = stored_in(&fx, &realm, &wait_id).await;
        assert!(!meerkat_workgraph::WorkWaitMachine::permits_timer_retirement(&after_failure));
        assert!(
            after_failure
                .undelivered_wakes()
                .iter()
                .any(|wake| wake.wake_key == key)
        );
        store.cannot_decide(None);
        adapter
            .deliver_owed_workgraph_wakes_within(&fired)
            .await
            .expect("the adapter serves waits");
        TwoPasses {
            item_id,
            holder_named,
            handed_while_undecided,
            left_owed,
            wake_while_undecided,
            handed_once_decided: handed(&fx),
            wake_once_decided: holders_wake(&fx, &realm, &wait_id).await,
        }
    }

    /// An inconclusive read blocks disclosure and leaves the wake owed.
    /// The next pass can deliver once under the same wake key.
    async fn a_holder_is_told_nothing_until_its_standing_can_be_decided(
        holder: Holder,
        way: Undecided,
    ) {
        let TwoPasses {
            item_id,
            holder_named,
            handed_while_undecided,
            left_owed,
            wake_while_undecided,
            handed_once_decided,
            wake_once_decided,
        } = two_passes_for_a_holder(holder, way).await;
        assert!(
            handed_while_undecided.is_empty(),
            "{holder:?}, {way:?} undecided: the host of a holder whose standing could not be \
             decided was handed {handed_while_undecided:?}"
        );
        let Some((reason, detail)) = left_owed else {
            panic!("{holder:?}, {way:?} undecided: the pass leaves the wake owed");
        };
        assert_eq!(
            reason,
            WorkWaitWakeOwedReason::NotWakeableNow,
            "{holder:?}, {way:?} undecided: {detail}"
        );
        assert!(
            !detail.contains(&item_id) && !detail.contains(&holder_named),
            "the words of the pass name neither the item nor the holder: {detail}"
        );
        assert_eq!(
            wake_while_undecided,
            WorkWaitWakeState::Owed,
            "{holder:?}, {way:?} undecided: the wake stays owed"
        );

        // Once access is established the holder gets the whole wake once.
        let [(words, facts)] = &handed_once_decided[..] else {
            panic!(
                "{holder:?}, once {way:?} can be decided: the holder's host is handed one \
                 delivery: {handed_once_decided:?}"
            );
        };
        assert_eq!(
            *words,
            format!(
                "A wait on work item {item_id}, which was held under your name then, ended: its \
                 deadline passed and the item was still open then."
            ),
            "{holder:?}, once {way:?} can be decided"
        );
        assert_eq!(
            facts["reason"],
            json!("deadline_passed"),
            "{holder:?}, once {way:?} can be decided: {facts}"
        );
        assert_eq!(
            wake_once_decided,
            WorkWaitWakeState::Delivered,
            "{holder:?}, once {way:?} can be decided"
        );
    }

    #[tokio::test]
    async fn a_holder_by_member_key_is_told_nothing_while_the_store_cannot_say_what_it_keeps() {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::MemberKey,
            Undecided::WhetherItKeepsAudiences,
        )
        .await;
    }

    #[tokio::test]
    async fn a_holder_by_member_key_is_told_nothing_while_the_read_of_its_item_fails() {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::MemberKey,
            Undecided::TheReadOfTheItem,
        )
        .await;
    }

    /// For a holder named by a name alone the member the name names is the
    /// party that is told, and is the one judged alone.
    #[tokio::test]
    async fn a_holder_by_plain_name_is_told_nothing_while_the_store_cannot_say_what_it_keeps() {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::PlainName,
            Undecided::WhetherItKeepsAudiences,
        )
        .await;
    }

    #[tokio::test]
    async fn a_holder_by_plain_name_is_told_nothing_while_the_read_of_its_item_fails() {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::PlainName,
            Undecided::TheReadOfTheItem,
        )
        .await;
    }

    #[tokio::test]
    async fn a_holding_session_is_told_nothing_while_the_store_cannot_say_what_it_keeps() {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::Session,
            Undecided::WhetherItKeepsAudiences,
        )
        .await;
    }

    #[tokio::test]
    async fn a_holding_session_is_told_nothing_while_the_read_of_its_item_fails() {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::Session,
            Undecided::TheReadOfTheItem,
        )
        .await;
    }

    /// For a holder that is a member's session the member that session is,
    /// is the party that is told, and is the one judged alone. Its mob host
    /// is handed nothing while its standing cannot be decided, and the
    /// session the claim names is not woken in its place.
    #[tokio::test]
    async fn a_holder_that_is_a_members_session_is_told_nothing_while_the_store_cannot_say_what_it_keeps()
     {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::MembersSession,
            Undecided::WhetherItKeepsAudiences,
        )
        .await;
    }

    #[tokio::test]
    async fn a_holder_that_is_a_members_session_is_told_nothing_while_the_read_of_its_item_fails() {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::MembersSession,
            Undecided::TheReadOfTheItem,
        )
        .await;
    }

    #[tokio::test]
    async fn unreadable_membership_after_sqlite_restore_keeps_a_members_private_wake_owed_past_the_age()
     {
        a_holder_is_told_nothing_until_its_standing_can_be_decided(
            Holder::MemberKey,
            Undecided::Membership,
        )
        .await;
    }

    #[tokio::test]
    async fn unreadable_membership_after_sqlite_restore_precedes_the_plain_name_cutoff() {
        let passes = two_passes_for_a_holder(Holder::PlainName, Undecided::Membership).await;
        assert!(passes.handed_while_undecided.is_empty());
        assert!(matches!(
            passes.left_owed,
            Some((WorkWaitWakeOwedReason::NotWakeableNow, _))
        ));
        assert_eq!(passes.wake_while_undecided, WorkWaitWakeState::Owed);
        // Once access is known the cutoff still forbids addressing a
        // possibly different member by this old name.
        assert!(passes.handed_once_decided.is_empty());
        assert_eq!(passes.wake_once_decided, WorkWaitWakeState::Undeliverable);
    }

    /// A second wait's first carrier lookup lists the first wait's carriers
    /// for retirement, while the schedule executor is stopped. The wait's
    /// recorded ID is bookkeeping, even when it still names a live carrier.
    async fn another_scan_must_keep_the_unpaid_carrier(delete_first: bool) {
        use meerkat_schedule::{CreateScheduleRequest, ScheduleId, SchedulePhase, TriggerSpec};
        use meerkat_workgraph::WorkWaitMachine;

        let fx = fixture();
        let store = Arc::new(StoreThatCannotDecideForAWhile {
            rows: fx.wg_store.clone(),
            undecided: Mutex::new(None),
        });
        let adapter = Arc::new(
            SharedScheduleTargetAdapter::new(
                fx.schedules.clone(),
                fx.sessions.clone(),
                fx.mobs.clone(),
            )
            .with_workgraph_waits(store.clone()),
        );
        let host = fx.start(&adapter);
        let far = soon(3_600_000);
        let mut waits = Vec::new();
        for member in ["first", "second", "last"] {
            fx.mobs.enroll("crew", member, &SessionId::new());
            let owner = WorkOwnerKey::mob_agent("crew", member).expect("member");
            let item = fx.open_item(member).await;
            let receipt = open_wait(&fx.tools_of_owner(owner), &item, far).await;
            waits.push((wait_id_of(&receipt), item));
        }
        host.shutdown().await;
        // All three have the same realm and namespace. Match the arming
        // order even when the wait ids were generated in one millisecond.
        waits.sort_by(|a, b| a.0.cmp(&b.0));
        let [(id, item), (other_id, other), (_, last)] = &waits[..] else {
            panic!("three waits")
        };
        fx.close(item).await;
        let armed = adapter.deliver_owed_workgraph_wakes().await.expect("arm A");
        let [a] = &armed.carriers_armed[..] else {
            panic!("{armed:?}")
        };
        let a_id = ScheduleId::parse(a).expect("carrier A");
        let original = fx.schedules.get(&a_id).await.expect("A");
        assert_eq!(
            fx.stored(id).await.wake_carrier_schedule_id.as_ref(),
            Some(a)
        );

        if delete_first {
            fx.schedules.delete(&a_id).await.expect("delete A");
            // B is created by the real arming pass below. Lose only the
            // write recording B, so the next wait can arm normally.
            store.cannot_decide(Some(Undecided::NextCarrierRecord));
        } else {
            // An actual duplicate with the same complete target as A.
            fx.schedules
                .create(CreateScheduleRequest {
                    name: None,
                    description: None,
                    trigger: TriggerSpec::Once { due_at_utc: far },
                    target: original.target.clone(),
                    misfire_policy: original.misfire_policy.clone(),
                    overlap_policy: original.overlap_policy.clone(),
                    missing_target_policy: original.missing_target_policy.clone(),
                    labels: original.config.labels.clone(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await
                .expect("create duplicate B");
        }

        fx.close(other).await;
        let pass = adapter
            .deliver_owed_workgraph_wakes()
            .await
            .expect("other lookup");
        if delete_first {
            assert!(
                matches!(&pass.failures[..],
                    [WorkWaitPassFailure::CarrierNotArmed { wait_id, .. }] if wait_id == id
                ),
                "{pass:?}"
            );
            assert!(pass.owes_a_redrive());
            assert_eq!(fx.phase_of(a).await, SchedulePhase::Deleted);
        } else {
            assert!(pass.failures.is_empty(), "{pass:?}");
            assert_eq!(fx.phase_of(a).await, SchedulePhase::Active);
        }
        let other_carrier = fx
            .stored(other_id)
            .await
            .wake_carrier_schedule_id
            .expect("other carrier");
        assert!(pass.carriers_armed.contains(&other_carrier));
        let unpaid = fx.stored(id).await;
        assert_eq!(unpaid.wake_carrier_schedule_id.as_ref(), Some(a));
        assert_eq!(
            unpaid.wake_state(WorkWaitWakeRecipientKind::Waiter),
            WorkWaitWakeState::Owed
        );
        assert!(!WorkWaitMachine::permits_timer_retirement(&unpaid));
        let alternatives: Vec<_> = fx
            .carriers_ever()
            .await
            .into_iter()
            .filter(|s| s.target == original.target && s.schedule_id != a_id)
            .collect();
        let [b] = &alternatives[..] else {
            panic!("one B: {alternatives:?}")
        };
        assert_eq!(
            b.phase,
            SchedulePhase::Active,
            "a different recorded id cannot release B: {pass:?}"
        );
        assert_eq!(fx.occurrences_not_ended(b).await.len(), 1);
        assert!(!pass.carriers_ended.contains(&b.schedule_id.to_string()));

        // Restart the executor. Only after the waiter is paid may a new
        // lookup collect even a duplicate that the wait never recorded.
        let host = fx.start(&adapter);
        for paid_id in [id, other_id] {
            fx.until_the_wait(paid_id, "member wake recorded", |wait| {
                wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
            })
            .await;
        }
        host.shutdown().await;
        assert!(WorkWaitMachine::permits_timer_retirement(
            &fx.stored(id).await
        ));
        fx.close(last).await;
        let cleanup = adapter
            .deliver_owed_workgraph_wakes()
            .await
            .expect("cleanup scan");
        assert_eq!(fx.phase_of(a).await, SchedulePhase::Deleted, "{cleanup:?}");
        assert_eq!(
            fx.phase_of(&b.schedule_id.to_string()).await,
            SchedulePhase::Deleted,
            "{cleanup:?}"
        );
    }

    #[tokio::test]
    async fn unpaid_carrier_survives_stale_record_after_replacement_write_fails() {
        another_scan_must_keep_the_unpaid_carrier(true).await;
    }

    #[tokio::test]
    async fn unpaid_carrier_survives_a_real_duplicate_until_the_wait_is_paid() {
        another_scan_must_keep_the_unpaid_carrier(false).await;
    }

    /// The recipient runtimes survive loss of the wait host. Both commit
    /// orders use SQLite and a real timer. Keep the recording fault through
    /// startup and timer replay so neither can rely on an earlier record.
    #[tokio::test]
    async fn sqlite_wait_replays_lost_admissions_under_the_same_keys_in_both_commit_orders() {
        for close_first in [false, true] {
            let dir = tempfile::tempdir().expect("private workgraph");
            let path = dir.path().join("lost-record.sqlite3");
            let open_rows = || -> Arc<dyn WorkGraphStore> {
                Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open"))
            };
            let sessions = Arc::new(RecordingSessionHost {
                runtimes: Some(Default::default()),
                ..Default::default()
            });
            let waiter = SessionId::new();
            let owner = SessionId::new();
            let make_host = |fx: &Fixture| {
                let store = Arc::new(StoreThatCannotDecideForAWhile {
                    rows: fx.wg_store.clone(),
                    undecided: Mutex::new(Some(Undecided::DeliveryRecord)),
                });
                let adapter = SharedScheduleTargetAdapter::new(
                    fx.schedules.clone(),
                    sessions.clone(),
                    fx.mobs.clone(),
                )
                .with_workgraph_waits(store.clone());
                (store, Arc::new(adapter))
            };
            let (schedules, wait_id, timer, prior) = {
                let fx = fixture_over_in(open_rows(), REALM);
                let (_store, adapter) = make_host(&fx);
                let host = fx.start(&adapter);
                let item = fx
                    .item_claimed_by("held while waiting", session_owner(&owner))
                    .await;
                let deadline = soon(2000);
                let receipt = open_wait(&fx.tools_of_session(&waiter), &item, deadline).await;
                let wait_id = wait_id_of(&receipt);
                host.shutdown().await;

                // The two durable commits race independently of the
                // schedule driver. Its original timer is still pending.
                if close_first {
                    fx.close(&item).await;
                }
                let pass = adapter
                    .observe_and_deliver_workgraph_wakes(
                        deadline + chrono::Duration::milliseconds(1),
                    )
                    .await
                    .expect("wait host");
                if !close_first {
                    fx.close(&item).await;
                }
                let prior = fx.stored(&wait_id).await;
                assert!(if close_first {
                    matches!(prior.status, WorkWaitStatus::Satisfied { .. })
                } else {
                    matches!(
                        prior.status,
                        WorkWaitStatus::TimedOut { owner: Some(_), .. }
                    )
                });
                let count = if close_first { 1 } else { 2 };
                assert_eq!(prior.undelivered_wakes().len(), count);
                assert_eq!(sessions.delivered().len(), count);
                assert_eq!(pass.still_owed.len(), count);
                assert!(
                    pass.still_owed
                        .iter()
                        .all(|wake| wake.reason == WorkWaitWakeOwedReason::DeliveryNotRecorded)
                );
                (fx.schedules.clone(), wait_id, timer_of(&receipt), prior)
            };

            let mut fx = fixture_over_in(open_rows(), REALM);
            fx.schedules = schedules;
            assert_eq!(fx.stored(&wait_id).await, prior);
            let (store, adapter) = make_host(&fx);
            if !close_first {
                // The restored host has no admission reply and now cannot
                // read the audience. Only the reduced waiter wake may be
                // retried. No fresh admission is made for either key.
                let before = sessions.attempts().len();
                store.cannot_decide(Some(Undecided::DeliveryRecordAndAudience));
                let outage = adapter
                    .deliver_owed_workgraph_wakes()
                    .await
                    .expect("restore pass");
                assert!(outage.still_owed.iter().any(|wake| {
                    wake.wake_key == holders_key(&wait_id)
                        && wake.reason == WorkWaitWakeOwedReason::NotWakeableNow
                }));
                assert_eq!(
                    &sessions.attempts()[before..],
                    &[format!("workgraph-wait:{wait_id}:waiter")]
                );
                assert_eq!(sessions.delivered().len(), 2);
                assert_eq!(fx.stored(&wait_id).await, prior);
                store.cannot_decide(Some(Undecided::DeliveryRecord));
            }
            let before = sessions.attempts().len();
            let host = fx.start(&adapter);
            until("startup redrives each unrecorded wake", || {
                sessions.attempts().len() >= before + prior.undelivered_wakes().len()
            })
            .await;
            fx.until_the_timer_completed(&timer).await;
            assert_eq!(fx.stored(&wait_id).await, prior);
            assert_eq!(
                fx.phase_of(&timer).await,
                meerkat_schedule::SchedulePhase::Active
            );
            store.cannot_decide(None);
            fx.until_the_wait(&wait_id, "the original admissions are recorded", |wait| {
                wait.undelivered_wakes().is_empty()
            })
            .await;
            host.shutdown().await;
            let settled = fx.stored(&wait_id).await;
            assert_eq!(settled.status, prior.status);
            assert!(meerkat_workgraph::WorkWaitMachine::permits_timer_retirement(&settled));

            let attempts = sessions.attempts();
            let admissions = sessions.delivered();
            let runtimes = sessions
                .runtimes
                .as_ref()
                .expect("recipient runtimes")
                .lock()
                .await;
            assert_eq!(admissions.len(), prior.undelivered_wakes().len());
            assert_eq!(runtimes.len(), admissions.len());
            for wake in prior.undelivered_wakes() {
                let session = if wake.recipient.kind() == WorkWaitWakeRecipientKind::Owner {
                    &owner
                } else {
                    &waiter
                };
                assert!(attempts.iter().filter(|key| **key == wake.wake_key).count() >= 3);
                assert!(admissions.iter().any(
                    |admitted| &admitted.session_id == session && admitted.key == wake.wake_key
                ));
                let runtime = runtimes.get(session).expect("session admitted a wake");
                assert!(
                    runtime
                        .input_id_for_idempotency_key(&wake.wake_key)
                        .is_some()
                );
                assert_eq!(
                    runtime
                        .stored_input_states_snapshot()
                        .expect("inputs")
                        .len(),
                    1
                );
                assert_eq!(
                    settled.wake_state(wake.recipient.kind()),
                    WorkWaitWakeState::Delivered
                );
            }
        }
    }

    /// The control of the rows above: the decided case behind the same
    /// reason. A wait on a checklist tells its details only to a reader of
    /// every audience of the namespace. A holder that is given the item and
    /// is no such reader has its wake judged "details not readable" too,
    /// and it is given the item. Such a holder is woken as in every
    /// release, with the reduced form: that the wait on the item, named by
    /// its id, ended. Judging the holder alone before it is told changes
    /// nothing for it.
    #[tokio::test]
    async fn a_holder_that_is_given_its_item_and_not_its_checklist_keeps_the_reduced_wake() {
        use meerkat_workgraph::{
            CreateWorkItemRequest, LinkWorkItemsRequest, ObserveWaitDeadlineRequest,
            OpenWorkWaitRequest,
        };

        let realm = realm_of("crew");
        let store = MemoryWorkGraphStore::new();
        store
            .opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let fx = fixture_over_in(Arc::new(store), &realm);
        let adapter = fx.adapter();
        fx.mobs.enroll("crew", "scout", &SessionId::new());
        // The host's own value opens the wait: a wait on a checklist is
        // opened only for a reader of every audience.
        let as_the_host = fx
            .wg
            .clone()
            .with_audience_grant(WorkGraphAudienceGrant::host());
        let parent = fx
            .item_claimed_by(
                "checklist its holder runs late on",
                member_key("crew", "scout"),
            )
            .await;
        let parent_id: WorkItemId =
            serde_json::from_value(parent["id"].clone()).expect("an item id");
        let entry: CreateWorkItemRequest =
            serde_json::from_value(json!({ "title": "an entry of the checklist" }))
                .expect("create request");
        let entry = as_the_host.create(entry).await.expect("create the entry");
        let link: LinkWorkItemsRequest = serde_json::from_value(json!({
            "kind": "parent",
            "from_id": entry.id,
            "to_id": parent_id,
        }))
        .expect("link request");
        as_the_host.link(link).await.expect("link the entry");
        let wait: OpenWorkWaitRequest = serde_json::from_value(json!({
            "id": parent_id,
            "until": "closed",
            "on": "checklist",
            "deadline_at": Utc::now() + chrono::Duration::hours(1),
            "waiter": { "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } },
        }))
        .expect("wait request");
        let wait = as_the_host.open_wait(wait).await.expect("open the wait");
        let observed_at = wait.deadline_at + chrono::Duration::seconds(1);
        let observation: ObserveWaitDeadlineRequest = serde_json::from_value(json!({
            "wait_id": wait.wait_id,
            "observed_at": observed_at,
        }))
        .expect("observation request");
        as_the_host
            .observe_wait_deadline(observation)
            .await
            .expect("observe the deadline");

        // A member's wake is delivered inside a fired occurrence: the first
        // pass arms the carrier, and the pass made inside an occurrence of
        // it delivers.
        let armed = adapter
            .observe_and_deliver_workgraph_wakes(observed_at)
            .await
            .expect("the adapter serves waits");
        assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
        let own = an_occurrence_of_the_one_carrier(&fx).await;
        let pass = adapter
            .deliver_owed_workgraph_wakes_within(&own)
            .await
            .expect("the adapter serves waits");

        let handed = fx.mobs.delivered();
        let [delivery] = &handed[..] else {
            panic!("the holder's mob host is handed one delivery: {handed:?}; the pass: {pass:?}");
        };
        let (words, _facts_line) = delivery
            .prompt
            .rsplit_once('\n')
            .expect("words, then the facts line");
        assert_eq!(words, format!("A wait on work item {parent_id} ended."));
        let facts = member_wake_facts(delivery);
        assert_eq!(facts["reason"], json!("details_not_readable"), "{facts}");
        assert_eq!(facts["item_id"], json!(parent_id.to_string()), "{facts}");
    }
}

/// A completed item and a reassigned one both have old timeout records.
/// Recovery must keep the old recipients separate from a fresh wait on the
/// reassigned item, even when the same session waits again.
async fn historical_owner_wakes(mut fx: Fixture) {
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let tools = fx.tools_of_session(&waiter);
    let first = fx
        .item_claimed_by("build", json!({"kind": "principal", "id": "svc:builder"}))
        .await;
    let second = fx.item_claimed_by("release", agent_named("release")).await;
    let deadline = Utc::now() + chrono::Duration::hours(1);
    let build = wait_id_of(&open_wait(&tools, &first, deadline).await);
    let release = wait_id_of(&open_wait(&tools, &second, deadline).await);
    host.shutdown().await;

    let timed_out = fx.stored(&release).await.due_at();
    clock.set(timed_out);
    let initial = adapter
        .observe_and_deliver_workgraph_wakes(timed_out)
        .await
        .expect("wait host");
    assert!(initial.failures.is_empty(), "{initial:?}");
    assert_eq!(initial.delivered.len(), 2);
    let builder = fx.stored(&build).await;
    let legacy = fx.stored(&release).await;
    for old in [&builder, &legacy] {
        assert!(matches!(old.status, WorkWaitStatus::TimedOut { .. }));
        assert_eq!(
            old.wake_state(WorkWaitWakeRecipientKind::Waiter),
            WorkWaitWakeState::Delivered
        );
        assert_eq!(
            old.wake_state(WorkWaitWakeRecipientKind::Owner),
            WorkWaitWakeState::Owed
        );
    }

    fx.close(&first).await;
    let released = fx
        .tool(
            "workgraph_release",
            json!({
                "id": second["id"], "expected_revision": second["revision"]
            }),
        )
        .await;
    let owner = SessionId::new();
    let claimed = fx
        .tool(
            "workgraph_claim",
            json!({
                "id": second["id"], "expected_revision": released["item"]["revision"],
                "owner": { "key": session_owner(&owner) }
            }),
        )
        .await;
    let host = fx.start(&adapter);
    let fresh = wait_id_of(
        &open_wait(
            &tools,
            &claimed["item"],
            deadline + chrono::Duration::hours(1),
        )
        .await,
    );
    host.shutdown().await;
    drop(adapter);
    assert_ne!(fresh, release);
    assert_eq!(fx.sessions.attempts().len(), 2);

    // The new host starts with the fresh wait due. Neither of the historical
    // wakes may be retargeted to the current owner or re-wake the waiter.
    fx.sessions = Arc::new(RecordingSessionHost::default());
    clock.set(fx.stored(&fresh).await.due_at());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    fx.until_the_wait(&fresh, "fresh waiter and owner woken on startup", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
            && wait.wake_state(WorkWaitWakeRecipientKind::Owner) == WorkWaitWakeState::Delivered
    })
    .await;
    // Join the startup pass on its lock before shutting down the driver.
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("wait host");
    host.shutdown().await;
    assert!(
        pass.failures.is_empty() && pass.reported.is_empty(),
        "{pass:?}"
    );
    assert!(
        pass.delivered.is_empty() && !pass.owes_a_redrive(),
        "{pass:?}"
    );
    assert_eq!(pass.still_owed.len(), 2);
    assert_eq!(
        owed_under(&pass, &holders_key(&build)).reason,
        WorkWaitWakeOwedReason::NotDeliveredByThisHost
    );
    assert_eq!(
        owed_under(&pass, &holders_key(&release)).reason,
        WorkWaitWakeOwedReason::NoMemberWokenHere
    );
    assert_eq!(fx.stored(&build).await, builder);
    assert_eq!(fx.stored(&release).await, legacy);

    // Only the legacy name ages out. A fresh host still reads the principal
    // as owed, and the legacy wake's false delivery bit cannot revive it.
    clock.set(may_end_at(&legacy));
    let aged = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("wait host");
    assert_eq!(aged.ended_undeliverable, vec![holders_key(&release)]);
    assert_eq!(
        holders_wake(&fx, REALM, &release).await,
        WorkWaitWakeState::Undeliverable
    );
    let restarted = fx.adapter_observing_at(&clock);
    let again = restarted
        .deliver_owed_workgraph_wakes()
        .await
        .expect("wait host");
    assert_eq!(again.reported, vec![holders_key(&build)]);
    assert_eq!(again.still_owed.len(), 1);
    assert!(
        !again.owes_a_redrive() && again.delivered.is_empty(),
        "{again:?}"
    );
    assert_eq!(fx.stored(&build).await, builder);
    assert!(fx.mobs.asked().is_empty() && fx.mobs.attempts().is_empty());
    assert_eq!(fx.sessions.attempts().len(), 2);
    let delivered = fx.sessions.delivered();
    assert!(
        delivered.iter().any(|wake| wake.session_id == waiter
            && wake.key == format!("workgraph-wait:{fresh}:waiter"))
    );
    assert!(
        delivered
            .iter()
            .any(|wake| wake.session_id == owner && wake.key == holders_key(&fresh))
    );
}

#[tokio::test]
async fn historical_owner_wakes_do_not_displace_a_fresh_wait_on_restart() {
    historical_owner_wakes(fixture()).await;
    let dir = tempfile::tempdir().expect("temp dir");
    let store = meerkat_workgraph::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
        .expect("open WorkGraph");
    historical_owner_wakes(fixture_over(Arc::new(store))).await;
}

/// A member delivery begins before the deadline plus the fixed age. While
/// the answer is in flight, another host observes the age and the wait ends
/// its owner wake. The first host must not report a second end or a delivery
/// that the wait did not record.
#[tokio::test]
async fn a_late_member_answer_cannot_claim_a_wake_already_ended_by_recovery() {
    for refusal in [None, Some(DeliveryFailureReason::TargetMissing)] {
        let realm = realm_of("crew");
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("workgraph.sqlite3");
        let open_store = || {
            Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open WorkGraph"))
        };
        let fx = fixture_over_in(open_store(), &realm);
        fx.mobs.enroll("crew", "release", &SessionId::new());
        let clock = SetClock::at(Utc::now());
        let adapter = fx.adapter_observing_at(&clock);
        let host = fx.start(&adapter);
        let item = fx.item_claimed_by("release", agent_named("release")).await;
        let deadline = Utc::now() + chrono::Duration::hours(1);
        let wait_id =
            wait_id_of(&open_wait(&fx.tools_of_session(&SessionId::new()), &item, deadline).await);
        host.shutdown().await;
        let wait = stored_in(&fx, &realm, &wait_id).await;
        let end = may_end_at(&wait);
        let before = end - chrono::Duration::seconds(1);
        clock.set(before);
        let initial = adapter
            .observe_and_deliver_workgraph_wakes(before)
            .await
            .expect("wait host");
        assert_eq!(
            initial.delivered,
            vec![format!("workgraph-wait:{wait_id}:waiter")]
        );
        let occurrence = an_occurrence_of_the_one_carrier(&fx).await;
        let gate = Arc::new(Gate::default());
        *fx.mobs.gate.lock().expect("gate") = Some(gate.clone());
        *fx.mobs.refuse_with.lock().expect("refusal") = refusal;
        let recovery = SharedScheduleTargetAdapter::new(
            fx.schedules.clone(),
            fx.sessions.clone(),
            fx.mobs.clone(),
        )
        .with_workgraph_waits_observed_by(open_store(), clock.source());
        let pending = adapter.deliver_owed_workgraph_wakes_within(&occurrence);
        tokio::pin!(pending);
        tokio::select! {
            () = gate.entered.notified() => {}
            pass = &mut pending => panic!("expected a member delivery in flight: {pass:?}"),
        }
        clock.set(end);
        let recovered = recovery
            .deliver_owed_workgraph_wakes()
            .await
            .expect("wait host");
        gate.release.notify_one();
        let late = pending.await.expect("wait host");
        assert_eq!(recovered.ended_undeliverable, vec![holders_key(&wait_id)]);
        assert_eq!(
            holders_wake(&fx, &realm, &wait_id).await,
            WorkWaitWakeState::Undeliverable
        );
        assert_eq!(fx.mobs.attempts(), vec![holders_key(&wait_id)]);
        assert_eq!(fx.mobs.delivered().len(), usize::from(refusal.is_none()));
        assert!(
            late.delivered.is_empty()
                && late.ended_undeliverable.is_empty()
                && late.still_owed.is_empty()
                && !late.owes_a_redrive(),
            "{late:?}"
        );
    }
}
