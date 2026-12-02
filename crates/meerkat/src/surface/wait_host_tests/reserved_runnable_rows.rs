//! The wait runnable is the host's own name: every schedule service keeps
//! it, so a caller's door refuses a schedule on it, while the host still
//! arms its timers there.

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

/// Every schedule service reserves [`WORKGRAPH_WAIT_RUNNABLE`] from its
/// construction, and a host that serves waits reserves it again when it is
/// composed: the schedule tools over the service refuse a create on it and
/// an update that retargets a schedule to it, naming the runnable, and
/// nothing is written. The list holds that one name: the predicate runnable,
/// which a host registers like any other, is taken as before. A host
/// composed without the waits step holds the same one name, and a caller's
/// create on it is refused there too.
/// The host's own writes are not asked: a wait opened through the tool still
/// arms its timer on the reserved runnable.
///
/// The row names the predicate runnable, which the facade exports under its
/// `schedule` feature: it is built with that feature.
#[cfg(feature = "schedule")]
#[tokio::test]
async fn a_host_that_serves_waits_keeps_the_wait_runnable_for_itself() {
    let reserved = |schedules: &ScheduleService| {
        schedules
            .reserved_host_runnables()
            .iter()
            .map(|name| name.as_str().to_string())
            .collect::<Vec<_>>()
    };
    // Without the waits step the name is reserved too.
    let plain = fixture();
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = plain.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = plain.mobs.clone();
    let _adapter =
        SharedScheduleTargetAdapter::new(plain.schedules.clone(), session_host, mob_host);
    assert_eq!(
        reserved(&plain.schedules),
        vec![WORKGRAPH_WAIT_RUNNABLE.to_string()]
    );
    let refused = handle_schedule_tools_call(
        &plain.schedules,
        "meerkat_schedule_create",
        &create_on(WORKGRAPH_WAIT_RUNNABLE),
    )
    .await
    .expect_err("a caller's schedule on the wait runnable is refused over any service");
    assert_eq!(refused.code, SCHEDULE_TOOL_INVALID_ARGUMENTS);

    // With it, the same one name is reserved.
    let fx = fixture();
    let adapter = fx.adapter();
    assert_eq!(
        reserved(&fx.schedules),
        vec![WORKGRAPH_WAIT_RUNNABLE.to_string()]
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

    // The predicate runnable is not on the list.
    let other = handle_schedule_tools_call(
        &fx.schedules,
        "meerkat_schedule_create",
        &create_on(crate::SCHEDULED_PREDICATE_RUNNABLE_NAME),
    )
    .await
    .expect("a runnable the host did not reserve");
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
        "the host schedules on its own reserved runnable"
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

/// A host that serves waits keeps two names, each in its own class. The
/// timer's runnable is reserved: a caller makes no schedule on it, and a
/// wait's timer stays an ordinary schedule a caller lists, reads, pauses and
/// deletes. The carrier's runnable is the host's own: a caller makes no
/// schedule on it either, and a carrier the host armed is not listed, reads
/// as an id that names nothing, and is not a caller's to pause or delete,
/// while the host itself arms it through the service. A host composed
/// without the waits step keeps the same two names: every schedule service
/// keeps them from its construction.
#[tokio::test]
async fn a_host_that_serves_waits_keeps_its_carriers_as_its_own() {
    let names = |listed: Vec<meerkat_schedule::HostRunnableName>| {
        listed
            .iter()
            .map(|name| name.as_str().to_string())
            .collect::<Vec<_>>()
    };
    let plain = fixture();
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = plain.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = plain.mobs.clone();
    let _adapter =
        SharedScheduleTargetAdapter::new(plain.schedules.clone(), session_host, mob_host);
    assert_eq!(
        names(plain.schedules.host_owned_runnables()),
        vec![WORKGRAPH_WAIT_CARRIER_RUNNABLE.to_string()]
    );

    let fx = fixture();
    let adapter = fx.adapter();
    assert_eq!(
        names(fx.schedules.host_owned_runnables()),
        vec![WORKGRAPH_WAIT_CARRIER_RUNNABLE.to_string()]
    );
    assert_eq!(
        names(fx.schedules.reserved_host_runnables()),
        vec![WORKGRAPH_WAIT_RUNNABLE.to_string()]
    );
    let refused = handle_schedule_tools_call(
        &fx.schedules,
        "meerkat_schedule_create",
        &create_on(WORKGRAPH_WAIT_CARRIER_RUNNABLE),
    )
    .await
    .expect_err("a caller's schedule on the carrier's runnable is refused");
    assert_eq!(refused.code, SCHEDULE_TOOL_INVALID_ARGUMENTS);
    assert!(
        refused.message.contains(WORKGRAPH_WAIT_CARRIER_RUNNABLE),
        "{}",
        refused.message
    );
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
    host.shutdown().await;
    fx.close(&item).await;
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.carriers_armed.len(), 1, "{pass:?}");
    let carrier = pass.carriers_armed[0].clone();
    let unknown = meerkat_schedule::ScheduleId::new().to_string();
    let call = |tool: &'static str, id: &str| {
        let args = json!({ "schedule_id": id });
        let schedules = &fx.schedules;
        async move { handle_schedule_tools_call(schedules, tool, &args).await }
    };
    let wire = |error: &meerkat_schedule::ScheduleToolError| {
        serde_json::to_string(error).expect("a tool error as JSON")
    };

    // The timer is a caller's to see; the carrier is not.
    let listed = handle_schedule_tools_call(&fx.schedules, "meerkat_schedule_list", &json!({}))
        .await
        .expect("list");
    assert_eq!(listed_ids(&listed), vec![timer.clone()]);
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
        let hidden = call(tool, &carrier)
            .await
            .expect_err("a carrier is not a caller's to read or write");
        assert_eq!(wire(&hidden), wire(&nothing), "{tool}");
    }
    let carriers = fx.carriers().await;
    assert_eq!(carriers.len(), 1, "{carriers:?}");
    assert_eq!(carriers[0].schedule_id.to_string(), carrier);
    assert_eq!(
        carriers[0].phase,
        meerkat_schedule::SchedulePhase::Active,
        "the carrier stays armed"
    );

    // The timer is read, paused and deleted by a caller as any schedule is.
    let read = call("meerkat_schedule_get", &timer)
        .await
        .expect("a wait's timer is read");
    assert_eq!(read["schedule_id"], json!(timer));
    let paused = call("meerkat_schedule_pause", &timer)
        .await
        .expect("a wait's timer is paused");
    assert_eq!(paused["phase"], json!("paused"));
    let deleted = call("meerkat_schedule_delete", &timer)
        .await
        .expect("a wait's timer is deleted");
    assert_eq!(deleted["phase"], json!("deleted"));
}
