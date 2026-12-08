//! Rows for the create spec of a schedule that creates a session, on a
//! gateway: the labels only Meta writes on a session are no member of it.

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

/// A session host that counts the sessions it is asked to build.
struct CountingSessionHost {
    built: Arc<AtomicUsize>,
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
        _create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        self.built.fetch_add(1, Ordering::SeqCst);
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

/// A due schedule in `store` whose fire builds a session from `create`,
/// written through a service that keeps no label, as a release before the
/// labels were kept stored it: its one planned occurrence.
async fn stored_earlier(store: &Arc<dyn ScheduleStore>, create: &Value) -> Occurrence {
    let mut args = creating_a_session_from(create);
    args["trigger"] = serde_json::to_value(meerkat::TriggerSpec::Once {
        due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(1),
    })
    .unwrap();
    args["planning_horizon_days"] = json!(1);
    args["planning_horizon_occurrences"] = json!(1);
    let earlier = ScheduleService::new(Arc::clone(store));
    let schedule = earlier
        .create(serde_json::from_value(args).unwrap())
        .await
        .expect("a service that keeps no label stores the schedule");
    earlier
        .list_occurrences(&schedule.schedule_id)
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("the create planned an occurrence")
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
    let built = Arc::new(AtomicUsize::new(0));
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(CountingSessionHost {
        built: Arc::clone(&built),
    });
    let mob_host: Arc<dyn SurfaceScheduleMobHost> =
        Arc::new(NoopScheduleMobHost::new("no mob target in this row"));
    let adapter =
        SharedScheduleTargetAdapter::new(gateway_schedule_service(store), session_host, mob_host);
    let identity = ScheduleDeliveryIdentity::for_occurrence(occurrence);
    let dispatch = adapter
        .deliver_occurrence(occurrence, &identity)
        .await
        .expect("the fire is answered");
    let terminal = dispatch.completion.await.expect("the fire's terminal");
    (
        terminal.phase,
        terminal.delivery_failure_reason,
        terminal.detail,
        built.load(Ordering::SeqCst),
    )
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
