//! The holder of an item that is named by its name, over the real mob host.
//!
//! A member that claims an item as itself writes an agent owner key that
//! holds its name and no mob. The item is in the realm of the member's mob,
//! so the wait host asks that mob's host which member the name names. A
//! name names the member whose id it is, and the member whose id is the name
//! in the one encoding of a name into a member id
//! ([`meerkat_mob::ids::member_id_for_name`]): a name with a character no
//! member id can spell (`team:alice`) names the member seated under its
//! encoding (`mk--team_calice`). The claim names the holder: the member it
//! names is woken, whoever made the call. A name no member of the mob has
//! wakes nobody, and its wake ends as undeliverable once the wait's deadline
//! plus the fixed age has passed. A member of a mob that is stopped keeps
//! its wake owed until that time, and gets it once if the mob runs again
//! before it; past that time a holder named by a name alone is not woken.

use super::*;

/// The rows' fixture. Real: the mob state with one mob and one turn-driven
/// member seated under `seated_as`, the mob schedule host, the WorkGraph
/// store with its tools, whose service writes to the realm of that mob as
/// its members' tools do, the schedule store and service, the schedule host
/// with its driver, and the facade's adapter serving the store's waits.
/// Stand-ins: the session service under the mob is the mock one of this
/// module (it records the turns it starts), and the adapter's session host
/// delivers nothing.
struct HolderFixture {
    svc: Arc<MockSessionSvc>,
    state: Arc<MobMcpState>,
    mob_id: MobId,
    holder: AgentIdentity,
    wg_store: Arc<dyn meerkat::WorkGraphStore>,
    wg: meerkat::WorkGraphService,
    realm: String,
    schedules: meerkat_schedule::ScheduleService,
    host: meerkat::surface::ScheduleHostHandle,
}

async fn holder_fixture(mob_name: &str, seated_as: &str) -> HolderFixture {
    holder_fixture_observing_at(mob_name, seated_as, Arc::new(chrono::Utc::now)).await
}

/// The fixture whose wait host observes the waits at the time `clock`
/// answers: a row reaches what depends on a wait's age without waiting for
/// it. Everything else reads the system clock.
async fn holder_fixture_observing_at(
    mob_name: &str,
    seated_as: &str,
    clock: meerkat::surface::WorkGraphWaitClock,
) -> HolderFixture {
    let svc = Arc::new(MockSessionSvc::new());
    let holder = AgentIdentity::from(seated_as);
    let mut definition = explicit_definition(mob_name);
    if let Some(meerkat_mob::ProfileBinding::Inline(profile)) =
        definition.profiles.get_mut(&ProfileName::from("worker"))
    {
        profile.external_addressable = true;
    }
    let state = Arc::new(
        MobMcpState::new(svc.clone(), meerkat_mob::MobControlPrincipal::Owner)
            .expect("construct runtime authority"),
    );
    let mob_id = state
        .mob_create_definition(definition)
        .await
        .expect("create the mob");
    let realm = meerkat_core::mob_realm_id(mob_id.as_str())
        .expect("the realm of the mob")
        .as_str()
        .to_string();
    let wg_store: Arc<dyn meerkat::WorkGraphStore> = Arc::new(meerkat::MemoryWorkGraphStore::new());
    let wg = meerkat::WorkGraphService::with_scope(
        Arc::clone(&wg_store),
        realm.as_str(),
        meerkat::WorkNamespace::new("default").expect("namespace"),
    );
    let schedules = meerkat_schedule::ScheduleService::new(Arc::new(
        meerkat_schedule::MemoryScheduleStore::new(),
    ));
    let adapter = Arc::new(
        meerkat::surface::SharedScheduleTargetAdapter::new(
            schedules.clone(),
            Arc::new(NoSessionWakeHost),
            Arc::new(MobMcpScheduleHost::new(state.clone())),
        )
        .with_workgraph_waits_observed_by(Arc::clone(&wg_store), clock),
    );
    let host = meerkat::surface::spawn_schedule_host(
        schedules.clone(),
        adapter,
        "plain-named-holder-rows",
    );
    let fx = HolderFixture {
        svc,
        state,
        mob_id,
        holder,
        wg_store,
        wg,
        realm,
        schedules,
        host,
    };
    fx.seat(seated_as).await;
    fx
}

/// The waiter of every wait of these rows: a label, which no host wakes, so
/// a turn the mock session service starts after a wait opened is a holder's.
fn the_waiter() -> serde_json::Value {
    json!({ "kind": "owner", "owner_key": { "kind": "label", "id": "nobody-to-wake" } })
}

impl HolderFixture {
    /// Seat one turn-driven member under `seated_as` in the fixture's mob
    /// and answer its current session.
    async fn seat(&self, seated_as: &str) -> SessionId {
        let member = AgentIdentity::from(seated_as);
        self.state
            .mob_spawn(
                &self.mob_id,
                ProfileName::from("worker"),
                member.clone(),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .expect("spawn the member");
        self.state
            .mob_resolve_bridge_session_id(&self.mob_id, &member)
            .await
            .expect("resolve the member's session")
            .expect("the member has a session")
    }

    /// The current session of the member the fixture was built with.
    async fn holders_session(&self) -> SessionId {
        self.state
            .mob_resolve_bridge_session_id(&self.mob_id, &self.holder)
            .await
            .expect("resolve the member's session")
            .expect("the member has a session")
    }

    async fn workgraph_tool(&self, name: &str, args: serde_json::Value) -> serde_json::Value {
        let surface = meerkat::WorkGraphToolSurface::new(self.wg.clone());
        let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw args");
        let outcome = surface
            .dispatch(ToolCallView {
                id: "plain-named-holder-row",
                name,
                args: raw.as_ref(),
            })
            .await
            .unwrap_or_else(|error| panic!("{name} through the tool surface: {error:?}"));
        serde_json::from_str(&outcome.result.text_content()).expect("the tool result as JSON")
    }

    /// An item claimed under the agent owner key that holds `typed` and no
    /// mob, and a wait on it whose deadline passes in a moment
    /// ([`Self::an_item_claimed_as`], [`Self::a_wait_on`]). Answers the
    /// wait's id and the id of its timer's schedule.
    async fn a_wait_on_an_item_claimed_as(&self, typed: &str) -> (String, String) {
        let item = self.an_item_claimed_as(typed).await;
        self.a_wait_on(&item).await
    }

    /// An item claimed under the agent owner key that holds `typed` and no
    /// mob, as the create answered it.
    async fn an_item_claimed_as(&self, typed: &str) -> serde_json::Value {
        let item = self
            .workgraph_tool(
                "workgraph_create",
                json!({ "title": "report its holder runs late on", "answer": "full" }),
            )
            .await["item"]
            .clone();
        self.workgraph_tool(
            "workgraph_claim",
            json!({
                "id": item["id"],
                "expected_revision": item["revision"],
                "owner": { "key": { "kind": "agent", "id": typed } },
            }),
        )
        .await;
        item
    }

    /// A wait on `item` whose deadline passes in a moment. The waiter is a
    /// label, which no host wakes: a turn the mock session service starts
    /// after this is the holder's. Answers the wait's id and the id of its
    /// timer's schedule.
    async fn a_wait_on(&self, item: &serde_json::Value) -> (String, String) {
        let receipt = self
            .workgraph_tool(
                "workgraph_wait",
                json!({
                    "id": item["id"],
                    "until": "closed",
                    "deadline_at": chrono::Utc::now() + chrono::Duration::milliseconds(600),
                    "waiter": the_waiter(),
                }),
            )
            .await;
        let named = |member: &str| {
            receipt
                .pointer(member)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("the receipt holds {member}: {receipt}"))
                .to_string()
        };
        (named("/wait/wait_id"), named("/timer_schedule_id"))
    }

    /// Wait until the timer `timer` has completed its one run: the run that
    /// timed the wait out and delivered, inside its occurrence, what the
    /// wait owes a member.
    async fn until_the_timer_completed(&self, timer: &str) {
        let schedule_id = meerkat_schedule::ScheduleId::parse(timer).expect("schedule id");
        let deadline = Instant::now() + Duration::from_mins(1);
        loop {
            let occurrences = self
                .schedules
                .list_occurrences(&schedule_id)
                .await
                .expect("occurrences of the timer");
            if occurrences
                .iter()
                .any(|occurrence| occurrence.phase == meerkat_schedule::OccurrencePhase::Completed)
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the wait's timer never completed its run: {occurrences:?}"
            );
            sleep(Duration::from_millis(25)).await;
        }
    }

    /// The wait `wait_id` as the store holds it, as JSON.
    async fn stored(&self, wait_id: &str) -> serde_json::Value {
        let wait = self
            .wg_store
            .get_wait(
                &self.realm,
                &meerkat::WorkNamespace::new("default").expect("namespace"),
                &serde_json::from_value(json!(wait_id)).expect("a wait id"),
            )
            .await
            .expect("read the wait")
            .expect("the wait is stored");
        serde_json::to_value(&wait).expect("the wait as JSON")
    }

    /// How the wake the wait `wait_id` owes the item's holder ended, as the
    /// wait's record holds it: delivered, undeliverable, owner not found.
    async fn how_the_holders_wake_ended(&self, wait_id: &str) -> (bool, bool, bool) {
        let stored = self.stored(wait_id).await;
        let flag = |name: &str| {
            stored["machine_state"][name]
                .as_bool()
                .unwrap_or_else(|| panic!("the wait's machine state holds {name}: {stored}"))
        };
        (
            flag("owner_wake_delivered"),
            flag("owner_wake_undeliverable"),
            flag("owner_wake_owner_not_found"),
        )
    }

    /// Wait until the record of the wait `wait_id` reads its holder's wake
    /// as `ended` reads it.
    async fn until_the_holders_wake(&self, wait_id: &str, what: &str, ended: (bool, bool, bool)) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while self.how_the_holders_wake_ended(wait_id).await != ended {
            assert!(
                Instant::now() < deadline,
                "the holder's wake never reached: {what}; the wait is {}",
                self.stored(wait_id).await
            );
            sleep(Duration::from_millis(25)).await;
        }
    }

    /// The word for the wake the wait `wait_id` owes the item's holder, as
    /// its waiter reads it through the status tool.
    async fn holders_wake_as_the_waiter_reads_it(&self, wait_id: &str) -> serde_json::Value {
        let read = self
            .workgraph_tool(
                "workgraph_wait_status",
                json!({ "waiter": the_waiter(), "wait_id": wait_id }),
            )
            .await;
        let rows = read["waits"].as_array().expect("the waits of the answer");
        assert_eq!(rows.len(), 1, "the waiter reads its one wait: {read}");
        rows[0]["owner_wake"].clone()
    }

    /// Wait until the mock session service has started a turn after
    /// `before`, give a second one the time to start, and answer how many
    /// started.
    async fn turns_started_after(&self, before: u64) -> u64 {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.svc.start_turn_call_count() <= before {
            assert!(
                Instant::now() < deadline,
                "the delivered wake starts a turn of the holder"
            );
            sleep(Duration::from_millis(10)).await;
        }
        sleep(Duration::from_millis(1500)).await;
        self.svc.start_turn_call_count() - before
    }
}

/// A member seated under `seated_as` claims an item under the agent owner
/// key that holds `typed`, and a wait on the item times out through the
/// real schedule driver. The timer's own occurrence resolves the name
/// through the real mob host and wakes the member once, in its current
/// session, with the words of a holder's wake; the wait's record reads the
/// holder's wake as delivered.
async fn a_holder_claimed_as_is_woken_once(mob_name: &str, seated_as: &str, typed: &str) {
    let fx = holder_fixture(mob_name, seated_as).await;
    let session = fx.holders_session().await;
    let before = fx.svc.start_turn_call_count();
    let (wait_id, timer) = fx.a_wait_on_an_item_claimed_as(typed).await;

    fx.until_the_timer_completed(&timer).await;
    let stored = fx.stored(&wait_id).await;
    assert_eq!(
        stored["status"]["state"],
        json!("timed_out"),
        "the wait timed out: {stored}"
    );
    assert_eq!(
        stored["machine_state"]["owner_wake_delivered"],
        json!(true),
        "the holder named {typed}, seated as {seated_as}, is woken: its wake is recorded as \
         delivered: {stored}"
    );

    assert_eq!(
        fx.turns_started_after(before).await,
        1,
        "the holder is woken once, and nobody else"
    );
    let (woken, prompt) = fx
        .svc
        .last_start_turn()
        .await
        .expect("the wake started a turn");
    assert_eq!(woken, session, "the holder's current session is woken");
    assert!(
        prompt.starts_with("A wait on work item ")
            && prompt.contains(", which was held under your name then, ended: "),
        "the turn is the holder's wake: {prompt}"
    );
    fx.host.shutdown().await;
}

/// A member that claims as itself: a member whose name has a character no
/// member id can spell is seated under the name's encoding and claims under
/// its name.
#[tokio::test]
async fn a_holder_claimed_under_a_name_the_encoding_changes_is_woken_once_at_the_deadline() {
    let seated_as = meerkat_mob::ids::member_id_for_name("team:alice").into_owned();
    assert_eq!(seated_as, "mk--team_calice", "the name's encoding");
    a_holder_claimed_as_is_woken_once("holder-named-with-a-colon", &seated_as, "team:alice").await;
}

/// The same member, claimed under its member id as the roster holds it.
#[tokio::test]
async fn a_holder_claimed_under_its_encoded_member_id_is_woken_once_at_the_deadline() {
    let seated_as = meerkat_mob::ids::member_id_for_name("team:alice").into_owned();
    a_holder_claimed_as_is_woken_once("holder-named-by-its-id", &seated_as, &seated_as).await;
}

/// A member whose name is its member id claims under it.
#[tokio::test]
async fn a_holder_claimed_under_a_name_that_is_its_member_id_is_woken_once_at_the_deadline() {
    a_holder_claimed_as_is_woken_once("holder-named-plainly", "scout", "scout").await;
}

/// The claim names the holder. The mob holds two members; the item is
/// claimed under the name of the second, which is seated under the name's
/// encoding. That member is woken once, in its own current session, and the
/// other member is not.
#[tokio::test]
async fn a_claim_under_the_name_of_one_of_two_members_wakes_the_member_it_names() {
    let fx = holder_fixture("holder-named-among-two", "scout").await;
    let scout = fx.holders_session().await;
    let guide = fx
        .seat(&meerkat_mob::ids::member_id_for_name("team:guide"))
        .await;
    assert_ne!(scout, guide, "two members, two sessions");
    let before = fx.svc.start_turn_call_count();
    let (wait_id, timer) = fx.a_wait_on_an_item_claimed_as("team:guide").await;

    fx.until_the_timer_completed(&timer).await;
    fx.until_the_holders_wake(&wait_id, "delivered", (true, false, false))
        .await;
    assert_eq!(
        fx.turns_started_after(before).await,
        1,
        "one member is woken, once"
    );
    let (woken, _prompt) = fx
        .svc
        .last_start_turn()
        .await
        .expect("the wake started a turn");
    assert_eq!(woken, guide, "the member the claim names");
    fx.host.shutdown().await;
}

/// A claim records a name, not a member, and the name is read on the mob's
/// membership as it stands when the wake is delivered. An item is claimed
/// under a name no member of the mob has. A member then joins the mob under
/// that name, and after that a wait on the item opens and times out. The
/// member that holds the name at the deadline is woken once, in its own
/// session, and the member that was there all along is not.
#[tokio::test]
async fn a_member_that_joined_under_the_name_after_the_claim_is_woken_once_at_the_deadline() {
    let fx = holder_fixture("holder-that-joined-later", "scout").await;
    let scout = fx.holders_session().await;
    let item = fx.an_item_claimed_as("guide").await;
    assert_eq!(
        named(&fx, fx.mob_id.as_str(), "guide").await,
        meerkat::surface::MobMemberNamed::NoMember,
        "no member holds the name when the claim is written"
    );
    let guide = fx.seat("guide").await;
    assert_ne!(scout, guide, "two members, two sessions");
    let before = fx.svc.start_turn_call_count();
    let (wait_id, timer) = fx.a_wait_on(&item).await;

    fx.until_the_timer_completed(&timer).await;
    fx.until_the_holders_wake(&wait_id, "delivered", (true, false, false))
        .await;
    assert_eq!(
        fx.turns_started_after(before).await,
        1,
        "one member is woken, once"
    );
    let (woken, _prompt) = fx
        .svc
        .last_start_turn()
        .await
        .expect("the wake started a turn");
    assert_eq!(
        woken, guide,
        "the member that holds the name when the wake is delivered"
    );
    fx.host.shutdown().await;
}

/// How far ahead of the system clock a wait host's clock stands so that a
/// wait whose deadline passes now is `short` of the time a wake nobody is
/// woken for ends at.
fn short_of_the_age_by(short: chrono::Duration) -> chrono::Duration {
    chrono::Duration::from_std(meerkat::WORK_WAIT_OWNER_NOT_FOUND_AGE).expect("the fixed age")
        - short
}

/// A name no member of the mob has: a shortened form of a member's name,
/// and a name nobody has. When the wait's deadline passes, the wait host's
/// clock stands four seconds short of the time a wake nobody is woken for
/// ends at. The real mob host answers, inside the timer's occurrence, that
/// the name names no member: nobody is woken and the wake stays owed. The
/// wait's carrier fires at that time: the wake ends as undeliverable, and
/// the waiter reads that end in the status of its wait.
#[tokio::test]
async fn a_holder_claimed_under_a_name_no_member_has_is_not_woken_and_its_wake_ends_as_undeliverable()
 {
    let seated_as = meerkat_mob::ids::member_id_for_name("team:alice").into_owned();
    for (mob_name, typed) in [
        ("holder-named-by-a-short-form", "alice"),
        ("holder-named-by-nobodys-name", "team:bob"),
    ] {
        let fx = holder_fixture_observing_at(
            mob_name,
            &seated_as,
            Arc::new(|| chrono::Utc::now() + short_of_the_age_by(chrono::Duration::seconds(4))),
        )
        .await;
        let before = fx.svc.start_turn_call_count();
        let (wait_id, timer) = fx.a_wait_on_an_item_claimed_as(typed).await;

        fx.until_the_timer_completed(&timer).await;
        fx.until_the_holders_wake(
            &wait_id,
            "ended as undeliverable, and under no other name",
            (false, true, false),
        )
        .await;
        assert_eq!(
            fx.holders_wake_as_the_waiter_reads_it(&wait_id).await,
            json!("undeliverable"),
            "the waiter reads that the holder named {typed} was not woken"
        );
        sleep(Duration::from_millis(1500)).await;
        assert_eq!(
            fx.svc.start_turn_call_count(),
            before,
            "nobody was woken for the name {typed}"
        );
        fx.host.shutdown().await;
    }
}

/// A member of a stopped mob holds an item under its name, and the wait on
/// the item times out while the mob is stopped. `ahead` is how far ahead of
/// the system clock the wait host's clock stands. Answers how the holder's
/// wake stands, and how its waiter reads it, once the host has had its
/// passes and its carriers while the mob is stopped, and then how many
/// turns the holder took after the mob ran again and how the wake stands.
async fn a_stopped_mobs_member_claimed_under_its_name(
    mob_name: &str,
    ahead: chrono::Duration,
) -> (
    ((bool, bool, bool), serde_json::Value),
    (u64, (bool, bool, bool)),
) {
    let seated_as = meerkat_mob::ids::member_id_for_name("team:alice").into_owned();
    let fx = holder_fixture_observing_at(
        mob_name,
        &seated_as,
        Arc::new(move || chrono::Utc::now() + ahead),
    )
    .await;
    let session = fx.holders_session().await;
    fx.state.mob_stop(&fx.mob_id).await.expect("stop the mob");
    let before = fx.svc.start_turn_call_count();
    let (wait_id, timer) = fx.a_wait_on_an_item_claimed_as("team:alice").await;

    fx.until_the_timer_completed(&timer).await;
    // The host has had its passes and its carriers.
    sleep(Duration::from_millis(2500)).await;
    let while_stopped = (
        fx.how_the_holders_wake_ended(&wait_id).await,
        fx.holders_wake_as_the_waiter_reads_it(&wait_id).await,
    );
    assert_eq!(
        fx.svc.start_turn_call_count(),
        before,
        "nobody is woken while the mob is stopped"
    );

    fx.state
        .mob_resume(&fx.mob_id)
        .await
        .expect("resume the mob");
    // A wake that is still owed is delivered once the mob runs; one that
    // ended is not, and the host is given the time to show it.
    if while_stopped.0 == (false, false, false) {
        fx.until_the_holders_wake(
            &wait_id,
            "delivered after its mob ran again",
            (true, false, false),
        )
        .await;
        assert_eq!(
            fx.turns_started_after(before).await,
            1,
            "the holder is woken once"
        );
        let (woken, _prompt) = fx
            .svc
            .last_start_turn()
            .await
            .expect("the wake started a turn");
        assert_eq!(woken, session, "the holder's current session is woken");
    } else {
        sleep(Duration::from_millis(2500)).await;
    }
    let after_the_mob_ran_again = (
        fx.svc.start_turn_call_count() - before,
        fx.how_the_holders_wake_ended(&wait_id).await,
    );
    fx.host.shutdown().await;
    (while_stopped, after_the_mob_ran_again)
}

/// A member of a stopped mob that holds an item under its name is not told
/// to its wait as a holder nobody is woken for: the mob host cannot read
/// the mob's members now, which is no statement that the name names nobody.
/// The wait host's clock stands three days ahead, inside the age. The wake
/// stays owed while the mob is stopped, and the member is woken once when
/// its mob runs again.
#[tokio::test]
async fn a_stopped_mobs_member_claimed_under_its_name_is_woken_once_when_the_mob_runs_again_inside_the_age()
 {
    assert_eq!(
        a_stopped_mobs_member_claimed_under_its_name(
            "holder-in-a-stopped-mob",
            chrono::Duration::days(3)
        )
        .await,
        (
            ((false, false, false), json!("owed")),
            (1, (true, false, false))
        ),
        "while the mob is stopped: the holder's wake (delivered, undeliverable, owner not \
         found) and the waiter's read; after the mob ran again: the holder's turns and its wake"
    );
}

/// The same with the wait host's clock thirty days ahead: the wait's
/// deadline plus the age has passed, so the holder named by a name alone is
/// woken by no host. The wake ends as undeliverable while the mob is still
/// stopped, the waiter reads that, and the member is not woken when its mob
/// runs again. A member named by its member owner key has no such limit.
#[tokio::test]
async fn a_stopped_mobs_member_claimed_under_its_name_is_not_woken_once_the_age_has_passed() {
    assert_eq!(
        a_stopped_mobs_member_claimed_under_its_name(
            "holder-in-a-mob-stopped-past-the-age",
            chrono::Duration::days(30)
        )
        .await,
        (
            ((false, true, false), json!("undeliverable")),
            (0, (false, true, false))
        ),
        "while the mob is stopped: the holder's wake (delivered, undeliverable, owner not \
         found) and the waiter's read; after the mob ran again: the holder's turns and its wake"
    );
}

/// What the real mob host over the fixture's state answers for `name` in
/// the mob `mob`.
async fn named(fx: &HolderFixture, mob: &str, name: &str) -> meerkat::surface::MobMemberNamed {
    use meerkat::surface::SurfaceScheduleMobHost as _;
    MobMcpScheduleHost::new(fx.state.clone())
        .member_named(mob, name)
        .await
}

/// The rule by which a name names a member, on the real mob host and its
/// roster: the member whose id the name is, and the member whose id is the
/// name's encoding. Another spelling of a member's name, a name that only
/// resembles an encoding, and a name the mob holds nothing for name no
/// member. A mob this host does not hold is not its to speak of.
#[tokio::test]
async fn the_mob_host_names_a_member_by_its_id_and_by_the_name_its_id_encodes() {
    use meerkat::surface::MobMemberNamed::{CannotSay, Member, NoMember};

    let seated_as = meerkat_mob::ids::member_id_for_name("team:alice").into_owned();
    let fx = holder_fixture("naming-rule", &seated_as).await;
    fx.seat("scout").await;
    let mob = fx.mob_id.as_str();
    let alice = || Member {
        member_id: seated_as.clone(),
    };
    for (name, names) in [
        ("team:alice", alice()),
        (seated_as.as_str(), alice()),
        (
            "scout",
            Member {
                member_id: "scout".to_string(),
            },
        ),
        ("team:bob", NoMember),
        ("alice", NoMember),
        ("team_calice", NoMember),
        ("Scout", NoMember),
        (" scout", NoMember),
        ("", NoMember),
    ] {
        assert_eq!(named(&fx, mob, name).await, names, "the name {name:?}");
    }
    assert_eq!(
        named(&fx, "a-mob-this-host-does-not-hold", "scout").await,
        CannotSay,
        "a mob this host does not hold"
    );
    fx.host.shutdown().await;
}

/// A name that names two members names none. One member is seated under an
/// id that begins with the encoding's marker, and another under the encoding
/// of that id read as a name: the id, typed as a name, is the first member's
/// id and encodes to the second's. Nobody is named by it. The second
/// member's own id names it alone.
#[tokio::test]
async fn a_name_that_names_two_members_names_none() {
    use meerkat::surface::MobMemberNamed::{Member, NoMember};

    const FIRST: &str = "mk--ops";
    let second = meerkat_mob::ids::member_id_for_name(FIRST).into_owned();
    assert_ne!(
        second, FIRST,
        "a name that begins with the marker is encoded"
    );
    let fx = holder_fixture("naming-two", FIRST).await;
    assert_eq!(
        named(&fx, fx.mob_id.as_str(), FIRST).await,
        Member {
            member_id: FIRST.to_string()
        },
        "while it is the one member the name names"
    );
    fx.seat(&second).await;
    let mob = fx.mob_id.as_str();

    assert_eq!(
        named(&fx, mob, FIRST).await,
        NoMember,
        "the name is one member's id and another's name"
    );
    assert_eq!(
        named(&fx, mob, &second).await,
        Member {
            member_id: second.clone()
        },
        "the second member's id names it alone"
    );
    fx.host.shutdown().await;
}

/// A member whose life ended is named by nothing: a retired member's name
/// names no member, where it named the member while it was seated.
#[tokio::test]
async fn a_retired_members_name_names_no_member() {
    use meerkat::surface::MobMemberNamed::{Member, NoMember};

    let fx = holder_fixture("naming-retired", "scout").await;
    fx.seat("guide").await;
    let mob = fx.mob_id.as_str();
    assert_eq!(
        named(&fx, mob, "guide").await,
        Member {
            member_id: "guide".to_string()
        }
    );
    fx.state
        .mob_retire(&fx.mob_id, AgentIdentity::from("guide"))
        .await
        .expect("retire the member");
    let deadline = Instant::now() + Duration::from_secs(30);
    while named(&fx, mob, "guide").await != NoMember {
        assert!(
            Instant::now() < deadline,
            "a retired member's name still names a member: {:?}",
            named(&fx, mob, "guide").await
        );
        sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        named(&fx, mob, "scout").await,
        Member {
            member_id: "scout".to_string()
        },
        "the other member is named as before"
    );
    fx.host.shutdown().await;
}

/// A stopped mob's membership cannot be read now, which is no statement
/// about a name: the mob host answers so for a member's name and for a name
/// nobody has alike, and names the member again once the mob runs.
#[tokio::test]
async fn a_stopped_mob_states_nothing_about_a_name() {
    use meerkat::surface::MobMemberNamed::{Member, NoMember, NotNow};

    let fx = holder_fixture("naming-stopped", "scout").await;
    let mob = fx.mob_id.as_str();
    fx.state.mob_stop(&fx.mob_id).await.expect("stop the mob");
    for name in ["scout", "nobody"] {
        assert_eq!(
            named(&fx, mob, name).await,
            NotNow,
            "the name {name} while the mob is stopped"
        );
    }
    fx.state
        .mob_resume(&fx.mob_id)
        .await
        .expect("resume the mob");
    assert_eq!(
        named(&fx, mob, "scout").await,
        Member {
            member_id: "scout".to_string()
        }
    );
    assert_eq!(named(&fx, mob, "nobody").await, NoMember);
    fx.host.shutdown().await;
}

// ---- What the stock mob host's wake for an id the mob never held costs ----

/// The carriers of the wait `wait_id` in the schedule store, and the
/// occurrences they have between them: a carrier is the one-off schedule
/// the wait host arms to carry what the wait owes a member.
async fn carrier_occurrences(fx: &HolderFixture, wait_id: &str) -> (usize, usize) {
    let mut carriers = 0;
    let mut occurrences = 0;
    for schedule in fx.schedules.list().await.expect("the schedules are listed") {
        let labels = &schedule.config.labels;
        if labels.contains_key("meerkat.workgraph.wait_wake_carrier")
            && labels
                .get("meerkat.workgraph.wait_id")
                .is_some_and(|carried| carried == wait_id)
        {
            carriers += 1;
            occurrences += fx
                .schedules
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("the carrier's occurrences are listed")
                .len();
        }
    }
    (carriers, occurrences)
}

/// What the wake of a holder named by a member owner key costs on the stock
/// mob host where the mob never held the key's id: a measurement of the
/// behaviour as it is. An item is claimed under the member owner key of an
/// id no member of the mob ever had, and a wait on it times out through the
/// real schedule driver. The mob host's delivery for that id is deferred
/// (nothing says a member of the id ended), so the wake stays owed and the
/// host asks again after its pause, which doubles from one second: every
/// ask fires the wait's one carrier again and stores one more occurrence of
/// it. After four occurrences the wake is still owed, nothing ended, the
/// waiter reads `owed`, and no turn was started.
#[tokio::test]
async fn a_member_key_of_an_id_the_mob_never_held_is_asked_for_again_and_stores_an_occurrence_each_time()
 {
    let fx = holder_fixture("crew-never-held", "scout").await;
    let before = fx.svc.start_turn_call_count();
    let never_held = format!("mob/{}/agent/ghost", fx.mob_id);
    let (wait_id, timer) = fx.a_wait_on_an_item_claimed_as(&never_held).await;
    fx.until_the_timer_completed(&timer).await;

    let started = Instant::now();
    let deadline = started + Duration::from_mins(1);
    let mut seen = carrier_occurrences(&fx, &wait_id).await;
    while seen.1 < 4 {
        assert!(
            Instant::now() < deadline,
            "the wait's carrier is fired again and again: {seen:?}"
        );
        sleep(Duration::from_millis(50)).await;
        seen = carrier_occurrences(&fx, &wait_id).await;
    }
    let took = started.elapsed();

    assert_eq!(seen.0, 1, "one carrier carries every ask: {seen:?}");
    assert!(
        took >= Duration::from_secs(3),
        "four occurrences take the host's growing pauses, not a busy loop: {took:?}"
    );
    assert_eq!(
        fx.how_the_holders_wake_ended(&wait_id).await,
        (false, false, false),
        "the holder's wake is neither delivered nor ended"
    );
    assert_eq!(
        fx.holders_wake_as_the_waiter_reads_it(&wait_id).await,
        json!("owed"),
        "the waiter reads the holder's wake as owed"
    );
    assert_eq!(
        fx.svc.start_turn_call_count(),
        before,
        "no turn was started for it"
    );
    fx.host.shutdown().await;
}
