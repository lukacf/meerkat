//! Rows for the create spec of a schedule that creates a session, on a
//! gateway: the labels only Meta writes on a session are no member of it,
//! and it names no profile.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use meerkat::surface::{
    NoopScheduleMobHost, ScheduledEventDispatch, ScheduledPromptDispatch,
    SharedScheduleTargetAdapter, SurfaceScheduleMobHost, SurfaceScheduleSessionHost,
    immediate_completed_dispatch,
};
use meerkat::{
    AgentFactory, Config, CreateScheduleRequest, DeliveryDispatch, DeliveryFailureReason,
    FactoryAgentBuilder, MemoryScheduleStore, Occurrence, OccurrencePhase,
    ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleService, ScheduleStore,
    ScheduleTargetDelivery, SessionMaterializationSpec, SessionTargetBinding, TargetProbeOutcome,
};
use meerkat_core::AgentToolDispatcher;
use meerkat_core::types::{SessionId, ToolCallView};
use serde_json::value::RawValue;
use serde_json::{Value, json};

fn call<'a>(name: &'a str, args: &'a RawValue) -> ToolCallView<'a> {
    ToolCallView {
        id: "call-1",
        name,
        args,
    }
}

fn raw(value: &Value) -> Box<RawValue> {
    RawValue::from_string(value.to_string()).unwrap()
}

/// The arguments of a create of a schedule whose fire builds a session from
/// `create`, due an hour from now.
fn creating_a_session_from(create: &Value) -> Value {
    let every_hour = meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
        start_at_utc: chrono::Utc::now() + chrono::Duration::hours(1),
        every_seconds: 3600,
        end_at_utc: None,
    });
    json!({
        "trigger": serde_json::to_value(every_hour).unwrap(),
        "target": {
            "target_kind": "session",
            "type": "materialize_on_demand_session",
            "create": create,
            "action": { "type": "prompt", "prompt": "Run the report." },
        },
    })
}

/// The create specs that carry a label only Meta writes, each with the label
/// its refusal names: every such label as a label of the session, one in
/// another letter case, and one as a label of the session's peer metadata.
fn create_specs_with_a_label_only_meta_writes() -> Vec<(&'static str, Value)> {
    const MODEL: &str = "claude-sonnet-4-5";
    let private_to = crate::access::PRIVATE_TO_LABEL;
    let mut specs: Vec<(&'static str, Value)> = crate::member_comms_id::RESERVED_AUTHORITY_LABELS
        .into_iter()
        .map(|label| {
            (
                label,
                json!({ "model": MODEL, "labels": { label: "someone" } }),
            )
        })
        .collect();
    specs.push((
        private_to,
        json!({ "model": MODEL, "labels": { "Console.Private_To": "someone" } }),
    ));
    specs.push((
        private_to,
        json!({ "model": MODEL, "peer_meta": { "labels": { private_to: "someone" } } }),
    ));
    specs
}

/// Whether `text` names `label`, in any letter case.
fn names(text: &str, label: &str) -> bool {
    text.to_ascii_lowercase()
        .contains(&label.to_ascii_lowercase())
}

/// The schedule service of a gateway that attaches its schedule tools over
/// `store`, as a launch attaches them.
fn gateway_schedule_service(store: Arc<dyn ScheduleStore>) -> ScheduleService {
    let dir = tempfile::tempdir().expect("tempdir");
    let factory = AgentFactory::new(dir.path());
    let builder = FactoryAgentBuilder::new(factory, Config::default());
    super::attach_schedule_tools_with_store(&builder, store).service
}

/// The schedule tools a gateway installs for its agents, attached over a
/// store of their own as a launch attaches them, and the schedule service
/// they write through. The gateway's configuration lets its agents write a
/// schedule that creates a session (`agent_schedules_may_create_sessions`),
/// so the writer is admitted and what is judged is the members of its
/// create spec.
fn gateway_agent_schedule_tools() -> (Arc<dyn AgentToolDispatcher>, ScheduleService) {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = Config::default();
    config.tools.agent_schedules_may_create_sessions = true;
    let builder = FactoryAgentBuilder::new(AgentFactory::new(dir.path()), config);
    let attached =
        super::attach_schedule_tools_with_store(&builder, Arc::new(MemoryScheduleStore::default()));
    let installed = builder
        .default_schedule_tools
        .read()
        .expect("schedule tools slot")
        .clone()
        .expect("installed schedule tools");
    (installed, attached.service)
}

/// The same agent-facing tools over a service that keeps no label: the
/// tools a gateway composes ([`super::agent_schedule_tool_chain`]) over a
/// bare schedule service that admits its agents' schedules that create a
/// session.
fn agent_schedule_tools_over_a_service_that_keeps_no_label()
-> (Arc<dyn AgentToolDispatcher>, ScheduleService) {
    let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
    service.allow_agent_session_creation(true);
    let tools = super::agent_schedule_tool_chain(
        service.clone(),
        super::ScheduleMobTargetRegistry::default(),
    );
    (tools, service)
}

/// A create of a schedule whose fire builds a session from `create`, as a
/// session's turn dispatches it through `tools`.
async fn created_from_a_turn(
    tools: &Arc<dyn AgentToolDispatcher>,
    create: &Value,
) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
    let turn =
        meerkat_core::ToolDispatchContext::default().with_runtime_identity(SessionId::new(), None);
    let args = raw(&creating_a_session_from(create));
    tools
        .dispatch_with_context(call("meerkat_schedule_create", &args), &turn)
        .await
}

/// An agent's schedule tools on a gateway take no create spec that carries
/// a label only Meta writes on a session, as a label or as a label of the
/// session's peer metadata, in any letter case: the create is refused as
/// the other members a session's turn may not write are
/// (`schedule_session_spec_not_allowed`), the refusal names the label, and
/// nothing is stored. A create spec with a label of the agent's own is
/// taken. It is the gateway's schedule service that keeps the labels: the
/// same tools over a service that keeps none take each of the specs.
#[tokio::test]
async fn agent_schedule_tools_refuse_a_create_spec_with_a_label_only_meta_writes() {
    let (tools, service) = gateway_agent_schedule_tools();

    for (label, create) in create_specs_with_a_label_only_meta_writes() {
        match created_from_a_turn(&tools, &create).await {
            Err(meerkat_core::ToolError::PolicyDenied { denial }) => {
                assert_eq!(
                    denial.code, "schedule_session_spec_not_allowed",
                    "{create}: {}",
                    denial.message
                );
                assert!(
                    names(&denial.message, label),
                    "{create}: the refusal names the label {label}: {}",
                    denial.message
                );
            }
            Err(other) => panic!("{create}: refused, but not as a member of the spec: {other}"),
            Ok(_) => panic!("{create}: an agent's create carried the label {label}"),
        }
    }
    assert_eq!(
        service.list().await.unwrap(),
        Vec::new(),
        "nothing is stored"
    );

    let own = json!({ "model": "claude-sonnet-4-5", "labels": { "team": "reports" } });
    created_from_a_turn(&tools, &own)
        .await
        .expect("a label of the agent's own is taken");
    assert_eq!(service.list().await.unwrap().len(), 1);

    let (tools, service) = agent_schedule_tools_over_a_service_that_keeps_no_label();
    let specs = create_specs_with_a_label_only_meta_writes();
    for (label, create) in &specs {
        if let Err(refused) = created_from_a_turn(&tools, create).await {
            panic!("{create}: a service that keeps no label refused {label}: {refused}");
        }
    }
    assert_eq!(service.list().await.unwrap().len(), specs.len());
}

/// The schedule service a gateway attaches its schedule tools over keeps
/// the labels only Meta writes: a create through it whose create spec
/// carries one is refused as an invalid schedule that names the label, and
/// nothing is stored. A create spec with another label is taken.
#[tokio::test]
async fn the_gateways_schedule_service_takes_no_create_spec_with_a_label_only_meta_writes() {
    let service = gateway_schedule_service(Arc::new(MemoryScheduleStore::default()));

    for (label, create) in create_specs_with_a_label_only_meta_writes() {
        let request: CreateScheduleRequest =
            serde_json::from_value(creating_a_session_from(&create)).unwrap();
        match service.create(request).await {
            Err(ScheduleDomainError::InvalidSchedule(text)) => assert!(
                names(&text, label),
                "{create}: the refusal names the label {label}: {text}"
            ),
            other => panic!("{create}: a write carried the label {label}: {other:?}"),
        }
    }
    assert_eq!(
        service.list().await.unwrap(),
        Vec::new(),
        "nothing is stored"
    );

    let own: CreateScheduleRequest = serde_json::from_value(creating_a_session_from(&json!({
        "model": "claude-sonnet-4-5",
        "labels": { "team": "reports" },
    })))
    .unwrap();
    service
        .create(own)
        .await
        .expect("a create spec with another label is taken");
}

/// A session host that counts the sessions it is asked to build and keeps
/// the realm each create spec it is handed names.
struct CountingSessionHost {
    built: Arc<AtomicUsize>,
    handed_realms: Arc<std::sync::Mutex<Vec<Option<String>>>>,
}

#[async_trait]
impl SurfaceScheduleSessionHost for CountingSessionHost {
    async fn probe_session_target(
        &self,
        _binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Ready)
    }

    async fn materialize_session(
        &self,
        occurrence: &Occurrence,
        create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        self.built.fetch_add(1, Ordering::SeqCst);
        self.handed_realms
            .lock()
            .expect("handed realms")
            .push(create.realm_id.clone());
        Ok(occurrence.materialized_session_id())
    }

    async fn deliver_prompt(
        &self,
        _session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Ok(immediate_completed_dispatch(
            occurrence,
            Some(identity.correlation_id.clone()),
        ))
    }

    async fn deliver_event(
        &self,
        _session_id: &SessionId,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Ok(immediate_completed_dispatch(
            occurrence,
            Some(identity.correlation_id.clone()),
        ))
    }
}

/// A create of a schedule that is due now, whose one fire builds a session
/// from `create`.
fn due_now(create: &Value) -> CreateScheduleRequest {
    let mut args = creating_a_session_from(create);
    args["trigger"] = serde_json::to_value(meerkat::TriggerSpec::Once {
        due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(1),
    })
    .unwrap();
    args["planning_horizon_days"] = json!(1);
    args["planning_horizon_occurrences"] = json!(1);
    serde_json::from_value(args).unwrap()
}

/// Start the fire through the same store transitions as the driver. The
/// adapter may bind a materialized session only for the current dispatch.
async fn dispatch_started_by(
    service: &ScheduleService,
    request: CreateScheduleRequest,
) -> Result<Occurrence, ScheduleDomainError> {
    use meerkat_schedule::{
        AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest,
        OccurrenceLifecycleInput,
    };

    let schedule = service.create(request).await?;
    let store = service.store();
    let owner = "create-spec-test";
    let AcquireScheduleExecutorLeaseOutcome::Acquired(lease) = store
        .acquire_executor_lease(AcquireScheduleExecutorLeaseRequest {
            owner_id: owner.into(),
            lease_duration: chrono::Duration::minutes(5),
        })
        .await?
    else {
        panic!("the private store already has a schedule executor");
    };
    let claims = store
        .claim_due_occurrences(
            &lease,
            meerkat::ClaimDueRequest {
                owner_id: owner.into(),
                limit: 8,
                lease_duration: chrono::Duration::minutes(1),
            },
        )
        .await?;
    store.release_executor_lease(lease).await?;
    // The realm check also writes two other due schedules to this store.
    let claim = claims
        .transitions
        .iter()
        .map(meerkat_schedule::OccurrenceTransitionCommit::successor)
        .find(|row| {
            row.schedule_id == schedule.schedule_id && row.phase == OccurrencePhase::Claimed
        })
        .expect("the new schedule was claimed");
    let identity = ScheduleDeliveryIdentity::for_occurrence(claim);
    let started = store
        .transition_occurrence_with_receipt_if_current(
            &claim.occurrence_id,
            claim.attempt_count,
            claim.claim_token(),
            OccurrenceLifecycleInput::DispatchStarted {
                correlation_id: Some(identity.correlation_id),
                at_utc: claims.store_now_utc,
            },
            None,
        )
        .await?
        .expect("the original claim still owns the dispatch");
    Ok(started.successor().clone())
}

/// A due schedule in `store` whose fire builds a session from `create`,
/// written through a service that keeps no label, as a release before the
/// labels were kept stored it: its one dispatching occurrence.
async fn stored_earlier(store: &Arc<dyn ScheduleStore>, create: &Value) -> Occurrence {
    stored_earlier_in(store, create, None).await
}

/// [`stored_earlier`] through a service that stood in `realm`, as a release
/// before the realm rule stored a spec that names a realm.
async fn stored_earlier_in(
    store: &Arc<dyn ScheduleStore>,
    create: &Value,
    realm: Option<&meerkat_core::RealmId>,
) -> Occurrence {
    let earlier = ScheduleService::new(Arc::clone(store));
    earlier.stand_in_realm(realm.cloned());
    dispatch_started_by(&earlier, due_now(create))
        .await
        .expect("a service that keeps no label stores the schedule")
}

/// What a fire left: the terminal's phase, failure reason and detail, how
/// many sessions were built, and the realm each create spec handed to the
/// session host named.
struct Fired {
    phase: OccurrencePhase,
    reason: Option<DeliveryFailureReason>,
    detail: Option<String>,
    built: usize,
    handed_realms: Vec<Option<String>>,
}

/// The fire of `occurrence` through the schedule adapter over `service`
/// and a session host that counts.
async fn fired_through(service: ScheduleService, occurrence: &Occurrence) -> Fired {
    let built = Arc::new(AtomicUsize::new(0));
    let handed_realms = Arc::new(std::sync::Mutex::new(Vec::new()));
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(CountingSessionHost {
        built: Arc::clone(&built),
        handed_realms: Arc::clone(&handed_realms),
    });
    let mob_host: Arc<dyn SurfaceScheduleMobHost> =
        Arc::new(NoopScheduleMobHost::new("no mob target in this row"));
    let adapter = SharedScheduleTargetAdapter::new(service, session_host, mob_host);
    let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
    let dispatch = adapter
        .deliver_occurrence(occurrence, &identity)
        .await
        .expect("the fire is answered");
    let terminal = dispatch.completion.await.expect("the fire's terminal");
    let handed_realms = handed_realms.lock().expect("handed realms").clone();
    Fired {
        phase: terminal.phase,
        reason: terminal.delivery_failure_reason,
        detail: terminal.detail,
        built: built.load(Ordering::SeqCst),
        handed_realms,
    }
}

/// The fire of `occurrence` on a gateway over `store`: the terminal's
/// phase, failure reason and detail, and how many sessions were built.
async fn fired_on_a_gateway(
    store: Arc<dyn ScheduleStore>,
    occurrence: &Occurrence,
) -> (
    OccurrencePhase,
    Option<DeliveryFailureReason>,
    Option<String>,
    usize,
) {
    let fired = fired_through(gateway_schedule_service(store), occurrence).await;
    (fired.phase, fired.reason, fired.detail, fired.built)
}

/// A schedule stored before the labels were kept builds no session when it
/// fires on a gateway, if its create spec carries a label only Meta writes:
/// the occurrence ends `DeliveryFailed` as `target_materialization_failed`,
/// its detail names the label, and the session host is asked to build
/// nothing. A stored spec with another label builds as before.
#[tokio::test]
async fn a_fire_on_a_gateway_builds_no_session_from_a_stored_spec_with_a_label_only_meta_writes() {
    for (label, create) in create_specs_with_a_label_only_meta_writes() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let occurrence = stored_earlier(&store, &create).await;

        let (phase, reason, detail, built) = fired_on_a_gateway(store, &occurrence).await;

        assert_eq!(
            (phase, reason, built),
            (
                OccurrencePhase::DeliveryFailed,
                Some(DeliveryFailureReason::TargetMaterializationFailed),
                0
            ),
            "{create}: {detail:?}"
        );
        assert!(
            detail.as_deref().is_some_and(|detail| names(detail, label)),
            "{create}: the detail names the label {label}: {detail:?}"
        );
    }

    let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
    let occurrence = stored_earlier(
        &store,
        &json!({ "model": "claude-sonnet-4-5", "labels": { "team": "reports" } }),
    )
    .await;
    let (phase, reason, detail, built) = fired_on_a_gateway(store, &occurrence).await;
    assert_eq!(
        (phase, reason, built),
        (OccurrencePhase::Completed, None, 1),
        "a stored spec with another label builds: {detail:?}"
    );
}

/// The schedule service of a gateway whose state directory is `state_dir`,
/// attached as both gateways attach it
/// ([`super::attach_schedule_tools_with_identity_targets_reporting`]), and
/// the gateway's own realm: the meerkat-level realm of the installation in
/// that directory, under which the gateway opens its stores.
fn gateway_over(state_dir: &std::path::Path) -> (ScheduleService, meerkat_core::RealmId) {
    let builder = FactoryAgentBuilder::new(AgentFactory::new(state_dir), Config::default());
    let attached =
        super::attach_schedule_tools_with_identity_targets_reporting(&builder, state_dir)
            .expect("the gateway's schedule store opens");
    let own = crate::storage_predecessor::resolve_installation(state_dir)
        .expect("a fresh installation has its realm");
    (attached.service, own)
}

/// A create spec that names `realm`, or none.
fn naming(realm: Option<&str>) -> Value {
    let mut create = json!({ "model": "claude-sonnet-4-5" });
    if let Some(realm) = realm {
        create["realm_id"] = json!(realm);
    }
    create
}

/// A SCHEDULE STORED BEFORE THE UPGRADE KEEPS FIRING ON A GATEWAY. A
/// gateway's schedules stand in the gateway's own realm, the meerkat-level
/// realm of its installation. A schedule stored by an earlier release whose
/// create spec names that realm builds its session when it fires, and the
/// session host is handed the spec as stored.
#[tokio::test]
async fn a_stored_spec_that_names_the_gateways_own_realm_fires_on_a_gateway() {
    let state = tempfile::tempdir().expect("tempdir");
    let (service, own) = gateway_over(state.path());
    let occurrence =
        stored_earlier_in(&service.store(), &naming(Some(own.as_str())), Some(&own)).await;

    let fired = fired_through(service, &occurrence).await;

    assert_eq!(
        (fired.phase, fired.reason, fired.built),
        (OccurrencePhase::Completed, None, 1),
        "a stored spec that names the gateway's own realm builds: {:?}",
        fired.detail
    );
    assert_eq!(
        fired.handed_realms,
        vec![Some(own.as_str().to_string())],
        "the session host is handed the spec as stored"
    );
}

/// ON A GATEWAY A CREATE SPEC NAMES THE GATEWAY'S OWN REALM OR NONE. A write
/// through the gateway's schedule service takes a spec that names the
/// gateway's own realm and one that names none. A spec that names another
/// realm is refused when it is written, as an invalid schedule that names
/// the member, and one stored by an earlier release builds no session when
/// it fires: the occurrence ends `DeliveryFailed` as
/// `target_materialization_failed` and its detail names the member.
#[tokio::test]
async fn a_gateway_takes_a_create_spec_that_names_its_own_realm_or_none_and_no_other() {
    let state = tempfile::tempdir().expect("tempdir");
    let (service, own) = gateway_over(state.path());

    for named in [Some(own.as_str()), None] {
        let taken = service.create(due_now(&naming(named))).await;
        assert!(
            taken.is_ok(),
            "a spec that names {named:?} is taken: {taken:?}"
        );
    }
    let refused = service.create(due_now(&naming(Some("another")))).await;
    assert!(
        matches!(
            &refused,
            Err(ScheduleDomainError::InvalidSchedule(text)) if text.contains("realm_id")
        ),
        "a spec that names another realm is refused when it is written: {refused:?}"
    );

    let another = meerkat_core::RealmId::parse("another").expect("realm id");
    let occurrence =
        stored_earlier_in(&service.store(), &naming(Some("another")), Some(&another)).await;
    let fired = fired_through(service, &occurrence).await;
    assert_eq!(
        (fired.phase, fired.reason, fired.built),
        (
            OccurrencePhase::DeliveryFailed,
            Some(DeliveryFailureReason::TargetMaterializationFailed),
            0
        ),
        "a stored spec that names another realm builds no session: {:?}",
        fired.detail
    );
    assert!(
        fired
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("realm_id")),
        "the detail names the member: {:?}",
        fired.detail
    );
}

/// A SPEC THAT NAMES NO REALM IS BUILT AS BEFORE. On a gateway the session
/// host is handed a create spec that names no realm as it is stored, naming
/// none: what such a session is built with is the session host's to say, as
/// before, and the gateway's realm is not written into the spec.
#[tokio::test]
async fn a_spec_that_names_no_realm_reaches_a_gateways_session_host_naming_none() {
    let state = tempfile::tempdir().expect("tempdir");
    let (service, _own) = gateway_over(state.path());
    let occurrence = dispatch_started_by(&service, due_now(&naming(None)))
        .await
        .expect("a spec that names no realm is taken");

    let fired = fired_through(service, &occurrence).await;

    assert_eq!(
        (fired.phase, fired.reason, fired.built),
        (OccurrencePhase::Completed, None, 1),
        "a spec that names no realm builds: {:?}",
        fired.detail
    );
    assert_eq!(
        fired.handed_realms,
        vec![None],
        "the session host is handed the spec naming no realm"
    );
}

/// The create specs that name a profile for the session they create, each
/// with the label key as the spec writes it: the label `profile_name` as a
/// label of the session, in another letter case, and as a label of the
/// session's peer metadata.
fn create_specs_that_name_a_profile() -> Vec<(&'static str, Value)> {
    const MODEL: &str = "claude-sonnet-4-5";
    vec![
        (
            "profile_name",
            json!({ "model": MODEL, "labels": { "profile_name": "operator" } }),
        ),
        (
            "Profile_Name",
            json!({ "model": MODEL, "labels": { "Profile_Name": "operator" } }),
        ),
        (
            "profile_name",
            json!({ "model": MODEL, "peer_meta": { "labels": { "profile_name": "operator" } } }),
        ),
    ]
}

/// `occurrence` as a gateway is handed it from a store that holds a create
/// spec written before a write was held to the spec's rules: the spec of its
/// target, replaced by `create`. A write through a schedule service refuses
/// such a spec, so it is put on the occurrence itself.
fn with_stored_create_spec(mut occurrence: Occurrence, create: &Value) -> Occurrence {
    let meerkat::TargetBinding::Session(binding) = &mut occurrence.target_snapshot else {
        panic!("expected a session target binding");
    };
    let SessionTargetBinding::MaterializeOnDemandSession { create: stored, .. } = binding.as_mut()
    else {
        panic!("expected a session created on demand");
    };
    *stored = serde_json::from_value(create.clone()).expect("a create spec");
    occurrence
}

/// ON A GATEWAY A CREATE SPEC NAMES NO PROFILE. Which profile a session is
/// built as is a fact a mob states for its member, and a gateway hands it to
/// its application's build callback. The create spec of a schedule that
/// creates a session carries no `profile_name` label, as a label or as a
/// label of the session's peer metadata, in any letter case. An agent's
/// schedule tools refuse such a create as the other members a session's turn
/// may not write are (`schedule_session_spec_not_allowed`), the refusal
/// names the label, and nothing is stored; a write through the gateway's
/// schedule service is refused as an invalid schedule that names the label;
/// and a schedule stored earlier with one builds no session when it fires:
/// the occurrence ends `DeliveryFailed` as `target_materialization_failed`
/// and its detail names the label.
#[tokio::test]
async fn a_create_spec_on_a_gateway_names_no_profile() {
    let (tools, agents_service) = gateway_agent_schedule_tools();
    for (label, create) in create_specs_that_name_a_profile() {
        match created_from_a_turn(&tools, &create).await {
            Err(meerkat_core::ToolError::PolicyDenied { denial }) => {
                assert_eq!(
                    denial.code, "schedule_session_spec_not_allowed",
                    "{create}: {}",
                    denial.message
                );
                assert!(
                    denial.message.contains(label),
                    "{create}: the refusal names the label {label}: {}",
                    denial.message
                );
            }
            Err(other) => panic!("{create}: refused, but not as a member of the spec: {other}"),
            Ok(_) => panic!("{create}: an agent's create named a profile"),
        }
    }
    assert_eq!(
        agents_service.list().await.unwrap(),
        Vec::new(),
        "nothing is stored"
    );

    let service = gateway_schedule_service(Arc::new(MemoryScheduleStore::default()));
    for (label, create) in create_specs_that_name_a_profile() {
        let request: CreateScheduleRequest =
            serde_json::from_value(creating_a_session_from(&create)).unwrap();
        match service.create(request).await {
            Err(ScheduleDomainError::InvalidSchedule(text)) => assert!(
                text.contains(label),
                "{create}: the refusal names the label {label}: {text}"
            ),
            other => panic!("{create}: a write named a profile: {other:?}"),
        }
    }
    assert_eq!(
        service.list().await.unwrap(),
        Vec::new(),
        "nothing is stored"
    );

    for (label, create) in create_specs_that_name_a_profile() {
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::default());
        let dispatching = stored_earlier(&store, &json!({ "model": "claude-sonnet-4-5" })).await;
        let occurrence = with_stored_create_spec(dispatching, &create);

        let (phase, reason, detail, built) = fired_on_a_gateway(store, &occurrence).await;

        assert_eq!(
            (phase, reason, built),
            (
                OccurrencePhase::DeliveryFailed,
                Some(DeliveryFailureReason::TargetMaterializationFailed),
                0
            ),
            "{create}: {detail:?}"
        );
        assert!(
            detail
                .as_deref()
                .is_some_and(|detail| detail.contains(label)),
            "{create}: the detail names the label {label}: {detail:?}"
        );
    }
}
