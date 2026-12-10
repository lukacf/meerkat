//! The two runnables of the wait host are the host's own names: every
//! schedule service keeps them, so a caller's door refuses a schedule on
//! either and shows no schedule on either, while the host still arms its
//! timers and its carriers there.

use meerkat_schedule::{SCHEDULE_TOOL_INVALID_ARGUMENTS, handle_schedule_tools_call};

use super::*;

/// A create request of the schedule tools on the host runnable `runnable`.
fn create_on(runnable: &str) -> Value {
    json!({
        "name": "a caller's schedule",
        "trigger": { "type": "once", "due_at_utc": soon(3_600_000) },
        "target": { "target_kind": "host_runnable", "runnable": runnable },
        "planning_horizon_days": 1,
        "planning_horizon_occurrences": 1,
    })
}

/// The names of a list of host runnables.
fn names(listed: Vec<meerkat_schedule::HostRunnableName>) -> Vec<String> {
    listed
        .iter()
        .map(|name| name.as_str().to_string())
        .collect()
}

/// The two names every schedule service keeps as the host's own, in the
/// order the service lists them.
fn the_wait_hosts_names() -> Vec<String> {
    vec![
        WORKGRAPH_WAIT_CARRIER_RUNNABLE.to_string(),
        WORKGRAPH_WAIT_RUNNABLE.to_string(),
    ]
}

/// Every schedule service keeps [`WORKGRAPH_WAIT_RUNNABLE`] as the host's
/// own from its construction, and a host that serves waits keeps it again
/// when it is composed: the schedule tools over the service refuse a create
/// on it and an update that retargets a schedule to it, naming the runnable,
/// and nothing is written. The host-owned names are the wait host's two and
/// no name is reserved beside them: the predicate runnable, which a host
/// registers like any other, is taken as before. A host composed without
/// the waits step holds the same names, and a caller's create on the wait
/// runnable is refused there too.
/// The host's own writes are not asked: a wait opened through the tool still
/// arms its timer on the runnable, and the host reads it through the
/// service.
///
/// The row names the predicate runnable, which the facade exports under its
/// `schedule` feature: it is built with that feature.
#[cfg(feature = "schedule")]
#[tokio::test]
async fn a_host_that_serves_waits_keeps_the_wait_runnable_for_itself() {
    // Without the waits step the name is the host's own too.
    let plain = fixture();
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = plain.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = plain.mobs.clone();
    let _adapter =
        SharedScheduleTargetAdapter::new(plain.schedules.clone(), session_host, mob_host);
    assert_eq!(
        names(plain.schedules.host_owned_runnables()),
        the_wait_hosts_names()
    );
    assert!(
        plain.schedules.reserved_host_runnables().is_empty(),
        "no name is reserved beside the host's own"
    );
    let refused = handle_schedule_tools_call(
        &plain.schedules,
        "meerkat_schedule_create",
        &create_on(WORKGRAPH_WAIT_RUNNABLE),
    )
    .await
    .expect_err("a caller's schedule on the wait runnable is refused over any service");
    assert_eq!(refused.code, SCHEDULE_TOOL_INVALID_ARGUMENTS);

    // With it, the same names are kept.
    let fx = fixture();
    let adapter = fx.adapter();
    assert_eq!(
        names(fx.schedules.host_owned_runnables()),
        the_wait_hosts_names()
    );
    assert!(
        fx.schedules.reserved_host_runnables().is_empty(),
        "no name is reserved beside the host's own"
    );
    let refused = handle_schedule_tools_call(
        &fx.schedules,
        "meerkat_schedule_create",
        &create_on(WORKGRAPH_WAIT_RUNNABLE),
    )
    .await
    .expect_err("a caller's schedule on the wait runnable is refused");
    assert_eq!(refused.code, SCHEDULE_TOOL_INVALID_ARGUMENTS);
    assert!(
        refused.message.contains(WORKGRAPH_WAIT_RUNNABLE),
        "{}",
        refused.message
    );
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "nothing was stored"
    );

    // The predicate runnable is not kept.
    let other = handle_schedule_tools_call(
        &fx.schedules,
        "meerkat_schedule_create",
        &create_on(crate::SCHEDULED_PREDICATE_RUNNABLE_NAME),
    )
    .await
    .expect("a runnable the host did not keep");
    let refused = handle_schedule_tools_call(
        &fx.schedules,
        "meerkat_schedule_update",
        &json!({
            "schedule_id": other["schedule_id"],
            "target": { "target_kind": "host_runnable", "runnable": WORKGRAPH_WAIT_RUNNABLE },
        }),
    )
    .await
    .expect_err("an update that retargets to the wait runnable is refused");
    assert_eq!(refused.code, SCHEDULE_TOOL_INVALID_ARGUMENTS);
    let stored = fx.schedules.list().await.expect("schedules");
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(
        serde_json::to_value(&stored[0].target).expect("target")["runnable"],
        json!(crate::SCHEDULED_PREDICATE_RUNNABLE_NAME),
        "the stored target is unchanged"
    );

    // The host's own write: a wait opened through the tool arms its timer.
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx.open_item("an item to wait for").await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(3_600_000)).await;
    let timer = fx
        .schedules
        .get(&meerkat_schedule::ScheduleId::parse(&timer_of(&receipt)).expect("timer id"))
        .await
        .expect("the timer schedule");
    assert_eq!(
        serde_json::to_value(&timer.target).expect("target")["runnable"],
        json!(WORKGRAPH_WAIT_RUNNABLE),
        "the host schedules on its own runnable"
    );
    host.shutdown().await;
}

/// The schedule ids of a `meerkat_schedule_list` reply.
fn listed_ids(listed: &Value) -> Vec<String> {
    listed["schedules"]
        .as_array()
        .expect("the listed schedules")
        .iter()
        .map(|row| {
            row["schedule_id"]
                .as_str()
                .expect("schedule id")
                .to_string()
        })
        .collect()
}

/// A tool error as it goes over the wire.
fn wire(error: &meerkat_schedule::ScheduleToolError) -> String {
    serde_json::to_string(error).expect("a tool error as JSON")
}

/// A host that serves waits keeps two names, both as its own. A caller makes
/// no schedule on either, and neither the timer the host armed for a wait
/// nor the carrier it armed for the wait's wake is a caller's: neither is
/// listed, a get, a pause, a resume and a delete of either answer byte for
/// byte as for an id that names nothing, and both stay as they were. The
/// host itself reads, pauses and deletes its timer through the service. A
/// host composed without the waits step keeps the same two names: every
/// schedule service keeps them from its construction.
#[tokio::test]
async fn a_host_that_serves_waits_keeps_its_timers_and_carriers_as_its_own() {
    let fx = fixture();
    let adapter = fx.adapter();
    for runnable in [WORKGRAPH_WAIT_RUNNABLE, WORKGRAPH_WAIT_CARRIER_RUNNABLE] {
        let refused = handle_schedule_tools_call(
            &fx.schedules,
            "meerkat_schedule_create",
            &create_on(runnable),
        )
        .await
        .expect_err("a caller's schedule on a runnable of the wait host is refused");
        assert_eq!(refused.code, SCHEDULE_TOOL_INVALID_ARGUMENTS);
        assert!(refused.message.contains(runnable), "{}", refused.message);
    }
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "nothing was stored"
    );

    // A member's wait is opened and its item closes while no driver runs:
    // the pass arms the wait's carrier, and it stays armed.
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    let timer = timer_of(&receipt);
    let timer_id = meerkat_schedule::ScheduleId::parse(&timer).expect("timer id");
    host.shutdown().await;
    fx.close(&item).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.carriers_armed.len(), 1, "{pass:?}");
    let carrier = pass.carriers_armed[0].clone();
    let armed_timer = fx
        .schedules
        .get(&timer_id)
        .await
        .expect("the host reads its timer through the service");
    let unknown = meerkat_schedule::ScheduleId::new().to_string();
    let call = |tool: &'static str, id: &str| {
        let args = json!({ "schedule_id": id });
        let schedules = &fx.schedules;
        async move { handle_schedule_tools_call(schedules, tool, &args).await }
    };

    // Neither the timer nor the carrier is a caller's to see or write.
    let listed = handle_schedule_tools_call(&fx.schedules, "meerkat_schedule_list", &json!({}))
        .await
        .expect("list");
    assert_eq!(
        listed_ids(&listed),
        Vec::<String>::new(),
        "neither the wait's timer nor its carrier is listed"
    );
    for (what, own) in [("timer", &timer), ("carrier", &carrier)] {
        for tool in [
            "meerkat_schedule_get",
            "meerkat_schedule_pause",
            "meerkat_schedule_resume",
            "meerkat_schedule_delete",
        ] {
            let nothing = call(tool, &unknown)
                .await
                .expect_err("an id that names nothing");
            assert_eq!(
                nothing.code,
                meerkat_schedule::SCHEDULE_TOOL_NOT_FOUND,
                "{tool}"
            );
            let hidden = call(tool, own)
                .await
                .expect_err("a schedule of the wait host is not a caller's to read or write");
            assert_eq!(wire(&hidden), wire(&nothing), "{tool} of the {what}");
        }
    }
    let carriers = fx.carriers().await;
    assert_eq!(carriers.len(), 1, "{carriers:?}");
    assert_eq!(carriers[0].schedule_id.to_string(), carrier);
    assert_eq!(
        carriers[0].phase,
        meerkat_schedule::SchedulePhase::Active,
        "the carrier stays armed"
    );
    assert_eq!(
        fx.schedules.get(&timer_id).await.expect("the timer"),
        armed_timer,
        "the timer is as the host armed it"
    );

    // The host pauses and deletes its timer through the service.
    let paused = fx
        .schedules
        .pause(&timer_id)
        .await
        .expect("the host's own pause of its timer is not refused");
    assert_eq!(paused.phase, meerkat_schedule::SchedulePhase::Paused);
    let deleted = fx
        .schedules
        .delete(&timer_id)
        .await
        .expect("the host's own delete of its timer is not refused");
    assert_eq!(deleted.phase, meerkat_schedule::SchedulePhase::Deleted);

    // The names, on this host and on one composed without the waits step.
    let plain = fixture();
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = plain.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = plain.mobs.clone();
    let _adapter =
        SharedScheduleTargetAdapter::new(plain.schedules.clone(), session_host, mob_host);
    for schedules in [&fx.schedules, &plain.schedules] {
        assert_eq!(
            names(schedules.host_owned_runnables()),
            the_wait_hosts_names()
        );
        assert!(
            schedules.reserved_host_runnables().is_empty(),
            "no name is reserved beside the host's own"
        );
    }
}

/// A wait on a host that runs. After the agent's `workgraph_wait` the
/// schedule tools over the host's schedule service list no schedule of the
/// wait, and the id the receipt names for the timer answers as an id that
/// names nothing. The waiter still reads its wait: `workgraph_wait_status`
/// answers the wait with the deadline it was opened with. A second schedule
/// service over the same store, as a host started again holds one, lists
/// nothing either.
#[tokio::test]
async fn a_waits_timer_is_not_on_the_schedule_tools_and_the_waiter_still_reads_its_deadline() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx.open_item("an item to wait for").await;
    let tools = fx.tools_of_session(&waiter);
    let receipt = open_wait(&tools, &item, soon(3_600_000)).await;
    let timer = timer_of(&receipt);
    let unknown = meerkat_schedule::ScheduleId::new().to_string();

    let again = ScheduleService::new(fx.schedules.store());
    for (whose, schedules) in [("the host's", &fx.schedules), ("a later", &again)] {
        let listed = handle_schedule_tools_call(schedules, "meerkat_schedule_list", &json!({}))
            .await
            .expect("list");
        assert_eq!(
            listed_ids(&listed),
            Vec::<String>::new(),
            "over {whose} service the schedule tools list no schedule of the wait"
        );
        let get = |id: &str| {
            let args = json!({ "schedule_id": id });
            async move { handle_schedule_tools_call(schedules, "meerkat_schedule_get", &args).await }
        };
        let nothing = get(&unknown).await.expect_err("an id that names nothing");
        let hidden = get(&timer)
            .await
            .expect_err("the wait's timer is not a caller's to read");
        assert_eq!(
            wire(&hidden),
            wire(&nothing),
            "over {whose} service the timer's id answers as an id that names nothing"
        );
    }

    let args = RawValue::from_string("{}".to_string()).expect("raw tool arguments");
    let status = tools
        .dispatch(ToolCallView {
            id: "call-wait-status",
            name: "workgraph_wait_status",
            args: &args,
        })
        .await
        .expect("the waiter reads its waits");
    let status: Value =
        serde_json::from_str(&status.result.text_content()).expect("the status as JSON");
    let waits = status["waits"].as_array().expect("the waits");
    assert_eq!(waits.len(), 1, "{status}");
    let wait_id = wait_id_of(&receipt);
    assert_eq!(waits[0]["wait_id"], json!(wait_id), "{status}");
    assert_eq!(
        waits[0]["deadline_at"],
        serde_json::to_value(fx.stored(&wait_id).await.deadline_at).expect("the deadline as JSON"),
        "the wait reads the deadline it was opened with: {status}"
    );
    assert_eq!(waits[0]["state"], json!("waiting"), "{status}");
    host.shutdown().await;
}
