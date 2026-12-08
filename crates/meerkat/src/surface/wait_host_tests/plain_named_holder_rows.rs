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
//! name that names no member of that mob, a plain agent name in a realm that
//! is no mob's, and an owner of a kind no host wakes (a principal, a label,
//! a mob) wake nobody: the wait is told, the wake ends as undeliverable once
//! the wait's deadline plus the fixed age has passed, and the waiter reads
//! that end in the status of its wait.

use super::*;

/// The realm the members of the mob `mob` build in, and so the one realm
/// their WorkGraph tools write to.
fn realm_of(mob: &str) -> String {
    meerkat_core::mob_realm_id(mob)
        .expect("the realm of a mob")
        .as_str()
        .to_string()
}

/// The stores of one host whose WorkGraph tools write to `realm`.
fn fixture_in(realm: &str) -> Fixture {
    let wg_store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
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
async fn stored_in(fx: &Fixture, realm: &str, wait_id: &str) -> WorkWait {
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
async fn holders_wake(fx: &Fixture, realm: &str, wait_id: &str) -> WorkWaitWakeState {
    stored_in(fx, realm, wait_id)
        .await
        .wake_state(WorkWaitWakeRecipientKind::Owner)
}

/// The owner key an agent writes when it claims an item under a name alone.
fn agent_named(name: &str) -> Value {
    json!({ "kind": "agent", "id": name })
}

/// The key of the wake the wait `wait_id` owes the item's holder.
fn holders_key(wait_id: &str) -> String {
    format!("workgraph-wait:{wait_id}:owner")
}

/// The time a wake that ages may end at, counted as the wait counts it: from
/// the whole millisecond at or after the deadline.
fn may_end_at(wait: &WorkWait) -> DateTime<Utc> {
    wait.deadline_at + owner_not_found_age() + chrono::Duration::milliseconds(1)
}

/// A fired occurrence of the one live carrier, as a pass made by hand
/// delivers inside it; no driver fires it.
async fn an_occurrence_of_the_one_carrier(fx: &Fixture) -> Occurrence {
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
async fn a_wait_that_timed_out_on_an_item_held_by(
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
            && delivered[0].prompt.contains(", which you hold, ended: "),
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
/// at. At that time the carrier's own occurrence asks again and the wake
/// ends as undeliverable; the pass that follows deletes the carrier. The
/// waiter reads the holder's wake as owed before that time and as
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

/// A holder this host wakes nobody for, by its owner key and the wait's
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
        WorkWaitWakeOwedReason::NotDeliveredByThisHost,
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

/// An owner of a kind no host wakes: a principal, a label, a mob. In the
/// realm of a mob as in any other: the mob holds a member under the owner's
/// id, and a key of another kind does not name it.
#[tokio::test]
async fn a_holder_of_a_kind_no_host_wakes_ends_as_undeliverable_at_the_age() {
    for realm in [REALM.to_string(), realm_of("crew")] {
        for kind in ["principal", "label", "mob"] {
            let fx = fixture_in(&realm);
            fx.mobs.enroll("crew", "scout", &SessionId::new());
            a_holder_no_host_wakes_ends_as_undeliverable_at_the_age(
                &fx,
                &realm,
                json!({ "kind": kind, "id": "scout" }),
            )
            .await;
            assert!(
                fx.mobs.delivered().is_empty(),
                "a {kind} key names no member, in realm {realm}"
            );
        }
    }
}

/// Outside a fired occurrence a holder named by a plain name in a mob's
/// realm is a possible member: its wake waits for the wait's carrier, the
/// carrier is armed, the mob host is asked nothing and the wait is told
/// nothing. The pass here observes a day past the time the wake could end
/// at, so a wait that was told would end the wake in it. Inside the
/// carrier's occurrence the name is resolved and its member is woken once.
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

    let late = may_end_at(&stored_in(&fx, &realm, &wait_id).await) + chrono::Duration::days(1);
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

/// Control: a holder named by its canonical member key is woken once at the
/// deadline, in the realm of its mob as in any other.
#[tokio::test]
async fn a_holder_named_by_its_canonical_member_key_is_woken_once_at_the_deadline() {
    for realm in [realm_of("crew"), REALM.to_string()] {
        let fx = fixture_in(&realm);
        let adapter = fx.adapter();
        let scout = SessionId::new();
        fx.mobs.enroll("crew", "scout", &scout);
        let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
        let (_waiter, wait_id, _fired) = a_wait_that_timed_out_on_an_item_held_by(
            &fx,
            &adapter,
            &realm,
            json!({ "kind": "agent", "id": member.id }),
        )
        .await;

        let delivered = fx.mobs.delivered();
        assert_eq!(delivered.len(), 1, "in realm {realm}: {delivered:?}");
        assert_eq!(delivered[0].session_id, scout);
        assert_eq!(delivered[0].key, holders_key(&wait_id));
        assert_eq!(
            holders_wake(&fx, &realm, &wait_id).await,
            WorkWaitWakeState::Delivered
        );
    }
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
        WorkWaitWakeOwedReason::NotDeliveredByThisHost,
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
/// about the name and, asked, that it does not hold the mob. The wake ages
/// as a member's wake of such a mob does and ends as owner not found, never
/// as undeliverable; no delivery is asked.
#[tokio::test]
async fn a_plain_named_holder_in_the_realm_of_a_mob_no_host_holds_ends_as_owner_not_found_at_the_age()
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
    assert_eq!(pass.ended_owner_not_found, vec![key], "{pass:?}");
    assert!(pass.ended_undeliverable.is_empty(), "{pass:?}");
    assert_eq!(
        holders_wake(&fx, &realm, &wait_id).await,
        WorkWaitWakeState::OwnerNotFound
    );
    assert_eq!(
        (
            fx.mobs.asked_for(ASKED_NAMING),
            fx.mobs.asked_for(ASKED_HOLDING),
            fx.mobs.asked_for(ASKED_DELIVERY),
        ),
        (2, 2, 0),
        "each occurrence asks which member is named, then whether the mob is held, and \
         never a delivery: {:?}",
        fx.mobs.asked()
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody was woken");
}

/// A mob host that wraps another and passes on neither the question which
/// member a name names nor whether it holds a mob states no fact. The wake
/// of a holder named by its name stays owed with a reason that never ages
/// out: ten ages past the wait's deadline, inside a fired occurrence,
/// nothing ends it, no carrier is armed for an age and no redrive is owed.
/// The host under the wrapper is asked nothing, and nobody is woken.
#[tokio::test]
async fn a_mob_host_that_does_not_say_which_member_is_named_keeps_the_wake_owed_however_old() {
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
    let deadline = stored_in(&fx, &realm, &wait_id).await.deadline_at;

    let late = deadline + owner_not_found_age() * 10;
    clock.set(late);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(late)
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
            WorkWaitWakeOwedReason::NotDeliveredByThisHost,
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
            WorkWaitWakeOwedReason::NotDeliveredByThisHost,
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

/// The same for a waiter. A raw call names the waiter by an agent key that
/// holds a name alone, in the realm of a mob. The receipt speaks of the
/// key's form, which this host delivers no wake to. When the item closes,
/// the member of that mob the name names is woken once, through the wait's
/// carrier, with the words of a waiter's wake.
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
