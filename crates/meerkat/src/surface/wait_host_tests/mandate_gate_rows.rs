//! The schedule mandate gate comes before what a host knows about a wake's
//! recipient by itself.
//!
//! A session's wake: where a host's gate refuses it, what the session host
//! states about its own host (it never delivers a wake to the session, it
//! has no record of the session, it cannot read or probe the session right
//! now) is not acted on. The wake stays owed with the mandate's reason,
//! reported once: the wait is told nothing, no carrier is armed for an age,
//! the wake does not age and no pass asks for a redrive. Where the gate
//! passes the wake, the same fact is acted on as on any other host.
//!
//! A member's wake: a host that binds an agent judges it by its wait's
//! timers, as it judges a session's wake, outside an occurrence and inside
//! one. A wake of a wait another agent's mandate holds gets no carrier and
//! no delivery there, and the mob host is asked nothing for it.

use super::*;

/// What a session host states about a session, as a fact about its own host.
#[derive(Clone, Copy)]
enum HostFact {
    /// This host never delivers a wake to the session.
    NeverDeliveredHere,
    /// This host has no record of the session.
    NotFoundHere,
    /// This host cannot read the session's standing right now.
    StandingUnread,
    /// This host cannot probe the session right now.
    ProbeFails,
}

impl HostFact {
    /// From now on the fixture's session host states the fact of `session`.
    fn stated_of(self, fx: &Fixture, session: &SessionId) {
        let sessions = match self {
            Self::NeverDeliveredHere => &fx.sessions.never_delivered,
            Self::NotFoundHere => &fx.sessions.missing,
            Self::StandingUnread => &fx.sessions.standing_unread,
            Self::ProbeFails => &fx.sessions.probe_fails,
        };
        sessions
            .lock()
            .expect("sessions the fact is stated of")
            .push(session.clone());
    }

    /// Whether a host whose gate passes the wake ages it on this fact. A
    /// session that cannot be read right now is asked for again instead.
    fn ages(self) -> bool {
        matches!(self, Self::NeverDeliveredHere | Self::NotFoundHere)
    }

    /// The reason a host whose gate passes the wake leaves it owed with.
    fn owed_reason(self) -> WorkWaitWakeOwedReason {
        match self {
            Self::NeverDeliveredHere => WorkWaitWakeOwedReason::NeverDeliveredHere,
            Self::NotFoundHere => WorkWaitWakeOwedReason::RecipientNotFound,
            Self::StandingUnread | Self::ProbeFails => WorkWaitWakeOwedReason::NotWakeableNow,
        }
    }

    /// The wake past the age on a host whose gate passes it.
    fn past_the_age(self) -> WorkWaitWakeState {
        match self {
            Self::NeverDeliveredHere => WorkWaitWakeState::Undeliverable,
            Self::NotFoundHere => WorkWaitWakeState::OwnerNotFound,
            Self::StandingUnread | Self::ProbeFails => WorkWaitWakeState::Owed,
        }
    }
}

/// The adapter of a host over `schedules` that serves the waits of the
/// fixture's store, whose session host binds `bound`, if given, onto its
/// scheduled sessions, and whose passes observe the waits at the time
/// `clock` holds.
pub(super) fn governed_adapter_observing_at(
    fx: &Fixture,
    schedules: &ScheduleService,
    bound: Option<&meerkat_core::PrincipalRef>,
    clock: &SetClock,
) -> Arc<SharedScheduleTargetAdapter> {
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = fx.mobs.clone();
    let adapter = SharedScheduleTargetAdapter::new(schedules.clone(), session_host, mob_host)
        .with_workgraph_waits_observed_by(Arc::clone(&fx.wg_store), clock.source());
    Arc::new(match bound {
        Some(agent) => adapter.with_session_agent_binding(Arc::new(BoundAgent(agent.clone()))),
        None => adapter,
    })
}

/// The reason a pass left the wake `key` owed with, if it left it owed.
fn owed_reason(pass: &WorkWaitDeliveryPass, key: &str) -> Option<WorkWaitWakeOwedReason> {
    pass.still_owed
        .iter()
        .find(|owed| owed.wake_key == key)
        .map(|owed| owed.reason)
}

/// The wakes a pass ended: as undeliverable, and as wakes whose owner no
/// host found.
fn ended(pass: &WorkWaitDeliveryPass) -> (Vec<String>, Vec<String>) {
    (
        pass.ended_undeliverable.clone(),
        pass.ended_owner_not_found.clone(),
    )
}

/// The waiter's wake as the wait's record holds it.
async fn wake_of(fx: &Fixture, wait_id: &str) -> WorkWaitWakeState {
    fx.stored(wait_id)
        .await
        .wake_state(WorkWaitWakeRecipientKind::Waiter)
}

/// Redefine the timer `timer` through the schedule service of another agent
/// than the one a bound host fires for: the timer then records that agent's
/// mandate.
pub(super) async fn redefined_under_another_mandate(
    fx: &Fixture,
    timer: &meerkat_schedule::ScheduleId,
) {
    let another = mandate_agent("agent-b");
    fx.commissioning_for(&another)
        .update(
            timer,
            meerkat_schedule::UpdateScheduleRequest {
                description: Some("redefined under another mandate".to_string()),
                ..meerkat_schedule::UpdateScheduleRequest::default()
            },
        )
        .await
        .expect("the timer is redefined through another agent's service");
}

/// Two sessions wait under a host that binds the agent its service
/// commissions for, and the session host states `fact` of both. The timer of
/// the first wait is then redefined under another agent's mandate, so the
/// host's gate refuses that wait's wake while it fires the host's own
/// schedules; the second wait's timer stands, so the gate passes its wake.
///
/// The refused wake stays owed with the mandate's reason, reported once; no
/// carrier is armed for it; past the wait's deadline plus the age it is
/// still owed, on this host and on a host of the same stores that binds no
/// agent, so the wait was told nothing; and a pass that leaves only refused
/// wakes asks for no redrive. The passed wake is left owed with the fact's
/// own reason: a fact that ages a wake arms its carrier and ends it at the
/// age, as that fact ends a wake; a session that cannot be read right now
/// is asked for again and never ends. No delivery is asked at any time.
async fn the_gate_decides_before_a_fact_about_the_host(fact: HostFact) {
    let fx = fixture();
    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let clock = SetClock::at(Utc::now());
    let bound = governed_adapter_observing_at(&fx, &schedules, Some(&agent), &clock);
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&bound), "wait-host-tests");
    let far = Utc::now() + chrono::Duration::hours(1);
    let mut waits = Vec::new();
    for title in [
        "report whose timer another agent redefined",
        "report whose timer stands",
    ] {
        let session = SessionId::new();
        let item = fx.open_item(title).await;
        let receipt = open_wait(&fx.tools_of_session(&session), &item, far).await;
        let timer = meerkat_schedule::ScheduleId::parse(&timer_of(&receipt)).expect("timer id");
        waits.push((session, wait_id_of(&receipt), timer));
    }
    host.shutdown().await;
    let [
        (refused_session, refused_wait, refused_timer),
        (passed_session, passed_wait, _),
    ] = &waits[..]
    else {
        panic!("two waits");
    };
    let refused = format!("workgraph-wait:{refused_wait}:waiter");
    let passed = format!("workgraph-wait:{passed_wait}:waiter");

    redefined_under_another_mandate(&fx, refused_timer).await;
    for session in [refused_session, passed_session] {
        fact.stated_of(&fx, session);
    }
    let ends_at = fx.stored(refused_wait).await.deadline_at
        + owner_not_found_age()
        + chrono::Duration::milliseconds(1);

    // An hour before the time a wake that ages may end at, both waits have
    // timed out and owe their waiter the wake.
    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let first = bound
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let before_the_age = (
        owed_reason(&first, &refused),
        owed_reason(&first, &passed),
        first.reported.contains(&refused),
        first.carriers_armed.len(),
        fx.carriers().await.len(),
        first.owes_a_redrive(),
    );
    let second = bound
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let the_pass_after_it = (
        owed_reason(&second, &refused),
        second.reported.contains(&refused),
        second.carriers_armed.len(),
    );

    // A second past the time a wake that ages may end at.
    let late = ends_at + chrono::Duration::seconds(1);
    clock.set(late);
    let third = bound
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    let past_the_age = (
        ended(&third),
        owed_reason(&third, &refused),
        wake_of(&fx, refused_wait).await,
        wake_of(&fx, passed_wait).await,
    );
    // A host of the same stores that binds no agent fires no schedule of
    // its own: its gate refuses every wake.
    let unbound = governed_adapter_observing_at(&fx, &schedules, None, &clock);
    let elsewhere = unbound
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let on_a_host_that_binds_no_agent = (
        owed_reason(&elsewhere, &refused),
        ended(&elsewhere),
        elsewhere.carriers_armed.len(),
        elsewhere.owes_a_redrive(),
    );
    let later = bound
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let a_later_pass = (
        ended(&later),
        later.carriers_armed.len(),
        fx.carriers().await.len(),
        wake_of(&fx, refused_wait).await,
    );

    let mandate = Some(WorkWaitWakeOwedReason::ScheduleMandateRefused);
    let nothing_ended = (Vec::<String>::new(), Vec::<String>::new());
    let the_passed_wake_ended = match fact {
        HostFact::NeverDeliveredHere => (vec![passed.clone()], Vec::new()),
        HostFact::NotFoundHere => (Vec::new(), vec![passed.clone()]),
        HostFact::StandingUnread | HostFact::ProbeFails => nothing_ended.clone(),
    };
    let carriers_for_the_age = usize::from(fact.ages());
    assert_eq!(
        (
            before_the_age,
            the_pass_after_it,
            past_the_age,
            on_a_host_that_binds_no_agent,
            a_later_pass,
            fx.sessions.attempts(),
        ),
        (
            (
                mandate,
                Some(fact.owed_reason()),
                true,
                carriers_for_the_age,
                carriers_for_the_age,
                !fact.ages(),
            ),
            (mandate, false, 0),
            (
                the_passed_wake_ended,
                mandate,
                WorkWaitWakeState::Owed,
                fact.past_the_age(),
            ),
            (mandate, nothing_ended.clone(), 0, false),
            (nothing_ended, 0, 0, WorkWaitWakeState::Owed),
            Vec::<String>::new(),
        ),
        "before the age: the refused wake's reason, the passed wake's reason, the refused \
         wake reported, carriers armed, live carriers, a redrive asked; the pass after it: \
         the refused wake's reason, reported again, carriers armed; past the age: what ended \
         (as undeliverable, as owner not found), the refused wake's reason, the refused wake, \
         the passed wake; on a host that binds no agent: the refused wake's reason, what \
         ended, carriers armed, a redrive asked; a later pass: what ended, carriers armed, \
         live carriers, the refused wake; deliveries asked"
    );
}

/// The gate comes before the session host's statement that this host never
/// delivers a wake to the session.
#[tokio::test]
async fn a_wake_the_mandate_gate_refuses_is_not_aged_by_a_host_that_never_delivers_it() {
    the_gate_decides_before_a_fact_about_the_host(HostFact::NeverDeliveredHere).await;
}

/// The gate comes before the session host's answer that this host has no
/// record of the session.
#[tokio::test]
async fn a_wake_the_mandate_gate_refuses_is_not_aged_by_a_host_that_cannot_find_its_session() {
    the_gate_decides_before_a_fact_about_the_host(HostFact::NotFoundHere).await;
}

/// The gate comes before a failed read of the session's standing: a refused
/// wake is not left for a reason that a later pass would ask again for.
#[tokio::test]
async fn a_wake_the_mandate_gate_refuses_is_not_redriven_when_its_sessions_standing_is_unread() {
    the_gate_decides_before_a_fact_about_the_host(HostFact::StandingUnread).await;
}

/// The gate comes before a failed probe of the session.
#[tokio::test]
async fn a_wake_the_mandate_gate_refuses_is_not_redriven_when_its_sessions_probe_fails() {
    the_gate_decides_before_a_fact_about_the_host(HostFact::ProbeFails).await;
}

/// Two members' waits that owe their member a wake, over the stores of a
/// host that binds the agent its service commissions for.
struct MembersWaits {
    fx: Fixture,
    /// The adapter of the host that binds the agent.
    bound: Arc<SharedScheduleTargetAdapter>,
    /// The wake of the wait whose timer another agent redefined.
    refused: String,
    /// The wake of the wait whose timer stands, and its member's session.
    passed: String,
    passed_member: SessionId,
}

/// Two members of one mob wait under a host that binds the agent its
/// service commissions for. The timer of the first wait is then redefined
/// under another agent's mandate; the second wait's timer stands. Both
/// items are closed while no host runs, so each wait owes its member a wake.
async fn two_members_waits_one_under_another_agents_mandate() -> MembersWaits {
    let fx = fixture();
    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let bound = fx.adapter_under_a_mandate(&schedules, Some(&agent));
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&bound), "wait-host-tests");
    let far = Utc::now() + chrono::Duration::hours(1);
    let passed_member = SessionId::new();
    fx.mobs.enroll("crew", "scout", &SessionId::new());
    fx.mobs.enroll("crew", "guide", &passed_member);
    let mut waits = Vec::new();
    for (member, title) in [
        ("scout", "report whose timer another agent redefined"),
        ("guide", "report whose timer stands"),
    ] {
        let owner = WorkOwnerKey::mob_agent("crew", member).expect("member key");
        let item = fx.open_item(title).await;
        let receipt = open_wait(&fx.tools_of_owner(owner), &item, far).await;
        let timer = meerkat_schedule::ScheduleId::parse(&timer_of(&receipt)).expect("timer id");
        waits.push((item, wait_id_of(&receipt), timer));
    }
    host.shutdown().await;
    redefined_under_another_mandate(&fx, &waits[0].2).await;
    for (item, _, _) in &waits {
        fx.close(item).await;
    }
    let refused = format!("workgraph-wait:{}:waiter", waits[0].1);
    let passed = format!("workgraph-wait:{}:waiter", waits[1].1);
    MembersWaits {
        fx,
        bound,
        refused,
        passed,
        passed_member,
    }
}

/// Outside an occurrence, on a host that binds an agent. The member's wake
/// of the wait another agent's mandate holds gets no carrier: it is left
/// owed with the mandate's reason, reported once, and the mob host is asked
/// nothing. The member's wake of the bound agent's own wait waits for its
/// carrier, which is armed.
#[tokio::test]
async fn a_members_wake_of_another_agents_wait_gets_no_carrier_on_a_host_that_binds_an_agent() {
    let waits = two_members_waits_one_under_another_agents_mandate().await;
    let first = waits
        .bound
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let the_first_pass = (
        owed_reason(&first, &waits.refused),
        owed_reason(&first, &waits.passed),
        first.reported.contains(&waits.refused),
        first.awaiting_carrier,
        first.carriers_armed.len(),
    );
    let second = waits
        .bound
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        (
            the_first_pass,
            (
                owed_reason(&second, &waits.refused),
                second.reported.contains(&waits.refused),
                second.carriers_armed.len(),
            ),
            waits.fx.carriers().await.len(),
            waits.fx.mobs.asked(),
        ),
        (
            (
                Some(WorkWaitWakeOwedReason::ScheduleMandateRefused),
                Some(WorkWaitWakeOwedReason::AwaitsCarrier),
                true,
                1,
                1,
            ),
            (
                Some(WorkWaitWakeOwedReason::ScheduleMandateRefused),
                false,
                0,
            ),
            1,
            Vec::<&'static str>::new(),
        ),
        "the first pass: the refused wake's reason, the passed wake's reason, the refused \
         wake reported, wakes left to a carrier, carriers armed; the pass after it: the \
         refused wake's reason, reported again, carriers armed; live carriers; what the mob \
         host was asked"
    );
}

/// Inside a fired occurrence, on a host that binds an agent. The member of
/// the wait another agent's mandate holds is not woken and the mob host is
/// asked nothing for it: its wake is left owed with the mandate's reason,
/// reported once. The member of the bound agent's own wait is woken once.
#[tokio::test]
async fn a_members_wake_of_another_agents_wait_is_not_delivered_inside_an_occurrence_on_a_host_that_binds_an_agent()
 {
    let waits = two_members_waits_one_under_another_agents_mandate().await;
    let fired = timer_schedule_naming(&waits.fx, "wait_of_no_store").await;
    let occurrence = waits
        .fx
        .schedules
        .list_occurrences(&fired.schedule_id)
        .await
        .expect("occurrences")
        .remove(0);
    let first = waits
        .bound
        .deliver_owed_workgraph_wakes_within(&occurrence)
        .await
        .expect("the adapter serves waits");
    let second = waits
        .bound
        .deliver_owed_workgraph_wakes_within(&occurrence)
        .await
        .expect("the adapter serves waits");
    let woken: Vec<(SessionId, String)> = waits
        .fx
        .mobs
        .delivered()
        .into_iter()
        .map(|delivery| (delivery.session_id, delivery.key))
        .collect();
    assert_eq!(
        (
            (
                first.delivered.clone(),
                owed_reason(&first, &waits.refused),
                first.reported.contains(&waits.refused),
            ),
            (
                second.delivered.clone(),
                owed_reason(&second, &waits.refused),
                second.reported.contains(&waits.refused),
            ),
            woken,
            waits.fx.mobs.asked(),
        ),
        (
            (
                vec![waits.passed.clone()],
                Some(WorkWaitWakeOwedReason::ScheduleMandateRefused),
                true,
            ),
            (
                Vec::<String>::new(),
                Some(WorkWaitWakeOwedReason::ScheduleMandateRefused),
                false,
            ),
            vec![(waits.passed_member.clone(), waits.passed.clone())],
            vec![ASKED_HOLDING, ASKED_DELIVERY],
        ),
        "the first occurrence's pass: the wakes delivered, the refused wake's reason, the \
         refused wake reported; the pass after it: the same; the members woken; what the mob \
         host was asked, in order"
    );
}

/// The gate comes before a host's own statement that it wakes no member for
/// a recipient. Two waiters named by a name alone wait, in a realm that is
/// no mob's, under a host that binds the agent its service commissions for.
/// The timer of the first wait is then redefined under another agent's
/// mandate, so the host's gate refuses that wait's wake; the second wait's
/// timer stands, so the gate passes its wake.
///
/// The refused wake stays owed with the mandate's reason: no carrier is
/// armed for it, and past the wait's deadline plus the age it is still owed,
/// so the wait was told nothing. The passed wake is left owed as one this
/// host wakes no member for, its wait's carrier is armed for the age, and it
/// ends as undeliverable at the age. No pass asks for a redrive.
#[tokio::test]
async fn a_wake_the_mandate_gate_refuses_is_not_aged_by_a_host_that_wakes_no_member_for_its_recipient()
 {
    let fx = fixture();
    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let clock = SetClock::at(Utc::now());
    let bound = governed_adapter_observing_at(&fx, &schedules, Some(&agent), &clock);
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&bound), "wait-host-tests");
    let far = Utc::now() + chrono::Duration::hours(1);
    let mut waits = Vec::new();
    for (title, name) in [
        ("report whose timer another agent redefined", "first-name"),
        ("report whose timer stands", "second-name"),
    ] {
        let item = fx.open_item(title).await;
        let tools = fx.tools_of_owner(
            serde_json::from_value(json!({ "kind": "agent", "id": name })).expect("an agent key"),
        );
        let receipt = open_wait(&tools, &item, far).await;
        let timer = meerkat_schedule::ScheduleId::parse(&timer_of(&receipt)).expect("timer id");
        waits.push((wait_id_of(&receipt), timer));
    }
    host.shutdown().await;
    let [(refused_wait, refused_timer), (passed_wait, _)] = &waits[..] else {
        panic!("two waits");
    };
    let refused = format!("workgraph-wait:{refused_wait}:waiter");
    let passed = format!("workgraph-wait:{passed_wait}:waiter");
    redefined_under_another_mandate(&fx, refused_timer).await;
    let ends_at = fx.stored(refused_wait).await.deadline_at
        + owner_not_found_age()
        + chrono::Duration::milliseconds(1);

    // An hour before the time a wake that ages may end at, both waits have
    // timed out and owe their waiter the wake.
    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let first = bound
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let before_the_age = (
        owed_reason(&first, &refused),
        owed_reason(&first, &passed),
        first.carriers_armed.len(),
        fx.carriers().await.len(),
        first.owes_a_redrive(),
    );

    // A second past that time.
    let late = ends_at + chrono::Duration::seconds(1);
    clock.set(late);
    let second = bound
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    let past_the_age = (
        ended(&second),
        owed_reason(&second, &refused),
        wake_of(&fx, refused_wait).await,
        wake_of(&fx, passed_wait).await,
        second.owes_a_redrive(),
    );

    let mandate = Some(WorkWaitWakeOwedReason::ScheduleMandateRefused);
    assert_eq!(
        (before_the_age, past_the_age),
        (
            (
                mandate,
                Some(WorkWaitWakeOwedReason::NoMemberWokenHere),
                1,
                1,
                false,
            ),
            (
                (vec![passed], Vec::new()),
                mandate,
                WorkWaitWakeState::Owed,
                WorkWaitWakeState::Undeliverable,
                false,
            ),
        ),
        "before the age: the refused wake's reason, the passed wake's reason, carriers \
         armed, live carriers, a redrive asked; past the age: what ended (as undeliverable, \
         as owner not found), the refused wake's reason, the refused wake, the passed wake, \
         a redrive asked"
    );
}
