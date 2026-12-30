//! One controller restart, two recoveries: a turn pending on a member host
//! is resolved once, and an agent whose record this build cannot read is
//! named, with its record left as it was written.
//!
//! The pending turn is the one of the controller restart row of
//! `tests/cross_host_flows.rs`: a flow step against a member placed on a real
//! member host, refused there, whose outcome record write the host loses.
//! The row lives here and not beside that one because writing a record as a
//! later release would have left it is the crate's own test seam.
//!
//! That target's controlling mob runs on the fixture's custom store
//! composition. A start reads created agents' records from that
//! composition's identity store, paired with the journal or not, and names
//! an agent whose record it cannot read. What a custom composition lacks is
//! the identity member store, and without it the mob's own read of a stored
//! record (`identity_records`) answers no row. So the controller's identity
//! store is paired with its journal here, as `MobStorage::in_memory` pairs
//! them, for that read alone: the row reads the record back through the mob
//! to show that it is left as written.

use super::placement_support as placement;
use super::*;
use crate::identity::{
    CreatedIdentityObservation, CreatedIdentityPresence, CreatedIdentityProvenance,
    CreatedIdentityRecord,
};
use crate::runtime::{IDENTITY_ENTRY_PAGE_MAX, IdentityEntryRead};

/// The member placed on the member host.
const MEMBER: &str = "pending-b1";
/// The agent whose record a later release wrote.
const LATER: &str = "later";
const FLOW: &str = "refused-step";
/// Longer than the member host's Pending reconciler needs to come back (its
/// retry is bounded at five seconds), shorter than [`RUN_WAIT`]: a turn that
/// is never recorded ends the step at this timeout.
const STEP_TIMEOUT_MS: u64 = 40_000;
const RUN_WAIT: Duration = Duration::from_mins(1);

/// The record of [`LATER`] as a later release left it: a created agent's
/// record of this release's form, with a field this release does not know.
fn a_record_of_a_later_form(mob_id: &MobId) -> Vec<u8> {
    let record = CreatedIdentityRecord::sealed(
        mob_id.clone(),
        AgentIdentity::from(LATER),
        1,
        CreatedIdentityPresence::Present,
        CreatedIdentityProvenance::new(format!("create-{LATER}"), 1),
    )
    .expect("a sealed created record");
    let mut stored = serde_json::to_value(record).expect("encode the record");
    stored.as_object_mut().expect("a record object").insert(
        "a_field_this_release_does_not_know".to_string(),
        true.into(),
    );
    serde_json::to_vec(&stored).expect("encode the record")
}

/// What the controller's identity store holds for `identity`, as the mob
/// reads it.
async fn the_stored_record(
    handle: &MobHandle,
    identity: &AgentIdentity,
) -> CreatedIdentityObservation {
    handle
        .identity_records(std::slice::from_ref(identity))
        .await
        .expect("the identity store answers")
        .remove(identity)
        .expect("the identity store holds a record of the agent")
}

/// While every record write is lost: the member host holds exactly this turn
/// Pending and has recorded nothing. Returns the turn's input id.
async fn the_turn_is_pending_with_nothing_recorded(
    fixture: &placement::HostDaemonFixture,
    mob_id: &str,
) -> String {
    let record = fixture.host_binding_record(mob_id).await;
    let pending = record
        .turn_outcome_pending
        .get(MEMBER)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        pending.len(),
        1,
        "the tracked turn is Pending on the member host: {pending:?}"
    );
    assert!(
        record.turn_outcomes.get(MEMBER).is_none_or(Vec::is_empty),
        "no outcome is recorded: {:?}",
        record.turn_outcomes
    );
    assert!(
        record
            .turn_outcome_acknowledged
            .get(MEMBER)
            .is_none_or(Vec::is_empty),
        "no outcome was consumed: {:?}",
        record.turn_outcome_acknowledged
    );
    pending[0].input_id.clone()
}

/// The step reports the member's refused run as a failure, with the
/// refusal's own text and not its timeout, once: one ledger entry, the
/// controller owed no outcome any more, and on the member host one consumed
/// outcome of the turn `input_id` and nothing Pending.
async fn the_step_reports_the_refused_run_once(
    handle: &MobHandle,
    fixture: &placement::HostDaemonFixture,
    mob_id: &str,
    run_id: &crate::RunId,
    input_id: &str,
) {
    let run = placement::wait_for_flow_run_terminal(handle, run_id, RUN_WAIT).await;
    assert_eq!(
        run.status,
        MobRunStatus::Failed,
        "a refused member run never completes the step; failures={:?}",
        run.failure_ledger
    );
    let refusal = placement::FailingOnceSessionService::refused_runtime_turn().to_string();
    let reasons = run
        .failure_ledger
        .iter()
        .map(|entry| entry.reason.clone())
        .collect::<Vec<_>>();
    assert!(
        !reasons.iter().any(|reason| reason.contains("timeout")),
        "the step ends with the member's failure, not at its timeout: {reasons:?}"
    );
    assert_eq!(
        reasons
            .iter()
            .filter(|reason| reason.contains(&refusal))
            .count(),
        1,
        "the step reports the member's refused run once, with the refusal's text: {reasons:?}"
    );

    placement::wait_until("the controller is owed no remote turn outcome", || async {
        handle.remote_turn_obligations_observation().is_empty()
    })
    .await;
    placement::wait_until(
        "the one outcome of the turn is consumed and nothing is Pending",
        || async {
            let record = fixture.host_binding_record(mob_id).await;
            let consumed = record
                .turn_outcome_acknowledged
                .get(MEMBER)
                .cloned()
                .unwrap_or_default();
            record
                .turn_outcome_pending
                .get(MEMBER)
                .is_none_or(Vec::is_empty)
                && record.turn_outcomes.get(MEMBER).is_none_or(Vec::is_empty)
                && consumed.len() == 1
                && consumed[0].input_id == input_id
        },
    )
    .await;
}

/// The mob names `identity` as an agent whose record this build cannot read:
/// in the entry read, with no member holding the name, in the page of
/// entries and in the census. And the record in the identity store is
/// `as_written`.
async fn the_agent_is_named_and_its_record_is_as_written(
    handle: &MobHandle,
    identity: &AgentIdentity,
    as_written: &CreatedIdentityObservation,
) {
    let read = handle
        .identity_entry(identity)
        .expect("the entry read answers");
    assert!(
        matches!(read, IdentityEntryRead::Unreadable { member: None }),
        "the agent reads unreadable, and no member holds its name: {read:?}"
    );
    let page = handle
        .identity_entries(None, IDENTITY_ENTRY_PAGE_MAX)
        .expect("the page of entries answers");
    assert_eq!(
        page.unreadable,
        vec![identity.clone()],
        "the page of entries names the agent"
    );
    let census = handle.identity_census().expect("the census answers");
    assert_eq!(
        census.unreadable, 1,
        "the census counts the one agent it cannot read"
    );
    assert_eq!(
        &the_stored_record(handle, identity).await,
        as_written,
        "the record is left as it was written"
    );
}

/// The controller after its restart.
struct RestartedController {
    handle: MobHandle,
    /// The directory of the session store the controller's sessions live in.
    _temp: tempfile::TempDir,
}

/// Restart the controller as the loss of its process would: stop only the
/// actor's volatile tasks, writing nothing, and resume over the same stores.
/// These are the steps of the fixture's crash restart
/// (`ControllingMob::crash_restart`). That one rebuilds the fixture's custom
/// composition, which has no identity member store: the restarted mob would
/// still name the agent, but its read of the stored record would answer no
/// row. Here the resumed storage keeps the pairing the mob was created with.
async fn crash_restart_keeping_the_identity_pairing(
    controlling: placement::ControllingMob,
    paired: &InMemoryMobIdentityStore,
) -> RestartedController {
    let placement::ControllingMob {
        handle,
        service,
        storage_metadata,
        storage_identity,
        storage_identity_status,
        storage_runs,
        storage_specs,
        storage_forked_participants,
        temp,
        storage_events,
        ..
    } = controlling;
    handle
        .crash_stop_preserving_durable_work_for_test()
        .await
        .expect("crash-stop the controller without durable terminalization");
    drop(handle);

    let mut storage = MobStorage::custom_with_runtime_metadata(
        storage_events,
        storage_runs,
        storage_specs,
        storage_metadata,
        storage_identity,
        storage_identity_status,
    )
    .with_forked_participant_store(Some(storage_forked_participants));
    let identity_member: Arc<dyn crate::store::MobIdentityMemberStore> = Arc::new(paired.clone());
    storage.identity_member = Some(identity_member);
    let mob_service: Arc<dyn crate::MobSessionService> = service;
    let runtime_adapter = mob_service
        .acquire_runtime_adapter(None)
        .expect("acquire runtime authority")
        .expect("the session service exposes a runtime adapter");
    let controlling_acceptor = crate::ControllingAcceptorConfig::for_session_service(
        "127.0.0.1:0".parse().expect("loopback acceptor address"),
        None,
        Arc::clone(&mob_service),
    );
    let handle = MobBuilder::for_resume(storage)
        .with_session_service(mob_service)
        .with_runtime_adapter(runtime_adapter)
        .with_controlling_acceptor(controlling_acceptor)
        .with_spawn_base_prompt_source(Arc::new(crate::StaticSpawnBasePromptSource(
            placement::CONTROLLING_BASE_PROMPT.to_string(),
        )))
        .notify_orchestrator_on_resume(false)
        .resume()
        .await
        .expect("resume the controller over its stores");
    RestartedController {
        handle,
        _temp: temp,
    }
}

/// A mob with a member on another host and a turn pending there, and in the
/// controller's store one agent's record of a later form. The controller is
/// restarted. The restart resolves the pending turn once: the step reports
/// the member's refused run, one outcome of that turn is consumed on the
/// member host, and the controller is owed nothing more. And the same
/// restart names the one agent whose record it cannot read, in the entry
/// read, the page of entries and the census, and leaves the record as it was
/// written, before the turn is resolved and after.
#[tokio::test(flavor = "multi_thread")]
async fn a_controller_restart_resolves_its_pending_remote_turn_once_and_names_the_agent_it_cannot_read()
 {
    let _guard = placement::REAL_COMMS_TEST_LOCK.lock().await;
    let fault = placement::TurnOutcomeRecordWriteFault::losing_every_write();
    let mut opts = placement::HostFixtureOptions::named("recover-both-host").with_member_build();
    // Puts the fixture's wrapper around the member session service; the
    // wrapper answers the step's turn with the refusal.
    opts.record_member_creates = true;
    opts.turn_outcome_record_write_fault = Some(Arc::clone(&fault));
    let fixture = placement::spawn_host_daemon_fixture(opts)
        .await
        .expect("spawn the member host");

    // The controller can read its agents' records back: its identity store
    // is paired with its journal, which the fixture's custom composition
    // leaves out.
    let composed = Arc::new(std::sync::Mutex::new(None));
    let controlling = placement::create_controlling_mob_with_customizer_definition_and_storage(
        "recover-both",
        None,
        |definition| {
            definition.flows.insert(
                crate::FlowId::from(FLOW),
                placement::single_step_flow_with_timeout("worker", "go", STEP_TIMEOUT_MS),
            );
        },
        {
            let composed = Arc::clone(&composed);
            move |events, mut storage, _custom| {
                let paired = InMemoryMobIdentityStore::paired_with_event_store(
                    events,
                    Arc::new(crate::store::SystemMobIdentityStoreClock),
                );
                let identity: Arc<dyn MobIdentityStore> = Arc::new(paired.clone());
                let identity_member: Arc<dyn crate::store::MobIdentityMemberStore> =
                    Arc::new(paired.clone());
                storage.identity = Arc::clone(&identity);
                storage.identity_member = Some(identity_member);
                *composed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(paired);
                (storage, identity)
            }
        },
    )
    .await;
    let paired = composed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .expect("the fixture composed the controller's storage");

    // A turn pending on the member host: the step's turn is refused there,
    // and the host loses the write of its outcome record.
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.clone();
    controlling
        .spawn_placed("worker", MEMBER, &report.host_id)
        .await
        .expect("the member materializes on the member host");
    let member_service = fixture
        .failing_create
        .clone()
        .expect("the member session service sits behind the fixture's wrapper");
    member_service.refuse_next_runtime_turns(1);
    let run_id = controlling
        .handle
        .run_flow(crate::FlowId::from(FLOW), serde_json::json!({}))
        .await
        .expect("run the flow against the placed member");
    placement::wait_until(
        "the member host lost the first outcome record write",
        || {
            let fault = Arc::clone(&fault);
            async move { fault.lost_writes() >= 1 }
        },
    )
    .await;
    assert_eq!(
        member_service.runtime_turns_refused(),
        1,
        "the step's turn was refused once, and nothing else ran"
    );
    let input_id = the_turn_is_pending_with_nothing_recorded(&fixture, mob_id.as_str()).await;
    assert_eq!(
        controlling
            .handle
            .remote_turn_obligations_observation()
            .len(),
        1,
        "the controller holds the one turn it is owed an outcome of"
    );

    // One agent's record of a later form, in the controller's store.
    let later = AgentIdentity::from(LATER);
    paired
        .put_raw_identity_row(&mob_id, &later, a_record_of_a_later_form(&mob_id))
        .await;
    let as_written = the_stored_record(&controlling.handle, &later).await;
    assert!(
        matches!(as_written, CreatedIdentityObservation::Unreadable { .. }),
        "the store holds a record of {LATER} this build cannot read: {as_written:?}"
    );

    let controller = crash_restart_keeping_the_identity_pairing(controlling, &paired).await;

    // The restart left the turn where it was, still Pending on the member
    // host, and the member on the roster; and it names the agent whose
    // record it cannot read.
    assert_eq!(
        the_turn_is_pending_with_nothing_recorded(&fixture, mob_id.as_str()).await,
        input_id,
        "the restart neither dropped nor replaced the pending turn"
    );
    assert!(
        controller
            .handle
            .list_members()
            .await
            .iter()
            .any(|member| member.agent_identity.as_str() == MEMBER),
        "the member on the member host is on the restarted controller's roster"
    );
    the_agent_is_named_and_its_record_is_as_written(&controller.handle, &later, &as_written).await;

    // The member host records again: the restarted controller resolves the
    // turn, once.
    fault.heal();
    the_step_reports_the_refused_run_once(
        &controller.handle,
        &fixture,
        mob_id.as_str(),
        &run_id,
        &input_id,
    )
    .await;
    the_agent_is_named_and_its_record_is_as_written(&controller.handle, &later, &as_written).await;

    fixture.shutdown().await;
}
