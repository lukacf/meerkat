//! Rows for `mob_member_load`, the agent tool that answers how loaded one
//! member of a mob is: its work in flight, the deliveries parked behind its
//! admission, its health, and the limit that bounds the parked deliveries.
//!
//! The tool admits its member as `mob_member_inbox` does: a member the
//! host's member tool audience hides from the caller answers exactly as a
//! name the mob does not hold. Its answer holds that one member's facts and
//! the build's limit, and no figure of any other member.

use super::*;

/// One `mob_member_load` call for `member` of `mob_id`, as masked text.
async fn load_said(tools: &Arc<dyn AgentToolDispatcher>, mob_id: &str, member: &str) -> String {
    masked_mob_tool_answer(
        tools,
        "mob_member_load",
        json!({ "mob_id": mob_id, "member_id": member }),
        member,
    )
    .await
}

/// The JSON of an answered `mob_member_load` call.
fn load_answer(said: &str) -> serde_json::Value {
    let Some(body) = said.strip_prefix("ok: ") else {
        panic!("the load tool answers: {said}");
    };
    serde_json::from_str(body).expect("the answer is JSON")
}

/// The keys of a JSON object, sorted.
fn keys(value: &serde_json::Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

/// A mob with no member tool audience, registered with the mob tools'
/// state, with `members` seated.
async fn mob_with_no_audience(
    state: &Arc<MobMcpState>,
    mob_id: &str,
    members: &[&str],
) -> MobHandle {
    let mut builder = meerkat_mob::MobBuilder::new(
        sample_definition(mob_id),
        meerkat_mob::MobStorage::in_memory(),
    )
    .with_session_service(state.session_service())
    .allow_ephemeral_sessions(true);
    if let Some(adapter) = &state.runtime_adapter {
        builder = builder.with_runtime_adapter(adapter.clone());
    }
    let handle = builder.create().await.expect("create the mob");
    state
        .mob_insert_handle(handle.mob_id().clone(), handle.clone())
        .await;
    state.declare_mob_set_restored();
    for member in members {
        state
            .mob_spawn_spec(
                handle.mob_id(),
                SpawnMemberSpec::new(ProfileName::from("worker"), AgentIdentity::from(*member)),
            )
            .await
            .expect("spawn the member");
    }
    handle
}

/// A member the host's member tool audience hides from the caller answers
/// exactly as a name the mob does not hold, with manage scope and without
/// it, and nothing of it is read. A caller the member is not hidden from
/// reads its load, and the answer holds that member's facts and the limit
/// and nothing else.
#[tokio::test]
async fn the_load_tool_answers_a_hidden_member_as_absent_and_a_shown_one_its_facts() {
    let state = MobMcpState::new_in_memory();
    let handle = host_mob_with_kept_members(
        &state,
        "load-audience",
        &[
            ("load-kept", Some("ann")),
            ("load-sibling", Some("ann")),
            ("load-caller", None),
        ],
    )
    .await;
    let scope = || scope_only_authority("load-audience", handle.live_incarnation());
    let caller = member_mob_tools(&state, &handle, "load-caller", scope()).await;
    let sibling = member_mob_tools(&state, &handle, "load-sibling", scope()).await;
    let unscoped = member_mob_tools(
        &state,
        &handle,
        "load-caller",
        spawn_profile_authority("load-audience", handle.live_incarnation(), "worker"),
    )
    .await;

    for (tools, scope) in [(&caller, "with manage scope"), (&unscoped, "without it")] {
        let absent = load_said(tools, "load-audience", "load-gone").await;
        assert!(
            absent.contains("member_not_found"),
            "{scope}: a name the mob does not hold is typed not found: {absent}"
        );
        let hidden = load_said(tools, "load-audience", "load-kept").await;
        assert_eq!(
            hidden, absent,
            "{scope}: a member hidden from the caller answers as a name the mob does not hold"
        );
    }

    let own = load_said(&sibling, "load-audience", "load-kept").await;
    let answer = load_answer(&own);
    assert_eq!(answer["member_id"], "<member>");
    assert_eq!(
        keys(&answer),
        ["health", "limits", "member_id", "queue"],
        "the answer holds the member's facts and the limit, and no other figure: {answer}"
    );
    assert_eq!(keys(&answer["queue"]), ["in_flight", "parked"], "{answer}");
    assert_eq!(
        answer["limits"],
        json!({ "admission_lane_capacity": meerkat_mob::MEMBER_ADMISSION_LANE_CAPACITY }),
        "the limit is the build's constant and no figure of the mob's lanes: {answer}"
    );
}

/// The tool admits its member as `mob_member_inbox` does: a member of the
/// mob the caller neither owns nor manages is refused as access denied, a
/// name the mob does not hold is typed not found, and a member whose
/// retirement the mob recorded is typed retired.
#[tokio::test]
async fn the_load_tool_refuses_a_member_the_caller_neither_owns_nor_manages() {
    let state = MobMcpState::new_in_memory();
    let handle = mob_with_no_audience(&state, "load-admission", &["load-a", "load-b"]).await;
    let managing = member_mob_tools(
        &state,
        &handle,
        "load-a",
        scope_only_authority("load-admission", handle.live_incarnation()),
    )
    .await;
    let unscoped = member_mob_tools(
        &state,
        &handle,
        "load-a",
        spawn_profile_authority("load-admission", handle.live_incarnation(), "worker"),
    )
    .await;

    let denied = load_said(&unscoped, "load-admission", "load-b").await;
    assert!(
        denied.starts_with("error: AccessDenied"),
        "a present member the caller neither owns nor manages: {denied}"
    );
    let absent = load_said(&unscoped, "load-admission", "load-gone").await;
    assert!(
        absent.contains("member_not_found"),
        "a name the mob does not hold: {absent}"
    );
    let managed = load_said(&managing, "load-admission", "load-b").await;
    assert!(
        managed.starts_with("ok: "),
        "manage scope reads a member the caller does not own: {managed}"
    );

    let retired = masked_mob_tool_answer(
        &managing,
        "mob_retire_member",
        json!({ "mob_id": "load-admission", "member_id": "load-b" }),
        "load-b",
    )
    .await;
    assert!(retired.starts_with("ok:"), "the retirement: {retired}");
    let after = load_said(&managing, "load-admission", "load-b").await;
    assert!(
        after.contains("member_retired"),
        "a member whose retirement is recorded is typed retired: {after}"
    );
}

/// A fact is written as the mob holds it: the tool's answer for a member
/// says what the handle's own reads say at that moment, an unread run as
/// `not_observed` with its cause and a read one with its figures, and the
/// parked count as an observed number. The in-memory sessions of this
/// crate's rows show a status read no run, so the member here has no record
/// before or after one; a recorded run's figures are rowed in
/// `the_load_answer_writes_a_zero_as_observed_and_an_unread_run_as_unread`.
#[tokio::test]
async fn the_load_tool_writes_what_the_mob_recorded_of_the_member() {
    let state = MobMcpState::new_in_memory();
    let handle = mob_with_no_audience(&state, "load-facts", &["load-reader", "load-read"]).await;
    let read = AgentIdentity::from("load-read");
    let tools = member_mob_tools(
        &state,
        &handle,
        "load-reader",
        scope_only_authority("load-facts", handle.live_incarnation()),
    )
    .await;

    let check = |answer: serde_json::Value,
                 recorded: Option<meerkat_mob::MemberProgressSnapshot>,
                 when: &str| {
        assert_eq!(
            answer["queue"]["parked"],
            json!({ "state": "observed", "value": 0 }),
            "{when}: a member with nothing parked reads an observed zero: {answer}"
        );
        match recorded {
            Some(recorded) => {
                assert_eq!(
                    answer["queue"]["in_flight"],
                    json!({ "state": "observed", "value": recorded.in_flight_work }),
                    "{when}: {answer}"
                );
                assert_eq!(
                    answer["health"],
                    json!({ "state": "observed", "value": recorded.health }),
                    "{when}: {answer}"
                );
            }
            None => {
                for fact in [&answer["queue"]["in_flight"], &answer["health"]] {
                    assert_eq!(
                        *fact,
                        json!({ "state": "not_observed", "cause": "never_observed" }),
                        "{when}: a run the mob has no record of is not a zero: {answer}"
                    );
                }
            }
        }
    };

    let before = handle.member_recorded_progress(&read).await;
    let answer = load_answer(&load_said(&tools, "load-facts", "load-read").await);
    assert_eq!(
        handle.member_recorded_progress(&read).await,
        before,
        "nothing recorded the member between the two reads"
    );
    check(answer, before, "before a status read");

    // A status read is when the mob records a member's run, where the
    // member's session shows one. The tool starts no such read itself, and
    // after one it still answers what the mob then holds.
    let checked = masked_mob_tool_answer(
        &tools,
        "mob_check_member",
        json!({ "mob_id": "load-facts", "member_id": "load-read" }),
        "load-read",
    )
    .await;
    assert!(checked.starts_with("ok:"), "the status read: {checked}");
    let after = handle.member_recorded_progress(&read).await;
    let answer = load_answer(&load_said(&tools, "load-facts", "load-read").await);
    assert_eq!(
        handle.member_recorded_progress(&read).await,
        after,
        "nothing recorded the member between the two reads"
    );
    check(answer, after, "after a status read");
}

/// How an answer is written from what was read: a recorded run with
/// nothing in flight is an observed zero and its health class, a run the
/// mob holds no record of is `not_observed` for both and never a zero, and
/// the parked count and the limit are the numbers read.
#[test]
fn the_load_answer_writes_a_zero_as_observed_and_an_unread_run_as_unread() {
    let member = AgentIdentity::from("load-row");
    let limits: meerkat_mob::MemberAdmissionLimits =
        serde_json::from_value(json!({ "lane_capacity": 12 })).expect("the limits decode");
    let idle = meerkat_mob::MemberProgressSnapshot {
        run_state: meerkat_mob::MemberRunState::Idle,
        in_flight_work: 0,
        last_progress_at_ms: 7,
        last_progress_event: meerkat_mob::MemberProgressEvent::BecameIdle,
        health: meerkat_mob::MemberHealthClass::Wedged,
    };
    assert_eq!(
        json!(MemberLoadResult::of(&member, Some(&idle), 3, limits)),
        json!({
            "member_id": "load-row",
            "queue": {
                "in_flight": { "state": "observed", "value": 0 },
                "parked": { "state": "observed", "value": 3 },
            },
            "health": { "state": "observed", "value": "wedged" },
            "limits": { "admission_lane_capacity": 12 },
        })
    );
    assert_eq!(
        json!(MemberLoadResult::of(&member, None, 0, limits)),
        json!({
            "member_id": "load-row",
            "queue": {
                "in_flight": { "state": "not_observed", "cause": "never_observed" },
                "parked": { "state": "observed", "value": 0 },
            },
            "health": { "state": "not_observed", "cause": "never_observed" },
            "limits": { "admission_lane_capacity": 12 },
        })
    );
}
