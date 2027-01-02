//! Wire meerkat's per-session schedule tools + firing host into the gateways.
//!
//! A mob profile's `tools.schedule = true` maps (in `meerkat-mob`) to
//! `override_schedule = Enable`, which already resolves on. But the schedule
//! tools only compose if the agent factory's `default_schedule_tools` slot
//! holds a dispatcher — and the meta gateways never populated it, so the
//! `meerkat_schedule_*` surface was silently absent even when the capability
//! was declared and allow-listed.
//!
//! [`attach_schedule_tools`] fills that slot (members can author schedules) and
//! [`spawn_schedule_host`] runs the runtime-backed driver (authored schedules
//! actually fire: at due time it materializes a session and runs the prompt as
//! a real agent turn). Both back onto a single durable [`ScheduleService`].
//!
//! [`steward_dream_runnable_host`] + [`ensure_steward_dream_schedule`] register
//! the memory steward's dream as a host-runnable schedule target (§8.5 /
//! upstream ask 7), so the dream fires as a durable, misfire-aware occurrence
//! through the same host instead of a bare in-process interval loop.
//!
//! This is Meta's only scheduling authority. It owns durable definitions,
//! occurrence claims, firing records, and target delivery.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use meerkat::surface::{
    NoopScheduleMobHost, ScheduleHostHandle, SurfaceScheduleMobHost, immediate_completed_dispatch,
    immediate_delivery_failure, parse_mob_member_schedule_identity,
    spawn_runtime_backed_schedule_host_with_mobs,
};
use meerkat::{
    Config, CreateScheduleRequest, FactoryAgentBuilder, HostRunnable, HostRunnableError,
    HostRunnableInvocation, HostRunnableName, HostRunnableOutcome, HostRunnableRegistry,
    HostRunnableTargetBinding, IntervalTriggerSpec, MobTargetBinding, Occurrence, OccurrenceFilter,
    OccurrencePhase, PersistentSessionService, Schedule, ScheduleFilter, SchedulePhase,
    ScheduleRunnableHost, ScheduleService, ScheduleStore, ScheduleToolDispatcher,
    ScheduledMobAction, ScheduledSessionAction, SessionAgentBuilder, SessionTargetBinding,
    SqliteScheduleStore, TargetBinding, TriggerSpec, UpdateScheduleRequest,
};
use meerkat_core::AgentToolDispatcher as _;
use meerkat_core::service::SessionBuildOptions;
use meerkat_mob::runtime::MobHandle;
use meerkat_mob::{
    MobExternalDeliveryIntent, MobExternalDeliveryPhase, MobExternalDeliveryTargetKind,
    MobExternalDeliveryTerminal,
};
use meerkat_mob_mcp::{MobMcpScheduleHost, MobMcpState};
use meerkat_runtime::MeerkatMachine;
use serde_json::{Map, Value};

use crate::identity_first::gateway_bridges::CallbackBridge;
use crate::memory::steward::StewardEngine;
use crate::mob_announcements::{AnnouncementSource, SourceRunners, SourceState};

/// File name for the durable schedule store, kept beside the runtime DB so a
/// gateway and a library-mode runtime pointed at the same dir share state.
pub const SCHEDULE_STORE_FILE: &str = "schedule.sqlite";

/// JSON-RPC callback method the gateway sends to the SDK host when a
/// host-runnable schedule target registered via
/// `runtime_options.host_runnables` fires. Params:
/// `{runnable, occurrence: {schedule_id, occurrence_id, due_at, payload?}}`.
pub const SCHEDULE_FIRE_CALLBACK_METHOD: &str = "callback/schedule_fire";

/// Reserved host-runnable name for the memory steward's scheduled dream
/// (§8.5 / upstream ask 7). Stable across boots: the find-or-create schedule
/// keys idempotency on a target that names this runnable.
pub const STEWARD_DREAM_RUNNABLE: &str = "meta.memory.steward.dream";

/// Schedule name for the steward dream, used only for operator legibility in
/// schedule listings — idempotency keys on the host-runnable target, not this.
pub(crate) const STEWARD_DREAM_SCHEDULE_NAME: &str = "meta-memory-steward-dream";

/// The label of the host's own steward dream schedule: the schedule
/// [`ensure_steward_dream_schedule`] keeps carries it. The label is the
/// host's: agents' schedule tools take no create or update that carries it.
pub const STEWARD_DREAM_LABEL: &str = "meta.memory.steward.schedule";

/// A [`HostRunnable`] that runs one guarded dream occurrence of the host: a
/// dream attempt of the launch's steward, then one of the steward of each
/// mob the launch hosts beside its launch mob that is loaded and keeps
/// memory ([`crate::memory_wiring::dream_for_the_host`]). Registered with
/// the schedule host so the dream fires as a durable, misfire-aware
/// schedule occurrence instead of a bare in-process interval loop.
struct StewardDreamRunnable {
    engine: Arc<StewardEngine>,
    /// The dreams of the mobs the launch hosts beside its launch mob, read
    /// at each fire. `None`: the launch hosts none.
    hosted: Option<crate::memory_wiring::HostedMobDreams>,
}

#[async_trait]
impl HostRunnable for StewardDreamRunnable {
    async fn run(
        &self,
        _invocation: HostRunnableInvocation,
    ) -> Result<HostRunnableOutcome, HostRunnableError> {
        // `dream_now` is fully self-gating (enabled / min-signals / budget)
        // and never returns an error — a skipped dream is a normal outcome,
        // not an occurrence failure. Always report completion so the
        // occurrence lands terminal-complete.
        crate::memory_wiring::dream_for_the_host(&self.engine, self.hosted.as_ref()).await;
        Ok(HostRunnableOutcome::completed())
    }
}

/// Build a host-runnable registry exposing the steward's dream, when a steward
/// engine is present. Returned as `Arc<dyn ScheduleRunnableHost>` for
/// [`spawn_schedule_host`]'s `runnable_host`; `None` when there is no steward
/// to drive (the schedule host then serves session/mob targets only).
#[must_use]
// The runnable name is a non-empty const and registration into a fresh
// registry cannot duplicate — both expects are structurally infallible.
#[allow(clippy::expect_used)]
pub fn steward_dream_runnable_host(
    steward: Option<Arc<StewardEngine>>,
) -> Option<Arc<dyn ScheduleRunnableHost>> {
    let engine = steward?;
    let mut registry = HostRunnableRegistry::new();
    let name = HostRunnableName::parse(STEWARD_DREAM_RUNNABLE)
        .expect("STEWARD_DREAM_RUNNABLE is a non-empty runnable name");
    registry
        .register(
            name,
            Arc::new(StewardDreamRunnable {
                engine,
                hosted: None,
            }),
        )
        .expect("first registration into a fresh registry cannot duplicate");
    Some(Arc::new(registry))
}

/// A [`HostRunnable`] whose fire forwards over the SDK callback bridge as
/// [`SCHEDULE_FIRE_CALLBACK_METHOD`], so the app process (Python/TypeScript)
/// runs the occurrence deterministically — no LLM turn is involved.
///
/// A bridge error (handler raised, no handler registered for the name, host
/// gone, callback timeout) is reported as a typed runnable FAILURE so the
/// schedule store records the occurrence attempt as failed rather than
/// silently completing. The app's JSON result is logged and dropped:
/// upstream's `HostRunnableOutcome` deliberately carries no success payload
/// (occurrence completion consumes no detail).
struct CallbackHostRunnable {
    bridge: Arc<dyn CallbackBridge>,
}

#[async_trait]
impl HostRunnable for CallbackHostRunnable {
    async fn run(
        &self,
        invocation: HostRunnableInvocation,
    ) -> Result<HostRunnableOutcome, HostRunnableError> {
        let mut occurrence = Map::new();
        occurrence.insert(
            "schedule_id".to_string(),
            Value::String(invocation.schedule_id.to_string()),
        );
        occurrence.insert(
            "occurrence_id".to_string(),
            Value::String(invocation.occurrence_id.to_string()),
        );
        occurrence.insert(
            "due_at".to_string(),
            Value::String(invocation.trigger_time.to_rfc3339()),
        );
        if let Some(params) = invocation.params.as_deref() {
            match serde_json::from_str::<Value>(params.get()) {
                Ok(payload) => {
                    occurrence.insert("payload".to_string(), payload);
                }
                Err(error) => {
                    // The binding canonicalizes params at every ingress, so a
                    // non-JSON payload here is store corruption — fail the
                    // occurrence rather than firing with silently dropped params.
                    return Err(HostRunnableError::Failed {
                        detail: format!("host-runnable params are not valid JSON: {error}"),
                    });
                }
            }
        }
        let params = serde_json::json!({
            "runnable": invocation.runnable.as_str(),
            "occurrence": Value::Object(occurrence),
        });
        match self
            .bridge
            .call(SCHEDULE_FIRE_CALLBACK_METHOD, params)
            .await
        {
            Ok(result) => {
                tracing::debug!(
                    runnable = %invocation.runnable,
                    occurrence_id = %invocation.occurrence_id,
                    %result,
                    "callback schedule fire completed"
                );
                Ok(HostRunnableOutcome::completed())
            }
            Err(detail) => Err(HostRunnableError::Failed { detail }),
        }
    }
}

/// Compose the gateway's schedule runnable host: the steward dream (when a
/// steward engine is present) plus SDK-registered callback runnables
/// (`runtime_options.host_runnables`), each forwarding its fire over the
/// callback bridge as [`SCHEDULE_FIRE_CALLBACK_METHOD`].
///
/// `Ok(None)` when there is nothing to register (the schedule host then
/// serves session/mob targets only). `Err` on a duplicate runnable name —
/// including a callback runnable colliding with the reserved
/// [`STEWARD_DREAM_RUNNABLE`] name.
pub fn gateway_runnable_host(
    steward: Option<Arc<StewardEngine>>,
    callback_runnables: Option<(Arc<dyn CallbackBridge>, Vec<HostRunnableName>)>,
) -> Result<Option<Arc<dyn ScheduleRunnableHost>>, String> {
    gateway_runnable_host_with(steward, callback_runnables, Vec::new())
}

/// A Rust host's own schedule runnables, each under the name a
/// host-runnable target calls it by.
pub type HostRunnables = Vec<(HostRunnableName, Arc<dyn HostRunnable>)>;

/// [`gateway_runnable_host`], with the Rust host's own runnables
/// (`GatewayHostComposition::host_runnables`) registered beside the
/// steward's and the SDK's callback runnables. Core hands each fire's
/// [`HostRunnableInvocation`] to such a runnable unchanged, its delivery
/// idempotency key included. `Err` on a duplicate name, as for the others,
/// on the steward's reserved name, and on the console schedules' reserved
/// name (`meta.console.scheduled_send`) for a callback or host runnable.
pub fn gateway_runnable_host_with(
    steward: Option<Arc<StewardEngine>>,
    callback_runnables: Option<(Arc<dyn CallbackBridge>, Vec<HostRunnableName>)>,
    host_runnables: HostRunnables,
) -> Result<Option<Arc<dyn ScheduleRunnableHost>>, String> {
    gateway_runnable_host_over(steward, None, callback_runnables, host_runnables)
}

/// [`gateway_runnable_host_with`], where the steward's dream runnable also
/// dreams for the mobs the launch hosts beside its launch mob: `hosted`
/// answers their dreams at each fire.
// The steward runnable name is a non-empty const, so its parse is infallible.
#[allow(clippy::expect_used)]
pub(crate) fn gateway_runnable_host_over(
    steward: Option<Arc<StewardEngine>>,
    hosted: Option<crate::memory_wiring::HostedMobDreams>,
    callback_runnables: Option<(Arc<dyn CallbackBridge>, Vec<HostRunnableName>)>,
    host_runnables: HostRunnables,
) -> Result<Option<Arc<dyn ScheduleRunnableHost>>, String> {
    let mut registry = HostRunnableRegistry::new();
    let mut registered = false;
    if let Some(engine) = steward {
        let name = HostRunnableName::parse(STEWARD_DREAM_RUNNABLE)
            .expect("STEWARD_DREAM_RUNNABLE is a non-empty runnable name");
        registry
            .register(name, Arc::new(StewardDreamRunnable { engine, hosted }))
            .map_err(|error| error.to_string())?;
        registered = true;
    }
    if let Some((bridge, names)) = callback_runnables {
        for name in names {
            // The console schedules' runnable name is Meta's.
            crate::console_schedules::refuse_reserved_runnable_name(&name)?;
            registry
                .register(
                    name,
                    Arc::new(CallbackHostRunnable {
                        bridge: Arc::clone(&bridge),
                    }),
                )
                .map_err(|error| error.to_string())?;
            registered = true;
        }
    }
    for (name, runnable) in host_runnables {
        // The steward's name is Meta's, with or without a steward here.
        if name.as_str() == STEWARD_DREAM_RUNNABLE {
            return Err(format!(
                "host runnable name '{name}' is reserved for the memory steward"
            ));
        }
        crate::console_schedules::refuse_reserved_runnable_name(&name)?;
        registry
            .register(name, runnable)
            .map_err(|error| error.to_string())?;
        registered = true;
    }
    Ok(registered.then(|| Arc::new(registry) as Arc<dyn ScheduleRunnableHost>))
}

/// The label every source runner schedule Meta makes carries. A schedule
/// without it is never Meta's to change or end, whatever it targets: a
/// host's own schedule of its collector stays the host's. The label is the
/// host's at any value: agents' schedule tools take no create or update
/// that carries it.
pub const SOURCE_RUNNER_LABEL: &str = "mob_announcements.source_runner";

/// The label's value on the runner schedules this version makes. Only a
/// schedule carrying it is kept across a start; a labelled schedule with
/// any other value (one an earlier version made, which carried "1") ends
/// and the source's schedule is made anew. The key is unchanged, so an
/// earlier version still reads these schedules as its own.
const SOURCE_RUNNER_MARK: &str = "2";

/// The params a source runner's schedule carries: the source its collector
/// reads.
fn source_runner_params(source: &AnnouncementSource) -> Value {
    serde_json::json!({
        "mob_id": source.mob_id.as_str(),
        "source_id": source.source_id.as_str(),
    })
}

/// A host-runnable target's runnable and parsed params, if it is one.
fn host_runnable_target(target: &TargetBinding) -> Option<(HostRunnableName, Value)> {
    let TargetBinding::HostRunnable(binding) = target else {
        return None;
    };
    let params = serde_json::from_str::<Value>(binding.params.as_ref()?.get()).ok()?;
    Some((binding.runnable.clone(), params))
}

/// A source runner schedule Meta made, with its runnable and the params
/// naming its source.
type RunnerSchedule = (Schedule, HostRunnableName, Value);

/// The boxed `Send` future an `#[async_trait]` method returns. The schedule
/// hosts below name it where they write such a method out by hand.
type BoxedSend<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Every schedule on `service` that carries [`SOURCE_RUNNER_LABEL`]: the
/// source runner schedules (a host runnable with a source as params), in
/// the order they were stored, and the labelled schedules that are none.
async fn runner_schedules(
    service: &ScheduleService,
) -> Result<(Vec<RunnerSchedule>, Vec<Schedule>), String> {
    let mut labelled: Vec<Schedule> = service
        .list()
        .await
        .map_err(|error| format!("list schedules: {error}"))?
        .into_iter()
        .filter(|schedule| schedule.config.labels.contains_key(SOURCE_RUNNER_LABEL))
        .collect();
    labelled.sort_by_cached_key(|schedule| {
        (
            schedule.config.created_at_utc,
            schedule.schedule_id.to_string(),
        )
    });
    let mut runners = Vec::new();
    let mut others = Vec::new();
    for schedule in labelled {
        match host_runnable_target(&schedule.target) {
            Some((runnable, params)) => runners.push((schedule, runnable, params)),
            None => others.push(schedule),
        }
    }
    Ok((runners, others))
}

/// Both the cadence decision and the need to resume came from one
/// listed row. Commit both together if necessary, while it still matches.
async fn restore_runner_schedule(
    service: &ScheduleService,
    schedule: &Schedule,
    trigger: Option<TriggerSpec>,
) -> Result<(), meerkat::ScheduleDomainError> {
    let selected = service.as_observed(schedule);
    let paused = schedule.phase == SchedulePhase::Paused;
    if let Some(trigger) = trigger {
        let update = UpdateScheduleRequest {
            trigger: Some(trigger),
            ..Default::default()
        };
        if paused {
            selected.update_and_resume(update).await?;
        } else {
            selected.update(update).await?;
        }
    } else if paused {
        selected.resume().await?;
    }
    Ok(())
}

/// Bring `source`'s runner schedule in line with its record, given the
/// runner schedules Meta made for it (`theirs`). A source with a runner has
/// exactly one, keyed on the runner's host runnable AND the params naming
/// the source (never the runnable alone, so sources sharing one collector
/// keep separate schedules), firing every `every_seconds` from `now_utc` on
/// (a source starts collecting when it is declared, not one interval
/// later), under Core's default overlap (skip while the previous fire runs)
/// and misfire (skip a late fire: the next one reads from the cursor anyway)
/// policies. A changed cadence updates that schedule in place, from
/// `now_utc`; a changed runnable replaces it; no runner, or an ended source,
/// ends it. A paused source keeps its schedule: the collector reads the
/// pause and does nothing.
///
/// The schedule that is kept carries this version's mark
/// ([`SOURCE_RUNNER_MARK`]), the one stored first if several do. It is
/// resumed when it is paused, and retimed from `now_utc` whenever its
/// trigger is not the source's (another interval, an end time, a start
/// that has not come). Every other labelled schedule for the source ends,
/// one an earlier version made included: the source's schedule is then
/// made anew.
async fn apply_source_runner(
    service: &ScheduleService,
    source: &AnnouncementSource,
    theirs: Vec<RunnerSchedule>,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let wanted = source
        .runner
        .as_ref()
        .filter(|_| source.state != SourceState::Ended);
    let runnable = wanted
        .map(|runner| HostRunnableName::parse(runner.host_runnable.as_str()))
        .transpose()
        .map_err(|error| format!("source runner host runnable: {error}"))?;
    let mut kept: Option<Schedule> = None;
    for (schedule, target_runnable, _) in theirs {
        if kept.is_none()
            && runnable.as_ref() == Some(&target_runnable)
            && schedule
                .config
                .labels
                .get(SOURCE_RUNNER_LABEL)
                .is_some_and(|value| value == SOURCE_RUNNER_MARK)
        {
            kept = Some(schedule);
            continue;
        }
        service
            .selected_by_target(&schedule)
            .delete()
            .await
            .map_err(|error| format!("end a source runner schedule: {error}"))?;
    }
    let (Some(runner), Some(runnable)) = (wanted, runnable) else {
        return Ok(());
    };
    let every_seconds = runner.every_seconds;
    let trigger = TriggerSpec::Interval(IntervalTriggerSpec {
        start_at_utc: now_utc,
        every_seconds,
        end_at_utc: None,
    });
    match kept {
        Some(schedule) => {
            let the_sources = matches!(
                &schedule.trigger,
                TriggerSpec::Interval(spec)
                    if spec.every_seconds == every_seconds
                        && spec.end_at_utc.is_none()
                        && spec.start_at_utc <= now_utc
            );
            restore_runner_schedule(service, &schedule, (!the_sources).then_some(trigger))
                .await
                .map_err(|error| format!("restore a source runner schedule: {error}"))?;
        }
        None => {
            let params = meerkat::HostRunnableParams::try_from(source_runner_params(source))
                .map_err(|error| format!("source runner params: {error}"))?;
            service
                .create(CreateScheduleRequest {
                    name: Some(format!(
                        "mob announcement source {} {}",
                        source.mob_id, source.source_id
                    )),
                    description: Some(
                        "Runs a mob announcement source's collector (host-runnable target)"
                            .to_string(),
                    ),
                    trigger,
                    target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                        runnable,
                        params: Some(params),
                    }),
                    misfire_policy: meerkat::MisfirePolicy::default(),
                    overlap_policy: meerkat::OverlapPolicy::default(),
                    missing_target_policy: meerkat::MissingTargetPolicy::default(),
                    labels: BTreeMap::from([(
                        SOURCE_RUNNER_LABEL.to_string(),
                        SOURCE_RUNNER_MARK.to_string(),
                    )]),
                    planning_horizon_days: None,
                    planning_horizon_occurrences: None,
                })
                .await
                .map_err(|error| format!("create a source runner schedule: {error}"))?;
        }
    }
    Ok(())
}

/// Bring the durable schedule of `source`'s runner in line with its record
/// (see `apply_source_runner` for the rules). Only schedules carrying
/// [`SOURCE_RUNNER_LABEL`] are read, changed or ended.
pub async fn reconcile_source_runner(
    service: &ScheduleService,
    source: &AnnouncementSource,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let params = source_runner_params(source);
    let (runners, _) = runner_schedules(service).await?;
    let theirs = runners
        .into_iter()
        .filter(|(_, _, target_params)| *target_params == params)
        .collect();
    apply_source_runner(service, source, theirs, now_utc).await
}

/// Bring every source runner schedule on `service` in line with `live`, the
/// sources that are not ended, from one read of the schedules: each live
/// source's is kept, made or changed as [`reconcile_source_runner`] would,
/// and a runner schedule naming no live source (its source ended, or is
/// gone) ends, as does a labelled schedule that is no runner schedule (no
/// host runnable, or no source as params). Every source is tried; the
/// failures come back together.
pub async fn reconcile_source_runners(
    service: &ScheduleService,
    live: &[AnnouncementSource],
    now_utc: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let (mut left, unreadable) = runner_schedules(service).await?;
    let mut failures = Vec::new();
    for source in live {
        let params = source_runner_params(source);
        let (theirs, others): (Vec<RunnerSchedule>, Vec<RunnerSchedule>) = left
            .into_iter()
            .partition(|(_, _, target_params)| *target_params == params);
        left = others;
        if let Err(error) = apply_source_runner(service, source, theirs, now_utc).await {
            failures.push(format!("{} {}: {error}", source.mob_id, source.source_id));
        }
    }
    let left = left.into_iter().map(|(schedule, _, _)| schedule);
    for schedule in left.chain(unreadable) {
        if let Err(error) = service.selected_by_target(&schedule).delete().await {
            failures.push(format!(
                "end runner schedule {}: {error}",
                schedule.schedule_id
            ));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

/// Sources' runners kept on this gateway's schedule service.
pub struct ScheduleSourceRunners {
    service: ScheduleService,
}

impl ScheduleSourceRunners {
    pub fn new(service: ScheduleService) -> Self {
        Self { service }
    }
}

#[async_trait]
impl SourceRunners for ScheduleSourceRunners {
    async fn reconcile(&self, source: &AnnouncementSource) -> Result<(), String> {
        reconcile_source_runner(&self.service, source, chrono::Utc::now()).await
    }

    async fn reconcile_all(&self, live: &[AnnouncementSource]) -> Result<(), String> {
        reconcile_source_runners(&self.service, live, chrono::Utc::now()).await
    }
}

/// A launch without the steward must leave its timers dormant, including
/// those created before the host label existed. Other host runnables may
/// still be registered. An enabled steward maintains its own cadence in
/// [`ensure_steward_dream_schedule`].
pub(crate) async fn pause_absent_steward(
    service: &ScheduleService,
    host: Option<&dyn ScheduleRunnableHost>,
) -> Result<(), String> {
    let name =
        HostRunnableName::parse(STEWARD_DREAM_RUNNABLE).map_err(|error| error.to_string())?;
    if host.is_some_and(|host| host.probe_runnable(&name) == meerkat::RunnableProbe::Registered) {
        return Ok(());
    }

    // A damaged neighbour must not keep a healthy dream timer running.
    let (schedules, unreadable) = service
        .list_with_row_faults()
        .await
        .map_err(|error| format!("list schedules: {error}"))?;
    let mut failed = None;
    for schedule in schedules
        .into_iter()
        .filter(crate::console_schedules::is_steward_schedule)
    {
        if let Err(error) = service
            .selected_by_target(&schedule)
            .pause_for_target()
            .await
        {
            failed.get_or_insert_with(|| {
                format!(
                    "pause steward dream schedule {}: {error}",
                    schedule.schedule_id
                )
            });
        }
    }
    if !unreadable.is_empty() {
        failed.get_or_insert_with(|| format!("{} unreadable schedule rows", unreadable.len()));
    }
    failed.map_or(Ok(()), Err)
}

/// Keep the one durable schedule that drives the steward dream runnable at
/// `cadence`. The host's own schedule names the reserved host-runnable target
/// and carries [`STEWARD_DREAM_LABEL`]. Idempotent across boots against the
/// persistent schedule store: a restart reuses that schedule (and its
/// planning cursor) rather than stacking duplicate dreams, resumes it when it
/// is paused, and retimes it in place when the configured cadence changed
/// or its trigger would not run as configured (an end time, a first run
/// later than one interval from now). Every other schedule naming the
/// runnable is deleted, so one schedule runs the steward; of several
/// labelled ones the one stored first stays. Where no schedule of the
/// runnable carries the label (a store written before the label existed)
/// they are all deleted and the host creates its own, first due one
/// interval later.
// The runnable name is a non-empty const, so its parse is infallible.
#[allow(clippy::expect_used)]
pub async fn ensure_steward_dream_schedule(
    service: &ScheduleService,
    cadence: Duration,
    now_utc: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let every_seconds = cadence.as_secs().max(1);
    let runnable = HostRunnableName::parse(STEWARD_DREAM_RUNNABLE)
        .expect("STEWARD_DREAM_RUNNABLE is a non-empty runnable name");

    let schedules = service
        .list()
        .await
        .map_err(|error| format!("list schedules: {error}"))?;
    let (mut hosts, mut others): (Vec<Schedule>, Vec<Schedule>) = schedules
        .into_iter()
        .filter(crate::console_schedules::is_steward_schedule)
        .partition(|schedule| schedule.config.labels.contains_key(STEWARD_DREAM_LABEL));
    hosts.sort_by_cached_key(|schedule| {
        (
            schedule.config.created_at_utc,
            schedule.schedule_id.to_string(),
        )
    });
    let mut hosts = hosts.into_iter();
    let existing = hosts.next();
    others.extend(hosts);

    // First occurrence one interval out (parity with the old loop's initial
    // sleep-then-dream) so a fresh gateway does not dream immediately on boot.
    let start_at_utc = now_utc + chrono::Duration::seconds(every_seconds as i64);
    let trigger = TriggerSpec::Interval(IntervalTriggerSpec {
        start_at_utc,
        every_seconds,
        end_at_utc: None,
    });
    let target = TargetBinding::host_runnable(HostRunnableTargetBinding {
        runnable,
        params: None,
    });

    match existing {
        Some(schedule) => {
            // The host's own trigger: the configured interval, no end, a
            // first run no later than one interval from now. It is left as
            // it is (and keeps its planning cursor); any other is retimed.
            let cadence_unchanged = matches!(
                &schedule.trigger,
                TriggerSpec::Interval(spec)
                    if spec.every_seconds == every_seconds
                        && spec.end_at_utc.is_none()
                        && spec.start_at_utc <= start_at_utc
            );
            restore_runner_schedule(service, &schedule, (!cadence_unchanged).then_some(trigger))
                .await
                .map_err(|error| format!("restore steward dream schedule: {error}"))?;
            if !cadence_unchanged {
                tracing::info!(
                    schedule_id = %schedule.schedule_id,
                    every_seconds,
                    "updated steward dream schedule cadence"
                );
            }
            if schedule.phase == SchedulePhase::Paused {
                tracing::info!(
                    schedule_id = %schedule.schedule_id,
                    "resumed steward dream schedule"
                );
            }
        }
        None => {
            let created = service
                .create(CreateScheduleRequest {
                    name: Some(STEWARD_DREAM_SCHEDULE_NAME.to_string()),
                    description: Some(
                        "Meta memory steward dream (host-runnable target)".to_string(),
                    ),
                    trigger,
                    target,
                    misfire_policy: meerkat::MisfirePolicy::default(),
                    overlap_policy: meerkat::OverlapPolicy::default(),
                    missing_target_policy: meerkat::MissingTargetPolicy::default(),
                    labels: BTreeMap::from([(STEWARD_DREAM_LABEL.to_string(), "1".to_string())]),
                    planning_horizon_days: None,
                    planning_horizon_occurrences: None,
                })
                .await
                .map_err(|error| format!("create steward dream schedule: {error}"))?;
            tracing::info!(
                schedule_id = %created.schedule_id,
                every_seconds,
                "created steward dream schedule (host-runnable target)"
            );
        }
    }

    // One schedule runs the steward: the host's own, kept or created above.
    let mut failed = None;
    for other in others {
        match service.selected_by_target(&other).delete().await {
            Ok(_) => tracing::info!(
                schedule_id = %other.schedule_id,
                "removed a steward dream schedule that is not the host's own"
            ),
            Err(error) => {
                failed.get_or_insert(format!(
                    "remove steward dream schedule {}: {error}",
                    other.schedule_id
                ));
            }
        }
    }
    failed.map_or(Ok(()), Err)
}

#[derive(Clone, Default)]
pub struct ScheduleMobTargetRegistry {
    state: Arc<RwLock<AdoptedMobState>>,
    /// The record of who the adopted runtime's members are private to,
    /// retired members included ([`Self::adopt_mob_runtime`]).
    private_owners: Arc<RwLock<Option<crate::private_owners::PrivateOwners>>>,
    /// The adopted runtime's own mob, over its non-owning observer handle
    /// ([`Self::adopt_mob_runtime`]): Core's entry of an agent's name is read
    /// from it.
    mob: Arc<RwLock<Option<MobHandle>>>,
    /// The host's default mob, as the host stated it at this registry's
    /// first adoption ([`Self::adopt_mob_runtime`]): the launch's mob,
    /// whichever mob an adopted runtime wraps. It is kept for the registry's
    /// life: an adoption that states another one is refused. A stored record
    /// that names no mob is for a member of it
    /// ([`crate::member_key::DefaultMob`]). `None` until a runtime was
    /// adopted.
    default_mob: Arc<RwLock<Option<crate::member_key::DefaultMob>>>,
}

/// The mob state a registry resolves bridge sessions against, held weakly:
/// the runtime's mob runtime owns it, and the schedule tools a session
/// service keeps must not keep a stopped host's mob state alive.
#[derive(Default)]
enum AdoptedMobState {
    /// No mob state was adopted: the runtime has no mobs.
    #[default]
    Unset,
    /// The adopted mob state. It no longer upgrades once its owner dropped
    /// it, when its host stopped.
    Adopted(Weak<MobMcpState>),
}

/// What a registry resolved a bridge session to.
enum MobSessionResolution {
    /// The session's mob and member, or none: no mob state was adopted, or
    /// none of its mobs has the session.
    Resolved(Option<(String, String)>),
    /// The adopted mob state is gone: its host stopped.
    Stopped,
}

/// The member a session target's session is, read without a load
/// ([`ScheduleMobTargetRegistry::session_target_member`]).
enum SessionMember {
    /// A loaded mob's roster holds the session for this member (mob id,
    /// member).
    Seated(String, String),
    /// No loaded mob's roster holds the session, and its stored record
    /// names this member (mob id, member).
    Stored(String, String),
    /// No loaded mob's roster holds the session and no member is named
    /// for it: its stored record names none, nothing is stored for it, the
    /// target names no session, or no mob state stands to read from.
    NoMember,
    /// No loaded mob's roster holds the session, and its stored record
    /// cannot be read while the adopted mob state stands.
    Unreadable,
}

/// What an agent's schedule tools know of the person of the member a
/// target names ([`ScheduleMobTargetRegistry::target_person`]).
enum TargetPerson {
    /// It is not known whose the member is: the closed side for every
    /// caller.
    NotKnown,
    /// The member is private to this person.
    Private(String),
    /// The target names no member, or one private to no one.
    NoOne,
}

/// Whose a session is, as the judge of what an agent's schedule tools show
/// reads it ([`ScheduleMobTargetRegistry::audience_session`]).
enum AudienceSession {
    /// A member of a mob holds the session: the mob.
    Member(String),
    /// Every mob the state knows was read and no member holds the session,
    /// or no mob state was adopted: a host's own session.
    NoMember,
    /// No member of the mobs that were read holds the session, and the mob
    /// state knows a mob whose roster was not read: a member of that mob
    /// may hold the session, so whose it is is not known. With
    /// `handle_withheld` one of those mobs is managed and its handle was
    /// not handed out: its actor runs, and a member of it can be in a
    /// turn. Without it they are mobs that have no actor (not loaded, held
    /// before activation, quarantined).
    NotPlaced { handle_withheld: bool },
    /// The mobs cannot be read: the adopted mob state is gone, the record of
    /// it cannot be read, or its mobs cannot be listed.
    Unreadable,
}

impl ScheduleMobTargetRegistry {
    /// Adopt the mob state bridge sessions resolve against, or forget it
    /// with `None`. The registry keeps only a weak reference to it.
    pub fn set_mob_state(&self, state: Option<Arc<MobMcpState>>) {
        if let Ok(mut guard) = self.state.write() {
            *guard = match state {
                Some(state) => AdoptedMobState::Adopted(Arc::downgrade(&state)),
                None => AdoptedMobState::Unset,
            };
        }
    }

    /// Adopt `runtime`'s mobs: the mob state bridge sessions resolve against
    /// ([`Self::set_mob_state`]), the record of who its members are private
    /// to, which still knows a member its mob has retired, and the runtime's
    /// own mob, whose entry of an agent's name says where the agent stands.
    ///
    /// `host_default_mob` is the host's default mob, as the host states it:
    /// its launch mob. It is never read from `runtime`: a host may serve
    /// several mobs and a registry may adopt the wrapper of any of them. The
    /// registry keeps the first default mob it is told. An adoption that
    /// states another one is refused whole: it is logged as an error, and
    /// the registry keeps the default mob, the mob state, the private owners
    /// and the mob it adopted before, so a stored record that names no mob
    /// stays the launch mob's member's.
    pub(crate) fn adopt_mob_runtime(
        &self,
        runtime: &crate::mob_handle_runtime::MobRuntime,
        host_default_mob: &crate::member_key::DefaultMob,
    ) {
        // The default mob first, and nothing else when it is refused or
        // cannot be recorded.
        let Ok(mut default_mob) = self.default_mob.write() else {
            return;
        };
        if let Some(first) = default_mob.as_ref()
            && first != host_default_mob
        {
            tracing::error!(
                default_mob = %first.mob_id(),
                stated = %host_default_mob.mob_id(),
                adopting = %runtime.handle().mob_id(),
                "a schedule target registry was told a second default mob for its host; the \
                 adoption is refused and the registry keeps what it adopted before"
            );
            return;
        }
        *default_mob = Some(host_default_mob.clone());
        drop(default_mob);
        self.set_mob_state(runtime.agent_mob_mcp_state());
        if let Ok(mut guard) = self.private_owners.write() {
            *guard = Some(runtime.private_owners().clone());
        }
        if let Ok(mut guard) = self.mob.write() {
            *guard = Some(runtime.observer().handle());
        }
    }

    /// The host's default mob, once this registry adopted a runtime of the
    /// host.
    fn default_mob(&self) -> Option<crate::member_key::DefaultMob> {
        self.default_mob.read().ok().and_then(|guard| guard.clone())
    }

    /// This registry on a host whose default mob is `default_mob`, for a
    /// fixture that adopts no runtime.
    #[cfg(test)]
    pub(crate) fn with_default_mob_for_test(
        self,
        default_mob: crate::member_key::DefaultMob,
    ) -> Self {
        if let Ok(mut guard) = self.default_mob.write() {
            *guard = Some(default_mob);
        }
        self
    }

    /// Whether `mob_id` is the adopted runtime's own mob, the launch's mob,
    /// which is never created again. `false` while no runtime is adopted.
    fn is_own_mob(&self, mob_id: &meerkat_mob::MobId) -> bool {
        self.mob
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().map(|mob| mob.mob_id() == mob_id))
            .unwrap_or(false)
    }

    /// The mob member the stored session `session_id` names, for a schedule
    /// that names the session. It is read as Core's schedule host reads it
    /// when it fires a resumable-session target whose session is gone
    /// (`meerkat::surface::recover_mob_member_identity_from_session_target`):
    /// from what the session's stored record keeps, which an archived
    /// session keeps too
    /// ([`meerkat_mob::MobSessionService::load_retained_session_metadata`]).
    ///
    /// `Ok(None)`: no mob state was adopted (the launch hosts no mob a
    /// create could be asked for), its session service keeps no stored
    /// record, nothing is stored under the id, or the stored session names
    /// no mob member. An error: the adopted mob state is gone, or the stored
    /// record cannot be read.
    async fn stored_session_member(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> Result<Option<meerkat_core::MobMemberBinding>, String> {
        let adopted = match self.state.read().as_deref() {
            Ok(AdoptedMobState::Adopted(state)) => Some(state.upgrade()),
            Ok(AdoptedMobState::Unset) => None,
            Err(_) => return Err("which mob state was adopted is unknown".to_string()),
        };
        let state = match adopted {
            None => return Ok(None),
            Some(None) => {
                return Err("the mob state its sessions are read from is gone".to_string());
            }
            Some(Some(state)) => state,
        };
        match state
            .session_service()
            .load_retained_session_metadata(session_id)
            .await
        {
            Ok(stored) => Ok(stored
                .and_then(|stored| stored.session_metadata)
                .and_then(|metadata| metadata.mob_member_binding)),
            Err(meerkat_core::service::SessionError::Unsupported(_)) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Core's entry of the member `member` in the adopted runtime's mob:
    /// `None` when no runtime was adopted, when `mob_id` names another mob,
    /// and for a name that is no identity entry. Read from the machine state
    /// the mob's actor last published: it asks the actor nothing and wakes
    /// nothing.
    fn core_entry(
        &self,
        mob_id: Option<&str>,
        member: &str,
    ) -> Result<Option<meerkat_mob::IdentityEntryView>, meerkat_mob::MobError> {
        let Some(mob) = self.mob.read().ok().and_then(|guard| guard.clone()) else {
            return Ok(None);
        };
        if mob_id.is_some_and(|mob_id| mob_id != mob.mob_id().as_str()) {
            return Ok(None);
        }
        Ok(
            match mob.identity_entry(&meerkat_mob::AgentIdentity::from(member))? {
                meerkat_mob::IdentityEntryRead::Entry(entry) => Some(entry),
                _ => None,
            },
        )
    }

    /// The agent a schedule aimed at `target` is sent to, by its name, when
    /// Core holds that agent archived: the member a member target names, or
    /// the agent an identity target names (by its member id or by its
    /// name). `None` for an agent of any other standing and for a target
    /// that names no agent this way (a session, a helper, a flow, a host
    /// runnable).
    fn archived_target(
        &self,
        target: &TargetBinding,
    ) -> Result<Option<String>, meerkat_mob::MobError> {
        let (mob_id, members) = match target {
            TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => (Some(mob_id.clone()), vec![member_id.clone()]),
                MobTargetBinding::Flow { .. }
                | MobTargetBinding::SpawnHelper { .. }
                | MobTargetBinding::ForkHelper { .. } => return Ok(None),
            },
            TargetBinding::Identity(binding) => {
                match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(named) => (Some(named.mob_id), vec![named.member]),
                    None => (
                        None,
                        vec![
                            binding.identity().to_string(),
                            crate::member_comms_id::mob_member_id_str(binding.identity())
                                .into_owned(),
                        ],
                    ),
                }
            }
            TargetBinding::Session(_) | TargetBinding::HostRunnable(_) => return Ok(None),
        };
        for member in members {
            let archived = self
                .core_entry(mob_id.as_deref(), &member)?
                .is_some_and(|entry| {
                    matches!(
                        entry.standing,
                        meerkat_mob::EntryStanding::Unseated(
                            meerkat_mob::UnseatedEntryCause::Archived
                        )
                    )
                });
            if archived {
                return Ok(Some(
                    crate::member_comms_id::runtime_alias_str(&member).into_owned(),
                ));
            }
        }
        Ok(None)
    }

    /// The sessions Core's entry records for the member `member` of mob
    /// `mob_id`: the session its member is bound to, and, while no member
    /// holds the identity, the session its archive kept, on which its
    /// unarchive seats it again. Empty when no runtime was adopted and for
    /// a name that is no identity entry.
    fn entry_sessions(
        &self,
        mob_id: &str,
        member: &str,
    ) -> Result<Vec<String>, meerkat_mob::MobError> {
        let Some(entry) = self.core_entry(Some(mob_id), member)? else {
            return Ok(Vec::new());
        };
        let bound = match &entry.standing {
            meerkat_mob::EntryStanding::Seated(seated)
            | meerkat_mob::EntryStanding::Retiring(seated) => seated.session_id.as_ref(),
            // No member holds the identity, or it stands in a way this build
            // does not know: no member's session is read for it.
            _ => None,
        };
        Ok(bound
            .into_iter()
            .chain(entry.archived_session.as_ref())
            .map(ToString::to_string)
            .collect())
    }

    async fn resolve_bridge_session(&self, session_id: &str) -> Option<(String, String)> {
        match self.resolve_mob_session(session_id).await {
            MobSessionResolution::Resolved(found) => found,
            MobSessionResolution::Stopped => None,
        }
    }

    /// The person member `member` of mob `mob_id` is private to, as the
    /// adopted runtime's record knows it
    /// ([`crate::private_owners::PrivateOwners::person_of`]): what its
    /// build recorded, else what the event log named. A member neither
    /// holds, whose retirement the memory store recorded as private, is
    /// private to a person nobody is: it is read as private here too, so
    /// no caller is taken for its person.
    fn recorded_private_owner(&self, mob_id: &str, member: &str) -> Option<String> {
        match self
            .private_owners
            .read()
            .ok()?
            .as_ref()?
            .person_of(mob_id, member)
        {
            crate::mob_announcements::MemberPerson::Private(person) => Some(person),
            _ => None,
        }
    }

    /// Whether the mob state this registry adopted still stands: `false`
    /// once its host dropped it, and when none was adopted. A registry
    /// whose record of the adopted state cannot be read answers that it
    /// stands: what it cannot read it does not take for gone.
    fn adopted_mob_state_stands(&self) -> bool {
        match self.state.read().as_deref() {
            Ok(AdoptedMobState::Adopted(state)) => state.strong_count() > 0,
            Ok(AdoptedMobState::Unset) => false,
            Err(_) => true,
        }
    }

    /// Whether the adopted runtime's record does not know whose member
    /// `member` of mob `mob_id` is
    /// ([`crate::private_owners::PrivateOwners::person_for_a_reader`]): it
    /// has not read that mob (the mob was not loaded since the process
    /// started, or its read is still owed) and holds nothing for the
    /// member. The launch's own mob is never answered so. A record that
    /// cannot be read is taken as one that does not know; a registry that
    /// adopted no runtime keeps no record, and nothing is unknown to it.
    fn recorded_person_not_known(&self, mob_id: &str, member: &str) -> bool {
        let Ok(record) = self.private_owners.read() else {
            return true;
        };
        record.as_ref().is_some_and(|record| {
            matches!(
                record.person_for_a_reader(mob_id, member),
                crate::mob_announcements::MemberPerson::NotKnown
            )
        })
    }

    /// The person member `member` is private to: of mob `mob_id`, or of
    /// whichever mob holds it when no mob is named. Read from its roster
    /// labels in the adopted mob state, and for a member its mob's roster
    /// does not hold (or cannot be read for), from the adopted runtime's
    /// record, which knows the members it built or its mobs' logs name,
    /// retired ones included. `None` for a member private to no one, one
    /// neither knows, and when no mob state is adopted.
    async fn member_private_owner(&self, mob_id: Option<&str>, member: &str) -> Option<String> {
        let state = match self.state.read().as_deref() {
            Ok(AdoptedMobState::Adopted(state)) => state.upgrade(),
            Ok(AdoptedMobState::Unset) | Err(_) => return None,
        };
        let handles = match state {
            Some(state) => state.mob_handles_snapshot().await.ok(),
            None => None,
        };
        let Some(handles) = handles else {
            return mob_id.and_then(|mob_id| self.recorded_private_owner(mob_id, member));
        };
        let identity = meerkat_mob::AgentIdentity::from(member);
        for (id, handle) in handles {
            if mob_id.is_some_and(|mob_id| mob_id != id.as_str()) {
                continue;
            }
            if let Ok(Some(entry)) = handle.get_member(&identity).await {
                return crate::access::private_owner(&entry.labels).map(str::to_string);
            }
            if let Some(owner) = self.recorded_private_owner(id.as_str(), member) {
                return Some(owner);
            }
        }
        mob_id.and_then(|mob_id| self.recorded_private_owner(mob_id, member))
    }

    /// Whether whose member `member` of mob `mob_id` is is not known: the
    /// adopted runtime's record does not know it
    /// ([`Self::recorded_person_not_known`]) and no roster of the adopted
    /// mob state holds the member. A member a roster holds is known by its
    /// labels, as [`Self::member_private_owner`] reads it. No mob is loaded
    /// to answer, and nothing is waited for.
    async fn member_person_not_known(&self, mob_id: &str, member: &str) -> bool {
        if !self.recorded_person_not_known(mob_id, member) {
            return false;
        }
        let state = match self.state.read().as_deref() {
            Ok(AdoptedMobState::Adopted(state)) => state.upgrade(),
            Ok(AdoptedMobState::Unset) | Err(_) => None,
        };
        let handles = match state {
            Some(state) => state.mob_handles_snapshot().await.ok(),
            None => None,
        };
        let identity = meerkat_mob::AgentIdentity::from(member);
        for (id, handle) in handles.unwrap_or_default() {
            if id.as_str() == mob_id && matches!(handle.get_member(&identity).await, Ok(Some(_))) {
                return false;
            }
        }
        true
    }

    /// Whether `target` names a member whose person is not known
    /// ([`Self::member_person_not_known`]): the member of a member target
    /// or of an identity target (an identity target that names no mob
    /// names the default mob's member, where the default mob is known), or
    /// the source of a fork helper, or the member a session target's
    /// session is (`session`, read once by [`Self::session_target_member`]
    /// for a session target). The member a loaded mob's roster holds a
    /// session for is known; for a session no roster holds, the member is
    /// the one its stored record names. A stored record that cannot be
    /// read is taken as naming a member whose person is not known. A
    /// session no member is named for, and a target that names no member,
    /// name none.
    async fn target_person_not_known(
        &self,
        target: &TargetBinding,
        session: Option<&SessionMember>,
    ) -> bool {
        match target {
            TargetBinding::Identity(binding) => {
                match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(member) => {
                        self.member_person_not_known(&member.mob_id, &member.member)
                            .await
                    }
                    None => match self.default_mob() {
                        Some(default_mob) => {
                            self.member_person_not_known(
                                default_mob.mob_id().as_str(),
                                binding.identity(),
                            )
                            .await
                        }
                        None => false,
                    },
                }
            }
            TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => self.member_person_not_known(mob_id, member_id).await,
                MobTargetBinding::ForkHelper {
                    mob_id,
                    source_member_id,
                    ..
                } => self.member_person_not_known(mob_id, source_member_id).await,
                MobTargetBinding::SpawnHelper { .. } | MobTargetBinding::Flow { .. } => false,
            },
            TargetBinding::Session(_) => match session {
                Some(SessionMember::Stored(mob_id, member)) => {
                    self.member_person_not_known(mob_id, member).await
                }
                // The state stands and the stored record cannot be read:
                // the closed side.
                Some(SessionMember::Unreadable) => true,
                // A session a loaded mob's roster holds is its member's,
                // and that member is known by its labels.
                Some(SessionMember::Seated(..) | SessionMember::NoMember) | None => false,
            },
            TargetBinding::HostRunnable(_) => false,
        }
    }

    /// The member a session target's session is, read without a load, once
    /// for a call: the member a loaded mob's roster holds the session for;
    /// else the member the session's stored record names
    /// ([`Self::stored_session_member`], which loads no mob). The stored
    /// record is read only while the adopted mob state stands
    /// ([`Self::adopted_mob_state_stands`], asked of the state itself, not
    /// read off an error): once the state is gone (its host stopped) no
    /// mob is left to name a member, and the session names none.
    async fn session_target_member(&self, session: &SessionTargetBinding) -> SessionMember {
        let Some(session_id) = session_target_session(session) else {
            return SessionMember::NoMember;
        };
        if let Some((mob_id, member)) = self.resolve_bridge_session(&session_id).await {
            return SessionMember::Seated(mob_id, member);
        }
        let Ok(session_id) = meerkat::SessionId::parse(&session_id) else {
            return SessionMember::NoMember;
        };
        if !self.adopted_mob_state_stands() {
            return SessionMember::NoMember;
        }
        match self.stored_session_member(&session_id).await {
            Ok(Some(member)) => SessionMember::Stored(member.mob_id, member.member),
            Ok(None) => SessionMember::NoMember,
            Err(_) => SessionMember::Unreadable,
        }
    }

    /// What an agent's schedule tools know of the person of the member
    /// `target` names: that it is not known
    /// ([`Self::target_person_not_known`]), the person the member is
    /// private to ([`Self::target_private_owner`]), or that the target
    /// names no member or one private to no one. A session target's member
    /// is read once for both.
    async fn target_person(&self, target: &TargetBinding) -> TargetPerson {
        let session = match target {
            TargetBinding::Session(session) => Some(self.session_target_member(session).await),
            _ => None,
        };
        if self.target_person_not_known(target, session.as_ref()).await {
            return TargetPerson::NotKnown;
        }
        match self.target_private_owner(target, session.as_ref()).await {
            Some(owner) => TargetPerson::Private(owner),
            None => TargetPerson::NoOne,
        }
    }

    /// The member (mob and member id) a schedule tool call's turn belongs
    /// to: the member holding the dispatch's origin session, if a member
    /// holds it.
    async fn calling_member(
        &self,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Option<(String, String)> {
        let session_id = context.origin_session_id()?;
        self.resolve_bridge_session(&session_id.to_string()).await
    }

    /// The person the member a schedule tool call's turn belongs to is
    /// private to.
    async fn caller_private_owner(
        &self,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Option<String> {
        let (mob_id, member) = self.calling_member(context).await?;
        self.member_private_owner(Some(&mob_id), &member).await
    }

    /// The person the member `target` names is private to: the member a
    /// member target or an identity target names (an identity target that
    /// names no mob names the default mob's member, where the default mob
    /// is known), the source of a fork helper, or the member a session
    /// target's session is (`session`, read once by
    /// [`Self::session_target_member`] for a session target): the member a
    /// loaded mob's roster holds the session for, else the member the
    /// session's stored record names, whose owner is read as a member
    /// target's is, from its roster and else from the record
    /// ([`Self::member_private_owner`]). So a schedule aimed at the session
    /// of a member private to a person stays that person's while the
    /// member's mob is not loaded. A target that names no member names no
    /// owner.
    async fn target_private_owner(
        &self,
        target: &TargetBinding,
        session: Option<&SessionMember>,
    ) -> Option<String> {
        match target {
            TargetBinding::Session(_) => match session {
                Some(
                    SessionMember::Seated(mob_id, member) | SessionMember::Stored(mob_id, member),
                ) => self.member_private_owner(Some(mob_id), member).await,
                Some(SessionMember::NoMember | SessionMember::Unreadable) | None => None,
            },
            TargetBinding::Identity(binding) => {
                match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(member) => {
                        self.member_private_owner(Some(&member.mob_id), &member.member)
                            .await
                    }
                    // A target that names no mob is delivered to the default
                    // mob's member: where the default mob is known, its
                    // owner is read from that mob's member alone.
                    None => {
                        let default_mob = self.default_mob();
                        self.member_private_owner(
                            default_mob
                                .as_ref()
                                .map(|default_mob| default_mob.mob_id().as_str()),
                            binding.identity(),
                        )
                        .await
                    }
                }
            }
            TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => self.member_private_owner(Some(mob_id), member_id).await,
                MobTargetBinding::ForkHelper {
                    mob_id,
                    source_member_id,
                    ..
                } => {
                    self.member_private_owner(Some(mob_id), source_member_id)
                        .await
                }
                MobTargetBinding::SpawnHelper { .. } | MobTargetBinding::Flow { .. } => None,
            },
            TargetBinding::HostRunnable(_) => None,
        }
    }

    /// Whether `target` names exactly member `member` of mob `mob_id`: a
    /// member target of it, an identity target naming it, or a session
    /// target naming its session. A helper, a flow, a host runnable and a
    /// session no member holds name no member.
    async fn target_names_member(
        &self,
        target: &TargetBinding,
        mob_id: &str,
        member: &str,
    ) -> bool {
        match target {
            TargetBinding::Mob(binding) => matches!(
                binding.as_ref(),
                MobTargetBinding::Member { mob_id: named_mob, member_id, .. }
                    if named_mob == mob_id && member_id == member
            ),
            TargetBinding::Identity(binding) => {
                match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(named) => named.mob_id == mob_id && named.member == member,
                    // A target that names no mob is delivered by the launch
                    // itself: it names the default mob's member. A registry
                    // that adopted no mob does not know the default mob: it
                    // serves a host of one mob, whose member the name is.
                    None => {
                        binding.identity() == member
                            && self.default_mob().is_none_or(|default_mob| {
                                default_mob.is(&meerkat_mob::MobId::from(mob_id))
                            })
                    }
                }
            }
            TargetBinding::Session(session) => match session_target_session(session) {
                Some(session_id) => {
                    self.resolve_bridge_session(&session_id).await
                        == Some((mob_id.to_string(), member.to_string()))
                }
                None => false,
            },
            TargetBinding::HostRunnable(_) => false,
        }
    }

    /// Resolve a bridge session against the adopted mob state, holding the
    /// state only for this call's roster walk.
    async fn resolve_mob_session(&self, session_id: &str) -> MobSessionResolution {
        let adopted = match self.state.read().as_deref() {
            Ok(AdoptedMobState::Adopted(state)) => Some(state.upgrade()),
            Ok(AdoptedMobState::Unset) => None,
            // A writer panicked while it adopted a mob state, so which state
            // it adopted is unknown: refuse as for a stopped host rather
            // than let a rewrite candidate through unrewritten.
            Err(_) => return MobSessionResolution::Stopped,
        };
        let state = match adopted {
            None => return MobSessionResolution::Resolved(None),
            Some(None) => return MobSessionResolution::Stopped,
            Some(Some(state)) => state,
        };
        MobSessionResolution::Resolved(bridge_session_member(&state, session_id).await)
    }

    /// Whose the session `session_id` is, for the judge of what an agent's
    /// schedule tools show. It tells mobs that cannot be read, and a mob
    /// whose roster was not read, from a session no member holds, which
    /// [`Self::resolve_bridge_session`] answers alike: the judge shows a
    /// host's own session every schedule, and must not take a member for
    /// one because its mob could not be read or was not read. The mob
    /// state's inventory is read after the rosters, so a mob whose roster
    /// was read counts as read whatever the state lists it as since. It
    /// loads no mob and waits for none.
    async fn audience_session(&self, session_id: &str) -> AudienceSession {
        let adopted = match self.state.read().as_deref() {
            Ok(AdoptedMobState::Adopted(state)) => state.upgrade(),
            Ok(AdoptedMobState::Unset) => return AudienceSession::NoMember,
            Err(_) => return AudienceSession::Unreadable,
        };
        let Some(state) = adopted else {
            return AudienceSession::Unreadable;
        };
        let Ok(parsed_session_id) = meerkat::SessionId::parse(session_id) else {
            return AudienceSession::NoMember;
        };
        let Ok(handles) = state.mob_handles_snapshot().await else {
            return AudienceSession::Unreadable;
        };
        let (holder, read) =
            session_among_rosters(roster_reads(&handles, &parsed_session_id).await);
        if let Some((mob_id, _)) = holder {
            return AudienceSession::Member(mob_id);
        }
        let Ok(inventory) = state.mob_inventory().await else {
            return AudienceSession::Unreadable;
        };
        let managed = inventory
            .managed
            .iter()
            .map(|(mob_id, observed)| (mob_id.clone(), observed.phase))
            .collect::<Vec<_>>();
        let without_actor = inventory
            .dormant
            .iter()
            .chain(inventory.held.iter().map(|(mob_id, _)| mob_id))
            .chain(
                inventory
                    .quarantined
                    .iter()
                    .map(|quarantined| &quarantined.mob_id),
            )
            .cloned()
            .collect::<Vec<_>>();
        session_in_no_roster(&managed, &without_actor, &read)
    }

    /// The launch's judgement of a schedule create or update the turn of the
    /// session `writer_session` makes, for a schedule aimed at `target`
    /// ([`meerkat::ScheduleWriteJudge`]): accepted where the member holding
    /// that session could message the member the target names, by the
    /// wiring of the mobs the launch holds
    /// ([`MobMcpState::member_can_message`]), and for a schedule a member
    /// aims at itself.
    ///
    /// The member a target names is read as the private rule reads it
    /// ([`Self::target_private_owner`]): the member of a member target, the
    /// source of a fork helper, the member an identity target names (an
    /// identity that is no `mob_member:` form names an agent of the
    /// launch's own mob), and the member holding a session target's
    /// session. A session target naming another session no member holds is
    /// out of reach. A target that has the host act in a mob (a helper to
    /// spawn, a flow) is accepted for the writer's own mob and for a mob
    /// its session created ([`MobMcpState::member_may_schedule_in_mob`]). A
    /// turn of a session no member holds is not a member's write: the
    /// answer is that the writer is no member, whatever the target. A
    /// writer found in no roster is such a session only when every mob was
    /// read: while a managed mob's handle is withheld (the mob is asked
    /// whether it is idle) a member of it can make the turn, and the answer
    /// is unavailable, never that the writer is no member. A member's
    /// target that names neither a member nor a mob is not judged here.
    /// Member names are compared as roster ids, whichever form the target
    /// wrote.
    ///
    /// A launch that adopted no mob state holds no member. A mob state that
    /// is gone, or that cannot be read now, answers unavailable: never "in
    /// reach".
    async fn judge_schedule_write(
        &self,
        writer_session: &meerkat_core::types::SessionId,
        target: &TargetBinding,
    ) -> meerkat::ScheduleWriteVerdict {
        use meerkat::ScheduleWriteVerdict::{Accepted, NotAMember, OutOfReach, Unavailable};
        let state = match self.state.read().as_deref() {
            Ok(AdoptedMobState::Adopted(state)) => state.upgrade(),
            Ok(AdoptedMobState::Unset) => return NotAMember,
            Err(_) => None,
        };
        let Some(state) = state else {
            return Unavailable;
        };
        let Ok(handles) = state.mob_handles_snapshot().await else {
            return Unavailable;
        };
        let Some((writer_mob, writer)) = session_holder(&handles, writer_session).await else {
            // Found in no roster. That is a session no member holds only
            // when every mob was read: while a managed mob's handle is
            // withheld a member of that mob can make this turn, and its
            // write is not a host's own.
            return match self.audience_session(&writer_session.to_string()).await {
                AudienceSession::NoMember
                | AudienceSession::NotPlaced {
                    handle_withheld: false,
                } => NotAMember,
                AudienceSession::Member(_)
                | AudienceSession::NotPlaced {
                    handle_withheld: true,
                }
                | AudienceSession::Unreadable => Unavailable,
            };
        };
        let (target_mob, named) = match target {
            TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => (mob_id.clone(), member_id.clone()),
                MobTargetBinding::ForkHelper {
                    mob_id,
                    source_member_id,
                    ..
                } => (mob_id.clone(), source_member_id.clone()),
                MobTargetBinding::SpawnHelper { mob_id, .. }
                | MobTargetBinding::Flow { mob_id, .. } => {
                    return if state
                        .member_may_schedule_in_mob(
                            &meerkat_mob::MobId::from(writer_mob.as_str()),
                            writer_session,
                            &meerkat_mob::MobId::from(mob_id.as_str()),
                        )
                        .await
                    {
                        Accepted
                    } else {
                        OutOfReach
                    };
                }
            },
            TargetBinding::Identity(binding) => {
                match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(named) => (named.mob_id, named.member),
                    None => match self.mob.read().ok().and_then(|guard| guard.clone()) {
                        Some(mob) => (mob.mob_id().to_string(), binding.identity().to_string()),
                        None => return OutOfReach,
                    },
                }
            }
            TargetBinding::Session(session) => {
                let Some(session_id) = session_target_session(session) else {
                    return Accepted;
                };
                if session_id == writer_session.to_string() {
                    return Accepted;
                }
                let Ok(session_id) = meerkat::SessionId::parse(&session_id) else {
                    return OutOfReach;
                };
                match session_holder(&handles, &session_id).await {
                    Some(holder) => holder,
                    None => return OutOfReach,
                }
            }
            TargetBinding::HostRunnable(_) => return Accepted,
        };
        let roster_id = |member: &str| {
            crate::member_comms_id::mob_member_id(&crate::member_comms_id::runtime_alias_str(
                member,
            ))
        };
        let (writer, named) = (roster_id(&writer), roster_id(&named));
        if writer_mob == target_mob && writer == named {
            return Accepted;
        }
        match state
            .member_can_message(
                &meerkat_mob::MobId::from(writer_mob.as_str()),
                &writer,
                &meerkat_mob::MobId::from(target_mob.as_str()),
                &named,
            )
            .await
        {
            Ok(true) => Accepted,
            Ok(false) => OutOfReach,
            Err(_) => Unavailable,
        }
    }
}

/// What one mob's roster says of a session: the member of the mob that
/// holds it, that no member of the mob does, or that the roster could not
/// be read.
#[derive(Debug)]
enum RosterRead {
    Holder(String),
    NoHolder,
    Unreadable,
}

/// What the roster of `handle`'s mob says of the session `session`, read
/// through the handle's fallible roster read
/// ([`MobHandle::roster_snapshot`]): a read that fails is told apart from a
/// roster that holds no such member.
async fn roster_read(handle: &MobHandle, session: &meerkat_core::types::SessionId) -> RosterRead {
    match handle.roster_snapshot().await {
        Ok(roster) => match roster.find_by_bridge_session_id(session) {
            Some(entry) => RosterRead::Holder(entry.agent_identity.to_string()),
            None => RosterRead::NoHolder,
        },
        Err(_) => RosterRead::Unreadable,
    }
}

/// The roster reads of the mobs `handles` for the session `session`, in
/// the handles' order, up to and with the first roster that holds it.
async fn roster_reads(
    handles: &[(meerkat_mob::MobId, MobHandle)],
    session: &meerkat_core::types::SessionId,
) -> Vec<(meerkat_mob::MobId, RosterRead)> {
    let mut reads = Vec::with_capacity(handles.len());
    for (mob_id, handle) in handles {
        let read = roster_read(handle, session).await;
        let holds = matches!(read, RosterRead::Holder(_));
        reads.push((mob_id.clone(), read));
        if holds {
            break;
        }
    }
    reads
}

/// The member (mob id and roster member id) that holds a session among the
/// mobs' roster reads `reads`, taken in their order, and the mobs before it
/// whose roster counts as read. A mob whose roster could not be read is
/// not counted as read: a member of it may hold the session, so the
/// placing step that follows answers a session found in no roster as not
/// placed, a handle withheld ([`session_in_no_roster`]).
fn session_among_rosters(
    reads: Vec<(meerkat_mob::MobId, RosterRead)>,
) -> (Option<(String, String)>, Vec<meerkat_mob::MobId>) {
    let mut read = Vec::with_capacity(reads.len());
    for (mob_id, roster) in reads {
        match roster {
            RosterRead::Holder(member) => return (Some((mob_id.to_string(), member)), read),
            RosterRead::NoHolder => read.push(mob_id),
            RosterRead::Unreadable => {}
        }
    }
    (None, read)
}

/// The member (mob id and roster member id) holding the session `session`
/// among the mobs `handles`, if a member holds it.
async fn session_holder(
    handles: &[(meerkat_mob::MobId, MobHandle)],
    session: &meerkat_core::types::SessionId,
) -> Option<(String, String)> {
    session_among_rosters(roster_reads(handles, session).await).0
}

/// A launch's judge of its agents' schedule writes
/// ([`meerkat::ScheduleWriteJudge`]) over the mobs its registry adopted
/// ([`ScheduleMobTargetRegistry::judge_schedule_write`]). The registry holds
/// the mob state weakly, so the schedule service that keeps this judge
/// keeps no stopped host's mob state alive.
struct MemberReachScheduleJudge {
    registry: ScheduleMobTargetRegistry,
}

#[async_trait]
impl meerkat::ScheduleWriteJudge for MemberReachScheduleJudge {
    async fn judge_schedule_write(
        &self,
        writer_session: &meerkat_core::types::SessionId,
        target: &TargetBinding,
    ) -> meerkat::ScheduleWriteVerdict {
        self.registry
            .judge_schedule_write(writer_session, target)
            .await
    }
}

/// Whose a session is that no roster of the mobs in `read` holds, by what
/// the mob state lists: `managed` are the mobs it manages with the phase
/// each last published, `without_actor` the mobs it knows that have no
/// actor (not loaded, held before activation, quarantined). A managed mob
/// that was not read had its handle withheld. One whose destroy was
/// admitted hands out no handle either and is no mob to place a session
/// in: it counts as neither.
fn session_in_no_roster(
    managed: &[(meerkat_mob::MobId, meerkat_mob::MobState)],
    without_actor: &[meerkat_mob::MobId],
    read: &[meerkat_mob::MobId],
) -> AudienceSession {
    let handle_withheld = managed.iter().any(|(mob_id, phase)| {
        !matches!(phase, meerkat_mob::MobState::Destroyed) && !read.contains(mob_id)
    });
    let not_read = handle_withheld || without_actor.iter().any(|mob_id| !read.contains(mob_id));
    if not_read {
        AudienceSession::NotPlaced { handle_withheld }
    } else {
        AudienceSession::NoMember
    }
}

/// The schedules of a launch, as the family of changes of its long-term
/// agents has them follow an agent
/// ([`crate::identity_creation::AgentSchedules`]): the schedules that
/// target the agent (a member target of it, an identity target naming it,
/// a session target naming its session, or a Console caller's schedule
/// for it) are paused for their target by its archive, resumed by its
/// unarchive when they are paused for their target, and ended by its
/// removal. Whose pause a pause is, the schedule's own lifecycle records;
/// nothing is kept here.
///
/// This is the one sender of the schedule lifecycle's two target inputs
/// (`ScheduleService::pause_for_target`, `resume_for_target`) in a launch:
/// a schedule holds one mark for its target, so a second sender for the
/// same target would end the first one's pause with its own resume.
///
/// A removed agent's entry records no session any more, so a schedule that
/// names only the session of a removed agent is not found by its removal:
/// its fires end as a missing target until somebody deletes it.
#[derive(Clone)]
pub struct MobAgentSchedules {
    service: ScheduleService,
    targets: ScheduleMobTargetRegistry,
}

/// The agent a follow is asked for: the agent `agent`, with the member id
/// `member`, of the mob `mob_id`, on a host whose default mob is
/// `default_mob` once the follow's registry adopted the launch's runtime.
#[derive(Clone, Copy)]
struct AgentOfMob<'a> {
    default_mob: Option<&'a crate::member_key::DefaultMob>,
    mob_id: &'a str,
    agent: &'a str,
    member: &'a str,
}

impl MobAgentSchedules {
    /// The schedules of `service`, whose targets `targets` resolves to the
    /// members of the launch's mob.
    #[must_use]
    pub fn new(service: ScheduleService, targets: ScheduleMobTargetRegistry) -> Self {
        Self { service, targets }
    }

    /// The schedules that target the agent `agent` of the mob `mob_id`
    /// and are not deleted, in the service's order. A read of Core's entry
    /// of the agent that fails is an error: the agent's session schedules
    /// would be left out without a word.
    async fn targeting(
        &self,
        mob_id: &str,
        agent: &str,
    ) -> Result<Vec<Schedule>, meerkat::ScheduleDomainError> {
        let Some(member) = crate::identity_creation::core_member_name(agent) else {
            return Ok(Vec::new());
        };
        let sessions = self
            .targets
            .entry_sessions(mob_id, member.as_str())
            .map_err(|error| {
                meerkat::ScheduleDomainError::Internal(format!(
                    "reading Core's entry of the agent: {error}"
                ))
            })?;
        let default_mob = self.targets.default_mob();
        let followed = AgentOfMob {
            default_mob: default_mob.as_ref(),
            mob_id,
            agent,
            member: member.as_str(),
        };
        let mut targeting = Vec::new();
        for schedule in self.service.list().await? {
            if self
                .names_agent(&schedule.target, &followed, &sessions)
                .await
            {
                targeting.push(schedule);
            }
        }
        Ok(targeting)
    }

    /// Whether `target` names the agent `followed`, in any form a schedule
    /// names an agent: a member target of it; an identity target naming it,
    /// by its member id or by its name; a session target naming a session
    /// of it (the session a live member of it holds, or one of `sessions`,
    /// which Core's entry records for it); or a Console caller's schedule
    /// for it, which is for one mob's agent: the agent of the same name in
    /// another mob is another agent. A Console caller's send and an
    /// identity target that name no mob are for the default mob's agent. A
    /// follow whose registry adopted no mob does not know the default mob:
    /// it serves a host of one mob, and matches such a target by the
    /// agent's name.
    async fn names_agent(
        &self,
        target: &TargetBinding,
        followed: &AgentOfMob<'_>,
        sessions: &[String],
    ) -> bool {
        let AgentOfMob {
            default_mob,
            mob_id,
            agent,
            member,
        } = *followed;
        if let Some(send) = crate::console_schedules::ConsoleScheduledSend::of_target(target) {
            let followed_mob = meerkat_mob::MobId::from(mob_id);
            return match default_mob {
                Some(default_mob) => send.is_for(default_mob, &followed_mob, agent),
                None => send.is_for_where_the_default_mob_is_not_known(&followed_mob, agent),
            };
        }
        if let TargetBinding::Session(session) = target
            && let Some(session_id) = session_target_session(session)
            && sessions.contains(&session_id)
        {
            return true;
        }
        self.targets
            .target_names_member(target, mob_id, member)
            .await
            || (member != agent
                && self
                    .targets
                    .target_names_member(target, mob_id, agent)
                    .await)
    }

    /// Whether `schedule` stands as `effect` leaves an agent's schedule:
    /// paused for its target after an archive, active after an unarchive,
    /// deleted after a removal.
    fn stands(effect: crate::identity_creation::ScheduleEffect, schedule: &Schedule) -> bool {
        use crate::identity_creation::ScheduleEffect;
        match effect {
            ScheduleEffect::Paused => schedule.paused_for_target(),
            ScheduleEffect::Resumed => schedule.phase == SchedulePhase::Active,
            ScheduleEffect::Ended => schedule.phase == SchedulePhase::Deleted,
        }
    }

    fn named(schedule: &Schedule) -> crate::identity_creation::ScheduleRef {
        crate::identity_creation::ScheduleRef::new(
            schedule.schedule_id.to_string(),
            schedule.config.name.clone(),
        )
    }

    /// End every schedule that names the mob `mob_id`, for a mob that is
    /// about to be created under that id, and name the schedules ended.
    ///
    /// A schedule names a mob by its id and a member by its name, and
    /// nothing in it says which mob of that id it was made for, nor who
    /// wrote it. So a create under an id first ends each schedule that
    /// names the id (`names_mob`): a member, flow or helper target of the
    /// mob, an identity target that names a member of it, and the runner of
    /// one of its announcement sources. Each is deleted, as a removed
    /// agent's schedules are
    /// ([`crate::identity_creation::AgentSchedules::follow`]), and named in
    /// the host's log by its id, never by what it sends.
    ///
    /// A schedule can also name a session, and a fire follows a session
    /// that is gone to the member its stored record names: a mob's id and a
    /// member's name. So a schedule that names a session whose stored record
    /// names a member of the mob names the id too, and is ended
    /// (`names_a_session_of`). A schedule that names any other
    /// session stays. A Console caller's schedule is for an agent of the
    /// mob its send names: one for an agent of the mob is ended, one for an
    /// agent of another mob stays.
    ///
    /// The launch's own mob is not created again and its schedules are
    /// never released: asked for it, this ends nothing. A schedule that
    /// cannot be listed or ended is an error, and so is a named session
    /// whose stored record cannot be read. On an error the caller refuses
    /// the create; asked again, the release ends what is left.
    pub async fn release_mob(
        &self,
        mob_id: &meerkat_mob::MobId,
    ) -> Result<Vec<crate::identity_creation::ScheduleRef>, meerkat::ScheduleDomainError> {
        if self.targets.is_own_mob(mob_id) {
            return Ok(Vec::new());
        }
        let default_mob = self.targets.default_mob();
        let mut released = Vec::new();
        for schedule in self.service.list().await? {
            if !names_mob(&schedule, default_mob.as_ref(), mob_id)
                && !self.names_a_session_of(&schedule, mob_id).await?
            {
                continue;
            }
            let ended = self.service.selected_by_target(&schedule).delete().await?;
            if ended.phase != SchedulePhase::Deleted {
                return Err(meerkat::ScheduleDomainError::Internal(format!(
                    "schedule {} names mob '{mob_id}' and was not ended",
                    schedule.schedule_id
                )));
            }
            tracing::warn!(
                mob_id = %mob_id,
                schedule_id = %schedule.schedule_id,
                "a schedule that named a mob's id is ended before a mob is created under the id"
            );
            released.push(Self::named(&ended));
        }
        Ok(released)
    }

    /// Whether `schedule` names a session whose stored record names a member
    /// of the mob `mob_id`: the one form in which a schedule names a mob
    /// that the schedule itself does not spell ([`names_mob`] reads the
    /// others). Only the target form that follows a session that is gone is
    /// read. A stored record that cannot be read is an error.
    async fn names_a_session_of(
        &self,
        schedule: &Schedule,
        mob_id: &meerkat_mob::MobId,
    ) -> Result<bool, meerkat::ScheduleDomainError> {
        let TargetBinding::Session(session) = &schedule.target else {
            return Ok(false);
        };
        let SessionTargetBinding::ResumableSession { session_id, .. } = session.as_ref() else {
            return Ok(false);
        };
        let named = self
            .targets
            .stored_session_member(session_id)
            .await
            .map_err(|error| {
                meerkat::ScheduleDomainError::Internal(format!(
                    "schedule {} names a session whose stored record was not read: {error}",
                    schedule.schedule_id
                ))
            })?;
        Ok(named.is_some_and(|member| member.mob_id == mob_id.as_str()))
    }
}

/// Whether `schedule` names the mob `mob_id`, in any form a schedule names
/// a mob: a member, flow or helper target of it; an identity target that
/// names a member of it; or the runner of one of its announcement sources.
/// A session target spells no mob (what its stored record names is read by
/// [`MobAgentSchedules::names_a_session_of`]), and neither does an identity
/// target that gives a name alone. A Console caller's schedule names the
/// mob its send is for, on a host whose default mob is `default_mob`: a
/// send that names no mob is for the default mob. While the default mob is
/// not known, which mob a send is for is not known, and it names none.
fn names_mob(
    schedule: &Schedule,
    default_mob: Option<&crate::member_key::DefaultMob>,
    mob_id: &meerkat_mob::MobId,
) -> bool {
    let target = &schedule.target;
    if let Some(send) = crate::console_schedules::ConsoleScheduledSend::of_target(target) {
        return default_mob.is_some_and(|default_mob| send.mob(default_mob) == *mob_id);
    }
    match target {
        TargetBinding::Mob(binding) => match binding.as_ref() {
            MobTargetBinding::Member { mob_id: named, .. }
            | MobTargetBinding::Flow { mob_id: named, .. }
            | MobTargetBinding::SpawnHelper { mob_id: named, .. }
            | MobTargetBinding::ForkHelper { mob_id: named, .. } => named == mob_id.as_str(),
        },
        TargetBinding::Identity(binding) => parse_mob_member_schedule_identity(binding.identity())
            .is_some_and(|member| member.mob_id == mob_id.as_str()),
        TargetBinding::HostRunnable(_) => {
            schedule.config.labels.contains_key(SOURCE_RUNNER_LABEL)
                && host_runnable_target(target).is_some_and(|(_, params)| {
                    params.get("mob_id").and_then(Value::as_str) == Some(mob_id.as_str())
                })
        }
        TargetBinding::Session(_) => false,
    }
}

/// Whether `schedule` is one the host keeps for a work item wait: the
/// wait's timer or the carrier of its wakes, a schedule on one of the wait
/// host's two runnables. Only the host writes a schedule on either (an
/// agent's schedule tools refuse a create and an update that name one).
fn is_work_wait_host_schedule(schedule: &Schedule) -> bool {
    matches!(
        &schedule.target,
        TargetBinding::HostRunnable(binding)
            if matches!(
                binding.runnable.as_str(),
                meerkat::surface::WORKGRAPH_WAIT_RUNNABLE
                    | meerkat::surface::WORKGRAPH_WAIT_CARRIER_RUNNABLE
            )
    )
}

/// The mob `schedule` names by its id, when its target is not a Console
/// caller's send: the mob of a member, flow or helper target, the mob of the
/// member an identity target names, or the mob of the announcement source a
/// source runner runs. A session target, an identity target that gives a
/// name alone and any other host runnable name no mob.
fn target_mob(schedule: &Schedule) -> Option<String> {
    let target = &schedule.target;
    match target {
        TargetBinding::Mob(binding) => match binding.as_ref() {
            MobTargetBinding::Member { mob_id, .. }
            | MobTargetBinding::Flow { mob_id, .. }
            | MobTargetBinding::SpawnHelper { mob_id, .. }
            | MobTargetBinding::ForkHelper { mob_id, .. } => Some(mob_id.clone()),
        },
        TargetBinding::Identity(binding) => {
            parse_mob_member_schedule_identity(binding.identity()).map(|member| member.mob_id)
        }
        TargetBinding::HostRunnable(_) => {
            if !schedule.config.labels.contains_key(SOURCE_RUNNER_LABEL) {
                return None;
            }
            let (_, params) = host_runnable_target(target)?;
            params
                .get("mob_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        }
        TargetBinding::Session(_) => None,
    }
}

/// The launch's schedules as the release a create asks before its mob
/// exists ([`MobAgentSchedules::release_mob`]): the answer is how many
/// schedules ended, and an error's text is for the host's log.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl crate::mob_schedules_release::MobSchedulesRelease for MobAgentSchedules {
    async fn release_mob(&self, mob_id: &meerkat_mob::MobId) -> Result<usize, String> {
        MobAgentSchedules::release_mob(self, mob_id)
            .await
            .map(|released| released.len())
            .map_err(|error| error.to_string())
    }
}

#[async_trait]
impl crate::identity_creation::AgentSchedules for MobAgentSchedules {
    async fn follow(
        &self,
        mob_id: &str,
        agent: &str,
        effect: crate::identity_creation::ScheduleEffect,
    ) -> crate::identity_creation::SchedulesFollowed {
        use crate::identity_creation::{ScheduleEffect, SchedulesFollowed};
        let targeting = match self.targeting(mob_id, agent).await {
            Ok(targeting) => targeting,
            Err(error) => {
                tracing::warn!(
                    %error,
                    agent,
                    "the schedules that target an agent could not be listed: they do not follow \
                     its change until the same request is asked again"
                );
                return SchedulesFollowed::new(effect, Vec::new(), true);
            }
        };
        let mut followed = Vec::new();
        let mut incomplete = false;
        for schedule in &targeting {
            let id = &schedule.schedule_id;
            // The schedule lifecycle decides what to do on each attempt.
            // If it moved to another target in the meantime, the next
            // follow must select again. Report the name as committed.
            let after = match effect {
                ScheduleEffect::Paused => self
                    .service
                    .selected_by_target(schedule)
                    .pause_for_target()
                    .await
                    .map(|(paused, _)| paused),
                ScheduleEffect::Resumed => self
                    .service
                    .selected_by_target(schedule)
                    .resume_for_target()
                    .await
                    .map(|(resumed, _)| resumed),
                ScheduleEffect::Ended => self.service.selected_by_target(schedule).delete().await,
            };
            match after {
                Ok(after) if Self::stands(effect, &after) => followed.push(Self::named(&after)),
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        %error,
                        agent,
                        schedule_id = %id,
                        "a schedule that targets an agent did not follow its change: it does \
                         when the same request is asked again"
                    );
                    incomplete = true;
                }
            }
        }
        SchedulesFollowed::new(effect, followed, incomplete)
    }

    async fn planned(
        &self,
        mob_id: &str,
        agent: &str,
        effect: crate::identity_creation::ScheduleEffect,
    ) -> crate::identity_creation::SchedulesFollowed {
        use crate::identity_creation::{ScheduleEffect, SchedulesFollowed};
        match self.targeting(mob_id, agent).await {
            Ok(targeting) => SchedulesFollowed::new(
                effect,
                targeting
                    .iter()
                    // What the follow would answer: an archive and an
                    // unarchive move a schedule that is active or paused for
                    // its target and leave a pause somebody asked for by
                    // name; a removal ends every one.
                    .filter(|schedule| match effect {
                        ScheduleEffect::Paused | ScheduleEffect::Resumed => {
                            schedule.phase == SchedulePhase::Active || schedule.paused_for_target()
                        }
                        ScheduleEffect::Ended => true,
                    })
                    .map(Self::named)
                    .collect(),
                false,
            ),
            Err(error) => {
                tracing::warn!(
                    %error,
                    agent,
                    "the schedules that target an agent could not be listed for a plan"
                );
                SchedulesFollowed::new(effect, Vec::new(), true)
            }
        }
    }
}

/// The schedules of a launch, as they follow the end of a member private to
/// a person ([`crate::private_owners::PrivateMemberEndFollower`]): every
/// schedule that targets the ended member is deleted, by the schedule's own
/// lifecycle. A schedule aimed at such a member is that member's: it ends
/// with it.
///
/// A schedule targets the member when it names it in any form a schedule
/// names a member ([`Self::targets`]), whoever made it: the member itself,
/// its person on the Console (a deferred send), or a host. A schedule made
/// for a later member of the name is not the ended member's and is left as
/// it is ([`Self::is_the_ended_members`]); so is a schedule of a member
/// private to no one.
///
/// A schedule that cannot be deleted leaves the end owed
/// ([`crate::private_owners::EndFollowed::Owed`]): the record hands the end
/// over again until every such schedule is deleted. Until then a fire of
/// the schedule is not delivered to a later member of the name
/// ([`EndedHolderFires`]).
///
/// A member is one mob's: a schedule for the member of the same name in
/// another mob is not the ended member's. A Console caller's deferred send
/// and an identity target that name no mob are for an agent of the launch's
/// default mob ([`crate::member_key::DefaultMob`]), which the follower is
/// told when it is made.
#[derive(Clone)]
pub(crate) struct EndedPrivateMemberSchedules {
    schedules: Arc<dyn EndedMemberSchedules>,
    default_mob: crate::member_key::DefaultMob,
    /// The launch's record of who held each member's name and when
    /// ([`Self::reading`]), held weakly: the record holds this follower.
    /// `None` for a follower that reads no record.
    owners: Option<crate::private_owners::WeakPrivateOwners>,
    /// A read-only handle of the launch's own mob
    /// ([`Self::reading_the_roster_of`]): where the follower reads the
    /// member that mob's roster holds under a name now. It owns nothing of
    /// the mob. `None` for a follower that reads no roster.
    launch_mob: Option<meerkat_mob::MobReadHandle>,
}

/// The two calls [`EndedPrivateMemberSchedules`] makes on a launch's
/// schedules.
#[async_trait]
pub(crate) trait EndedMemberSchedules: Send + Sync {
    /// The schedules that are not deleted, and the schedule id of each
    /// stored schedule row that could not be read (each is left out; a row
    /// whose id cannot be read either is named `unknown`).
    async fn listed(&self) -> Result<(Vec<Schedule>, Vec<String>), meerkat::ScheduleDomainError>;

    /// Delete one schedule, through its own lifecycle.
    async fn delete(&self, observed: &Schedule) -> Result<(), meerkat::ScheduleDomainError>;
}

#[async_trait]
impl EndedMemberSchedules for ScheduleService {
    async fn listed(&self) -> Result<(Vec<Schedule>, Vec<String>), meerkat::ScheduleDomainError> {
        let (schedules, unreadable) = self.list_with_row_faults().await?;
        let unreadable = unreadable
            .into_iter()
            .map(|fault| fault.schedule_id.unwrap_or_else(|| "unknown".to_owned()))
            .collect();
        Ok((schedules, unreadable))
    }

    async fn delete(&self, observed: &Schedule) -> Result<(), meerkat::ScheduleDomainError> {
        self.as_observed(observed).delete().await.map(|_| ())
    }
}

impl EndedPrivateMemberSchedules {
    /// How often the deletes of one ended member are tried.
    const ATTEMPTS: u32 = 3;

    /// The follower over the schedules of `service`, in a launch whose
    /// default mob is `default_mob`.
    pub(crate) fn new(
        service: ScheduleService,
        default_mob: crate::member_key::DefaultMob,
    ) -> Self {
        Self::over(Arc::new(service), default_mob)
    }

    /// The follower over `schedules`, in a launch whose default mob is
    /// `default_mob`.
    pub(crate) fn over(
        schedules: Arc<dyn EndedMemberSchedules>,
        default_mob: crate::member_key::DefaultMob,
    ) -> Self {
        Self {
            schedules,
            default_mob,
            owners: None,
            launch_mob: None,
        }
    }

    /// This follower, reading from `owners`, the launch's record, who held
    /// a member's name when a schedule was made
    /// ([`Self::is_the_ended_members`]).
    pub(crate) fn reading(mut self, owners: &crate::private_owners::PrivateOwners) -> Self {
        self.owners = Some(owners.downgrade());
        self
    }

    /// This follower, reading through `launch_mob`, a read-only handle of
    /// the launch's own mob, the member that mob's roster holds under a
    /// name now ([`Self::record_behind_the_roster`]).
    pub(crate) fn reading_the_roster_of(mut self, launch_mob: meerkat_mob::MobReadHandle) -> Self {
        self.launch_mob = Some(launch_mob);
        self
    }

    /// Whether the record has not read the journal of the ended member's
    /// mob up to the member the mob's roster holds under its name now
    /// ([`crate::private_owners::PrivateOwners::has_not_read_up_to`]): what
    /// the record says of who held the name at a later moment is then of an
    /// earlier time, and a schedule created after the retirement began may
    /// be that later member's. `false` for a follower that reads no roster
    /// or no record, and where the roster holds no member under the name.
    /// A roster that cannot be read answers `true`: the record is not taken
    /// to be current. So does a mob that does not say within
    /// [`HOLDER_READ_WAIT`] which member holds the name: it is not waited
    /// for longer.
    ///
    /// The roster is read where it is loaded and nothing is loaded for it:
    /// the launch's own mob through the handle the follower was given, and
    /// a mob the host serves beside it through the record's own mob set. A
    /// mob that is not loaded holds no member a fire could reach now.
    async fn record_behind_the_roster(
        &self,
        ended: &crate::private_owners::EndedPrivateMember,
    ) -> bool {
        let (Some(launch_mob), Some(owners)) = (
            self.launch_mob.as_ref(),
            self.owners
                .as_ref()
                .and_then(crate::private_owners::WeakPrivateOwners::upgrade),
        ) else {
            return false;
        };
        let roster_id = crate::member_comms_id::roster_member_id_for_supplied_id(&ended.member);
        let behind = async {
            let held = if launch_mob.mob_id().as_str() == ended.mob_id {
                launch_mob.get_member(&roster_id).await
            } else {
                match owners.loaded_mob(&ended.mob_id).await {
                    Ok(Some(handle)) => handle.get_member(&roster_id).await,
                    Ok(None) => return false,
                    Err(_) => return true,
                }
            };
            match held {
                Ok(Some(entry)) => {
                    owners.has_not_read_up_to(&ended.mob_id, &ended.member, entry.generation)
                }
                Ok(None) => false,
                Err(_) => true,
            }
        };
        tokio::time::timeout(HOLDER_READ_WAIT, behind)
            .await
            .unwrap_or(true)
    }

    /// Whether `schedule`, which names the ended member `ended` in the form
    /// `names_it_as` ([`Self::targets`]), is that member's and not a later
    /// member's of the name.
    ///
    /// A schedule that names the session the member held is the member's:
    /// no other member holds that session. A schedule created before the
    /// member's retirement began is the member's. A schedule created after
    /// that is the member's too when the record says that the member still
    /// held the name when the schedule was created
    /// ([`crate::private_owners::PrivateOwners::ends_with_a_private_member`]):
    /// a member holds its name until its retirement ends, and the turn it
    /// was running can still make a schedule meanwhile. A schedule created
    /// once another member was seated under the name is that member's.
    /// Where no record says who held the name then, a schedule created
    /// after the retirement began is left as it is; so it is where the
    /// record has not read the journal up to the member the roster holds
    /// under the name now (`record_behind`,
    /// [`Self::record_behind_the_roster`]): that member may have made it,
    /// and its fire is read anew ([`EndedHolderFires`]).
    fn is_the_ended_members(
        &self,
        schedule: &Schedule,
        names_it_as: &str,
        ended: &crate::private_owners::EndedPrivateMember,
        record_behind: bool,
    ) -> bool {
        if names_it_as == "session" || schedule.config.created_at_utc <= ended.ended_at {
            return true;
        }
        if record_behind {
            return false;
        }
        let Some(owners) = self
            .owners
            .as_ref()
            .and_then(crate::private_owners::WeakPrivateOwners::upgrade)
        else {
            return false;
        };
        let (Ok(created_ms), Ok(ended_ms)) = (
            u64::try_from(schedule.config.created_at_utc.timestamp_millis()),
            u64::try_from(ended.ended_at.timestamp_millis()),
        ) else {
            return false;
        };
        owners
            .ends_with_a_private_member(&ended.mob_id, &ended.member, created_ms, ended_ms)
            .unwrap_or(false)
    }

    /// The form in which `target` names the ended member, when it does: a
    /// member target of it, a fork helper whose source it is, an identity
    /// target naming it (by its roster id or by the name that id spells), a
    /// session target naming the session it held at its end, or a Console
    /// caller's deferred send to it.
    ///
    /// The member is one mob's. A Console caller's send is for one mob's
    /// agent, the default mob's when it names no mob; an identity target
    /// that names no mob is delivered by the launch itself, to the default
    /// mob's agent. Neither names the member of the same name in another
    /// mob.
    fn targets(
        &self,
        target: &TargetBinding,
        ended: &crate::private_owners::EndedPrivateMember,
    ) -> Option<&'static str> {
        let alias = crate::member_comms_id::runtime_alias_str(&ended.member);
        let ended_mob = meerkat_mob::MobId::from(ended.mob_id.as_str());
        if let Some(send) = crate::console_schedules::ConsoleScheduledSend::of_target(target) {
            return (send.is_for(&self.default_mob, &ended_mob, &ended.member)
                || send.is_for(&self.default_mob, &ended_mob, &alias))
            .then_some("console_send");
        }
        match target {
            TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => (*mob_id == ended.mob_id && *member_id == ended.member).then_some("member"),
                MobTargetBinding::ForkHelper {
                    mob_id,
                    source_member_id,
                    ..
                } => (*mob_id == ended.mob_id && *source_member_id == ended.member)
                    .then_some("fork_helper_source"),
                MobTargetBinding::SpawnHelper { .. } | MobTargetBinding::Flow { .. } => None,
            },
            TargetBinding::Identity(binding) => {
                let names = match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(named) => named.mob_id == ended.mob_id && named.member == ended.member,
                    None => {
                        self.default_mob.is(&ended_mob)
                            && (binding.identity() == ended.member || binding.identity() == alias)
                    }
                };
                names.then_some("identity")
            }
            TargetBinding::Session(session) => (ended.session.is_some()
                && session_target_session(session) == ended.session)
                .then_some("session"),
            TargetBinding::HostRunnable(_) => None,
        }
    }

    /// Delete every schedule that targets `ended`, is not deleted and is
    /// the ended member's ([`Self::is_the_ended_members`]). Each delete is
    /// logged with the schedule's id
    /// and the form of its target, never with what the schedule sends. A
    /// delete that fails does not end the pass: the schedules after it are
    /// visited all the same, and the pass answers its first failure.
    async fn delete_targeting(
        &self,
        ended: &crate::private_owners::EndedPrivateMember,
    ) -> Result<(), meerkat::ScheduleDomainError> {
        let (schedules, unreadable) = self.schedules.listed().await?;
        if !unreadable.is_empty() {
            tracing::warn!(
                mob_id = %ended.mob_id,
                target_member = %ended.member,
                unreadable = unreadable.len(),
                schedule_ids = ?unreadable,
                "stored schedule rows could not be read: one that targets an ended member \
                 private to a person stays as it is"
            );
        }
        let record_behind = self.record_behind_the_roster(ended).await;
        let mut first_failure = None;
        for schedule in schedules {
            let Some(names_it_as) = self.targets(&schedule.target, ended) else {
                continue;
            };
            if !self.is_the_ended_members(&schedule, names_it_as, ended, record_behind) {
                continue;
            }
            match self.schedules.delete(&schedule).await {
                Ok(()) => tracing::info!(
                    mob_id = %ended.mob_id,
                    schedule_id = %schedule.schedule_id,
                    schedule_target = names_it_as,
                    target_member = %ended.member,
                    "a schedule was deleted: the member it targets, private to a person, ended"
                ),
                Err(error) => {
                    tracing::debug!(
                        %error,
                        mob_id = %ended.mob_id,
                        schedule_id = %schedule.schedule_id,
                        schedule_target = names_it_as,
                        target_member = %ended.member,
                        "a schedule that targets an ended member private to a person could not \
                         be deleted"
                    );
                    if first_failure.is_none() {
                        first_failure = Some(error);
                    }
                }
            }
        }
        first_failure.map_or(Ok(()), Err)
    }
}

#[async_trait]
impl crate::private_owners::PrivateMemberEndFollower for EndedPrivateMemberSchedules {
    /// The deletes of one ended member are tried [`Self::ATTEMPTS`] times.
    /// When a schedule is still left then, the end is answered as owed: the
    /// record hands it over again, and the deletes are tried again, until
    /// none is left.
    async fn member_ended(
        &self,
        ended: &crate::private_owners::EndedPrivateMember,
    ) -> crate::private_owners::EndFollowed {
        use crate::private_owners::EndFollowed;
        let mut wait = Duration::from_millis(250);
        for attempt in 1..=Self::ATTEMPTS {
            let Err(error) = self.delete_targeting(ended).await else {
                return EndFollowed::Done;
            };
            if attempt == Self::ATTEMPTS {
                tracing::warn!(
                    %error,
                    mob_id = %ended.mob_id,
                    target_member = %ended.member,
                    "the schedules that target an ended member private to a person could not \
                     all be deleted: the end stays owed, and the ones left are tried again"
                );
                return EndFollowed::Owed;
            }
            tokio::time::sleep(wait).await;
            wait *= 4;
        }
        EndFollowed::Done
    }
}

/// The fires addressed to a member by its name, on a launch that keeps a
/// record of who held each name and when: a fire of a schedule that was
/// made while a member private to a person held the name is not delivered
/// once that member has ended, whoever holds the name now.
///
/// A fire addressed to a name is delivered to the member the roster holds
/// under it. The ended member's schedules are deleted when it ends
/// ([`EndedPrivateMemberSchedules`]); one that is still stored (its delete
/// is owed, or it was written while no follower could see it) would
/// otherwise be delivered to a later member of the name. The guard reads
/// the record for the member that held the addressed name when the
/// schedule was created and when it was last changed (an update, a pause,
/// a resume), each followed through that member's later seatings
/// ([`crate::private_owners::PrivateOwners::holder_then_noting_private`]),
/// and answers one of three ways:
///
/// - The record shows a member private to a person that has ended since:
///   the fire ends as a delivery whose target is missing, and the schedule
///   is deleted by its own lifecycle. A delete that fails is tried again at
///   the schedule's next fire.
/// - The record cannot say who held the name then or what became of that
///   member (it has not read the mob's journal yet, it could not read that
///   journal up to the member the roster holds under the name now, it is
///   gone, the schedule's stored row cannot be read, or the name passed
///   from a private member to another person's member with no end of the
///   first in the journal): the fire is not delivered and nothing
///   is deleted. The schedule stays as it is. The fire is answered as a
///   deferred delivery, so the occurrence stays short of a terminal phase
///   and the schedule driver asks again under the same claim while the
///   occurrence's misfire window is open (30 s under the default policy);
///   each ask is read here anew, so a fire the record can judge by then is
///   delivered or ended as above. A fire the record still cannot judge
///   when the window closes ends misfired once its claim lapses: it is
///   delivered to no one, a recurring schedule's next fire
///   is read anew, and a one-time schedule does not fire again. An
///   operator sees it as a warning that names the schedule, the occurrence,
///   the mob and the member with the reason (never what the schedule
///   sends), as the driver's own warning that the delivery is deferred, and
///   as that occurrence of a schedule that is still active.
/// - The record shows any other holder (a member private to no one, a
///   private member that has not ended, or no member): the fire is
///   delivered as before. Where the record has read the journal and knows
///   no ended private member at all, no schedule is read.
///
/// Where no member holds the name now, a private member the record has not
/// seen end is not a member that still holds it. The roster holds no member
/// under the name ([`HeldNow::NoMember`]), or the fire's delivery lane has
/// looked the name up and found none ([`ReadAgainst::NoMember`]): what goes
/// on from there is delivered by name, to whichever member holds the name
/// when it is sent. The record then first reads the mob's journal on for
/// the name to its end
/// ([`crate::private_owners::PrivateOwners::read_on_to_the_end`]): a
/// seating and an end that the journal holds and the record's own reader
/// has not shown it yet are noted before the record is asked. So a fire of
/// a schedule made or last changed under a member private to a person is
/// ended at that ask where the journal holds the member's end. A journal
/// that cannot be read to its end at that ask (the read fails, or more rows
/// lie before the end than one read takes) keeps the fire, whatever its
/// schedule. A fire of such a schedule whose member the record has still
/// not seen end is kept as well, as where the record cannot say, and is
/// ended once the record has read that member's end. The guard's own read
/// keeps such a fire for an ephemeral member only: a long-term agent may
/// stand without a member, its own delivery seats it, and the fire is read
/// again there against the member in hand. A delivery lane that finds no
/// member has no such delivery left, and keeps the fire for either. Every
/// other fire for a name no member holds goes on as before.
///
/// A Console caller's scheduled send is addressed to a name as well, and
/// is read the same way before it is sent
/// ([`EndedHolderGuardedRunnables`]).
///
/// The guard reads the fires addressed to members of the launch's own mob,
/// the host's default mob, and of the mobs the host serves beside it
/// ([`Self::over_host_mobs`]): a loaded mob of the host shows its journal
/// to the same record, and the record reads a mob's journal when the mob
/// is loaded. A fire is what loads a mob of the host that is not loaded,
/// so for such a mob the guard first resolves it, as the fire's lane does
/// ([`HostMobsInternalDelivery`]), then waits for the record's read of it,
/// [`crate::private_owners::FIRST_READ_WAIT`] at most, and then reads as
/// above. A read that has not landed by then leaves the fire kept, as
/// where the record cannot say, and so does a mob the host has and could
/// not serve for the fire.
///
/// A fire addressed to a member of a mob the host does not serve (a mob a
/// member created, an id no mob holds) is delivered as before: this guard
/// does not read it. The record is not shown such a mob's journal as it is
/// written, so it cannot say who holds a name there now.
///
/// Nothing here changes a schedule's target: a schedule is delivered to
/// the name it addresses, kept, or deleted.
///
/// What the guard cannot read: a schedule holds its creation time and the
/// time of its last change, no earlier change. A schedule changed under a
/// private member and changed again later by another holder of the name is
/// read by its creation and by that later change. The guard reads the
/// record as far as the journal has been shown to it, with one addition: a
/// fire is delivered to the member the roster holds under the name now, so
/// where the newest seating the record has noted under the name is older
/// than that member, or the record has noted no seating under the name at
/// all, the guard first has the record read the mob's journal up to it
/// ([`Self::held_now`],
/// [`crate::private_owners::PrivateOwners::read_on_up_to`]), once for the
/// ask, and answers from the record as it stands then. Where no member
/// holds the name, it has the record read the journal on for the name to
/// its end (above). A fire is kept for this only where those rows cannot
/// be read at that ask, or are more than one read takes, or the mob does
/// not say within [`HOLDER_READ_WAIT`] which member holds the name and
/// what its journal holds; the read goes on at the next ask. A guard built
/// without the resolver of the host's mobs reads no roster. A composition
/// that
/// spawns its schedule host without the guard
/// ([`spawn_schedule_host_with_identity_runtime`]) has none; the gateways
/// compose it.
#[derive(Clone)]
pub(crate) struct EndedHolderFires {
    owners: crate::private_owners::WeakPrivateOwners,
    default_mob: crate::member_key::DefaultMob,
    /// The resolver of the mobs the host serves beside its launch mob
    /// ([`Self::over_host_mobs`]); `None` reads the launch's own mob only.
    host_mobs: Option<crate::unified_runtime::MobResolver>,
    /// The longest one read waits for a mob to say which member holds a
    /// name now and to hand over the rows of its journal the record reads
    /// on ([`HOLDER_READ_WAIT`]).
    holder_read_wait: std::time::Duration,
    /// Test builds only: while set, the mob does not say which member holds
    /// a name ([`Self::stall_roster_reads_in_tests`]).
    #[cfg(test)]
    roster_reads_stall: Arc<std::sync::atomic::AtomicBool>,
}

/// The longest a fire addressed to a name, and the follower of a private
/// member's end, wait for a mob to say which member holds a name now and,
/// for a fire, to hand over the rows of its journal the record reads on. A
/// mob that does not answer within it is not waited for: the fire is kept,
/// and the follower takes the record as not current.
const HOLDER_READ_WAIT: std::time::Duration = crate::private_owners::FIRST_READ_WAIT;

/// What the record's read of a mob's journal up to the member that holds a
/// name now came to ([`EndedHolderFires::read_up_to_the_holder`]).
enum ReadUpTo {
    /// The record can be asked: it has read up to that member, or the guard
    /// reads no roster.
    Read,
    /// The record can be asked, and no member holds the name: the roster
    /// holds none under it, or the delivery that asks has looked the name
    /// up and found none. The record has read the journal on for the name
    /// to its end. A private member it has still not seen end is then not
    /// taken for one that holds the name.
    NoHolder,
    /// More rows lie before that member than one read takes.
    More,
    /// No member holds the name, and more rows lie before the journal's end
    /// than one read takes.
    EndNotReached,
    /// The mob's journal could not be read.
    JournalUnread,
    /// No member holds the name, and the mob's journal could not be read on
    /// to its end.
    JournalUnreadToItsEnd,
    /// The member the roster holds under the name could not be read.
    HolderUnread,
}

impl EndedHolderFires {
    /// The guard over `owners`, the launch's record, on a host whose
    /// default mob is `default_mob`.
    pub(crate) fn new(
        owners: &crate::private_owners::PrivateOwners,
        default_mob: crate::member_key::DefaultMob,
    ) -> Self {
        Self {
            owners: owners.downgrade(),
            default_mob,
            host_mobs: None,
            holder_read_wait: HOLDER_READ_WAIT,
            #[cfg(test)]
            roster_reads_stall: Arc::default(),
        }
    }

    /// Test builds only: this guard waits at most `wait` for a mob, in
    /// place of [`HOLDER_READ_WAIT`].
    #[cfg(test)]
    pub(crate) fn waiting_at_most_in_tests(mut self, wait: std::time::Duration) -> Self {
        self.holder_read_wait = wait;
        self
    }

    /// Test builds only: from here on the mob does not say to this guard
    /// which member holds a name, as a mob whose actor does not answer,
    /// until the flag handed back is cleared.
    #[cfg(test)]
    pub(crate) fn stall_roster_reads_in_tests(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.roster_reads_stall
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Arc::clone(&self.roster_reads_stall)
    }

    /// This guard, reading also the fires addressed to members of the mobs
    /// `host_mobs` resolves beside the launch mob: the resolver of the
    /// launch's runtime, the one the fires' lanes use.
    pub(crate) fn over_host_mobs(mut self, host_mobs: crate::unified_runtime::MobResolver) -> Self {
        self.host_mobs = Some(host_mobs);
        self
    }

    /// Whether the guard reads a fire addressed to a member of the mob
    /// `mob_id` ([`FiresOfMob`]): the launch's own mob, or a mob the host
    /// serves beside it. Such a mob is resolved here as the fire's lane
    /// resolves it, which loads it when it is not loaded, and the record's
    /// read of it is waited for, [`crate::private_owners::FIRST_READ_WAIT`]
    /// at most. A mob the host does not have is not read: its fire goes on
    /// as before, to the lane's own answer. A mob the host has and could
    /// not serve for this request is not read as one it does not have: the
    /// lane resolves the mob again, and what the record would say of the
    /// name cannot be read now, so its fire is kept.
    async fn fires_of(&self, mob_id: &str) -> FiresOfMob {
        use crate::unified_runtime::MobResolveError;
        let named = meerkat_mob::MobId::from(mob_id);
        if self.default_mob.is(&named) {
            return FiresOfMob::Read;
        }
        let Some(host_mobs) = self.host_mobs.as_ref() else {
            return FiresOfMob::NotTheHosts;
        };
        match host_mobs.resolve(Some(&named)).await {
            Ok(resolved) if !resolved.is_default() => {}
            Ok(_) | Err(MobResolveError::NotHosted { .. }) => return FiresOfMob::NotTheHosts,
            Err(MobResolveError::Unavailable { .. }) => return FiresOfMob::NotServedNow,
        }
        if let Some(owners) = self.owners.upgrade() {
            owners
                .read_of_the_mob_awaited(mob_id, crate::private_owners::FIRST_READ_WAIT)
                .await;
        }
        FiresOfMob::Read
    }

    /// What the roster of the mob `mob_id` holds under the name `member`
    /// now ([`HeldNow`]): the member a fire addressed to the name would be
    /// delivered to, with the handle of its mob. The mob is asked through
    /// the resolver of the host's mobs, as [`Self::fires_of`] asks for it,
    /// and the name is read as the roster spells it, whichever form the
    /// fire's target gives it in. A guard built without the resolver reads
    /// no roster.
    async fn held_now(&self, mob_id: &str, member: &str) -> HeldNow {
        let Some(host_mobs) = self.host_mobs.as_ref() else {
            return HeldNow::NoRoster;
        };
        let named = meerkat_mob::MobId::from(mob_id);
        let Ok(resolved) = host_mobs.resolve(Some(&named)).await else {
            return HeldNow::Unread;
        };
        let roster_id = crate::member_comms_id::roster_member_id_for_supplied_id(member);
        let handle = resolved.mob_runtime().handle();
        #[cfg(test)]
        if self
            .roster_reads_stall
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            // As a mob whose actor does not answer.
            std::future::pending::<()>().await;
        }
        match handle.get_member(&roster_id).await {
            Ok(Some(entry)) => HeldNow::Member(entry.generation, Box::new(handle)),
            Ok(None) => HeldNow::NoMember(Box::new(handle)),
            Err(error) => {
                tracing::debug!(
                    %error,
                    "the member a mob's roster holds under a name could not be read"
                );
                HeldNow::Unread
            }
        }
    }

    /// `answered`, the wrapped host's answer to which member of the mob
    /// `mob_id` a holder's name or the id of its member owner key names, as
    /// this guard hands it on. `asked` is the name or the id, and `by_key`
    /// says which of the two it is.
    ///
    /// A member private to a person holds no work itself, so a wait wakes
    /// it as no holder. The lanes say so of a member their mob's roster
    /// holds ([`member_named_among_holders_of_work`]). This guard stands
    /// in front of every lane and of the host they wrap, and says it of
    /// what they do not judge:
    ///
    /// - an agent with no seated member. The roster holds no member under
    ///   its name, so a lane finds none to judge; and where the lane's
    ///   identity runtime registered the agent, the delivery would seat it
    ///   and give it the turn;
    /// - a member of a mob no lane serves (a mob a member created), whose
    ///   question and delivery are the wrapped host's.
    ///
    /// Judged is the member a delivery would be asked for: the member the
    /// answer names, and for a key also an answer that states nothing,
    /// since the delivery by the key would then decide. An answer that
    /// names no member, or that says the mob cannot be read now, is handed
    /// on as it is.
    ///
    /// A member private to a person ([`Self::holders_person`]) is answered
    /// as no member, exactly as an id the mob holds nothing for: the
    /// answer says nothing about which names the mob holds. Where whose it
    /// is cannot be read now, nothing is stated and the question is put
    /// again. Nothing is seated, started or delivered to judge.
    async fn a_holder_of_work(
        &self,
        mob_id: &str,
        asked: &str,
        by_key: bool,
        answered: meerkat::surface::MobMemberNamed,
    ) -> meerkat::surface::MobMemberNamed {
        use meerkat::surface::MobMemberNamed;
        let member = match &answered {
            MobMemberNamed::Member { member_id } => member_id.clone(),
            MobMemberNamed::CannotSay if by_key => asked.to_string(),
            _ => return answered,
        };
        match self.holders_person(mob_id, &member).await {
            HoldersPerson::Private => MobMemberNamed::NoMember,
            HoldersPerson::NotReadNow => MobMemberNamed::NotNow,
            HoldersPerson::NotPrivate => answered,
        }
    }

    /// Whose the member `member` of the mob `mob_id` is, read without
    /// seating it.
    ///
    /// What the mob holds now comes first, for a mob the host serves
    /// ([`Self::holders_person_by_its_mob`]): the roster labels of a member
    /// seated under the name, else the agent's own record where Core holds
    /// an identity entry for the name.
    ///
    /// The record of whom the gateway's members are private to is asked
    /// only where nothing of the mob's own says whose the name is: for an
    /// entry that is neither a row nor registered, which has no record of
    /// its own, so that the record is its one reader; for a name the mob
    /// holds no entry for; and for a mob the host does not serve (a mob a
    /// member created). The record holds what a build under a name
    /// recorded, also after that member ended, so it does not outrank what
    /// the mob holds under the name now. A guard composed without the
    /// resolver of the host's mobs reads no mob and judges by the record
    /// alone.
    async fn holders_person(&self, mob_id: &str, member: &str) -> HoldersPerson {
        use crate::mob_announcements::MemberPerson;
        let roster_id = crate::member_comms_id::roster_member_id_for_supplied_id(member);
        if let Some(held_by_its_mob) = self.holders_person_by_its_mob(mob_id, &roster_id).await {
            return held_by_its_mob;
        }
        let recorded_as_private = self.owners.upgrade().is_some_and(|owners| {
            [member, roster_id.as_str()]
                .into_iter()
                .any(|name| matches!(owners.person_of(mob_id, name), MemberPerson::Private(_)))
        });
        if recorded_as_private {
            HoldersPerson::Private
        } else {
            HoldersPerson::NotPrivate
        }
    }

    /// Whose the member under the roster id `roster_id` of the mob `mob_id`
    /// is, by what the mob itself holds now. `None` where nothing of the
    /// mob's own says: the host does not serve the mob, the mob holds no
    /// entry for the name, or its entry is neither a row nor registered.
    ///
    /// A member the roster holds under the name: its roster labels, as its
    /// lane read them. No such member, and an identity entry of Core's for
    /// the name: the agent's own record, as the Console's access rules read
    /// an agent no member is seated for: its row in the mob's identity
    /// store where its record is that row, else the row the mob's identity
    /// runtime registered for it. A roster, an entry or a row that cannot
    /// be read, a registered row whose read fails, and a mob the host could
    /// not serve for the question are not read now.
    async fn holders_person_by_its_mob(
        &self,
        mob_id: &str,
        roster_id: &meerkat_mob::AgentIdentity,
    ) -> Option<HoldersPerson> {
        use crate::identity_first::{IdentityRuntime, IdentityRuntimeError};
        use crate::unified_runtime::MobResolveError;
        let of_labels = |labels: &BTreeMap<String, String>| {
            if crate::access::private_owner(labels).is_some() {
                HoldersPerson::Private
            } else {
                HoldersPerson::NotPrivate
            }
        };
        let resolved = match self
            .host_mobs
            .as_ref()?
            .resolve(Some(&meerkat_mob::MobId::from(mob_id)))
            .await
        {
            Ok(resolved) => resolved,
            Err(MobResolveError::NotHosted { .. }) => return None,
            Err(MobResolveError::Unavailable { .. }) => return Some(HoldersPerson::NotReadNow),
        };
        let handle = resolved.mob_runtime().handle();
        match handle.get_member(roster_id).await {
            Ok(Some(entry)) => return Some(of_labels(&entry.labels)),
            Ok(None) => {}
            Err(_) => return Some(HoldersPerson::NotReadNow),
        }
        let view = match handle.identity_entry(roster_id) {
            Ok(meerkat_mob::IdentityEntryRead::Entry(view)) => view,
            Ok(meerkat_mob::IdentityEntryRead::Unreadable { .. }) | Err(_) => {
                return Some(HoldersPerson::NotReadNow);
            }
            Ok(_) => return None,
        };
        let name = crate::identity_creation::identity_name_of_member(&view.identity);
        if IdentityRuntime::entry_record_is_row(&view) {
            let mut rows = IdentityRuntime::read_unseated_records(
                &handle,
                &[(name.clone(), view.identity.clone())],
            )
            .await;
            return Some(match rows.remove(&name).flatten() {
                Some(record) => of_labels(&record.labels),
                None => HoldersPerson::NotReadNow,
            });
        }
        let identities = resolved.identity_runtime_ref()?;
        let identity = crate::identity_first::AgentIdentity::parse(&name).ok()?;
        match identities.registered_spec(&identity).await {
            Ok(registered) => Some(of_labels(&registered.spec.labels)),
            // Not registered: the entry has no record of its own.
            Err(IdentityRuntimeError::UnknownIdentity(_)) => None,
            Err(_) => Some(HoldersPerson::NotReadNow),
        }
    }

    /// Have the record read the journal of the mob `mob_id` up to the
    /// member the fire is read against (`against`): the member its roster
    /// holds under `member` now ([`Self::held_now`]), or the member a
    /// delivery holds in hand
    /// ([`crate::private_owners::PrivateOwners::read_on_up_to`]). Whether a
    /// fire addressed to the name can be answered from the record then
    /// ([`ReadUpTo`]). The caller bounds the wait for it.
    ///
    /// Where no member holds the name (the roster holds none, or the
    /// delivery that asks found none) there is no member to read up to:
    /// the record reads the journal on for the name to its end
    /// ([`crate::private_owners::PrivateOwners::read_on_to_the_end`]), so
    /// that what the journal says of the name past the newest row the
    /// record has noted (a seating, an end) is read before it is asked
    /// ([`ReadUpTo::NoHolder`]).
    async fn read_up_to_the_holder(
        &self,
        owners: &crate::private_owners::PrivateOwners,
        mob_id: &str,
        member: &str,
        against: &ReadAgainst<'_>,
    ) -> ReadUpTo {
        use crate::private_owners::ReadOn;
        let roster_holds;
        // The generation of the member to read up to, or none where no
        // member holds the name.
        let (generation, journal, admitted_before) = match against {
            ReadAgainst::InHand(in_hand) => (
                Some(in_hand.generation),
                in_hand.journal,
                in_hand
                    .admitted_before
                    .clone()
                    .unwrap_or_else(|| owners.creates_admitted()),
            ),
            // The delivery looked the name up itself and found no member:
            // the roster is not asked again.
            ReadAgainst::NoMember(no_member) => (
                None,
                no_member.journal,
                no_member
                    .admitted_before
                    .clone()
                    .unwrap_or_else(|| owners.creates_admitted()),
            ),
            ReadAgainst::TheRoster => {
                // Before the roster is read: a mob created under the id from
                // here on is not the mob whose member and journal this read
                // holds, and the record then notes none of its rows.
                let admitted_before = owners.creates_admitted();
                match self.held_now(mob_id, member).await {
                    HeldNow::Member(generation, journal) => {
                        roster_holds = journal;
                        (Some(generation), &*roster_holds, admitted_before)
                    }
                    HeldNow::NoMember(journal) => {
                        roster_holds = journal;
                        (None, &*roster_holds, admitted_before)
                    }
                    HeldNow::Unread => return ReadUpTo::HolderUnread,
                    HeldNow::NoRoster => return ReadUpTo::Read,
                }
            }
        };
        let read = match generation {
            Some(generation) => {
                owners
                    .read_on_up_to(journal, mob_id, member, generation, &admitted_before)
                    .await
            }
            None => {
                owners
                    .read_on_to_the_end(journal, mob_id, member, &admitted_before)
                    .await
            }
        };
        match (read, generation) {
            (Ok(ReadOn::Read), Some(_)) => ReadUpTo::Read,
            (Ok(ReadOn::Read), None) => ReadUpTo::NoHolder,
            (Ok(ReadOn::More), Some(_)) => ReadUpTo::More,
            (Ok(ReadOn::More), None) => ReadUpTo::EndNotReached,
            (Err(error), holder) => {
                tracing::debug!(
                    %error,
                    "a mob's journal could not be read on for a fire addressed to a name"
                );
                if holder.is_some() {
                    ReadUpTo::JournalUnread
                } else {
                    ReadUpTo::JournalUnreadToItsEnd
                }
            }
        }
    }

    /// What a delivery takes before it reads the member it will deliver to
    /// ([`InHand`]): what the record's admission had admitted by then. A
    /// mob created under the member's mob id after this is not the mob the
    /// delivery read its member from, and the record then notes none of
    /// that mob's rows for the fire. `None` where the record is gone with
    /// its runtime: the fire is then kept by its read.
    fn before_a_member_is_read(&self) -> Option<crate::private_owners::CreatesAdmitted> {
        self.owners
            .upgrade()
            .map(|owners| owners.creates_admitted())
    }

    /// Test builds only: a lane read the fire `fire` (the correlation id of
    /// its delivery) against the member it holds in hand, the read let it
    /// through, and the lane has not submitted it yet. A row can have one
    /// such fire stand still here
    /// ([`crate::private_owners::PrivateOwners::stand_the_next_fire_read_in_hand_still_in_tests`]).
    #[cfg(test)]
    async fn read_in_hand_in_tests(&self, fire: &str) {
        if let Some(owners) = self.owners.upgrade() {
            owners
                .a_fire_is_read_in_hand_in_tests(fire.to_string())
                .await;
        }
    }

    /// The members a fire aimed at the mob target `binding` reaches by
    /// name: (mob id, member).
    fn named_by_mob_target(binding: &MobTargetBinding) -> Option<(String, String)> {
        match binding {
            MobTargetBinding::Member {
                mob_id, member_id, ..
            } => Some((mob_id.clone(), member_id.clone())),
            MobTargetBinding::ForkHelper {
                mob_id,
                source_member_id,
                ..
            } => Some((mob_id.clone(), source_member_id.clone())),
            MobTargetBinding::SpawnHelper { .. } | MobTargetBinding::Flow { .. } => None,
        }
    }

    /// The member a fire aimed at the identity target `binding` reaches by
    /// name: (mob id, member). An identity that names no mob is the default
    /// mob's agent.
    fn named_by_identity(&self, binding: &meerkat::IdentityTargetBinding) -> (String, String) {
        match parse_mob_member_schedule_identity(binding.identity()) {
            Some(named) => (named.mob_id, named.member),
            None => (
                self.default_mob.mob_id().to_string(),
                binding.identity().to_string(),
            ),
        }
    }

    /// [`Self::read`] of a fire, by its kind, for rows.
    #[cfg(test)]
    pub(crate) async fn read_in_tests(
        &self,
        schedules: &ScheduleService,
        schedule_id: &meerkat::ScheduleId,
        occurrence_id: &meerkat::OccurrenceId,
        mob_id: &str,
        member: &str,
    ) -> &'static str {
        match self
            .read(
                FireAttempt::Fire,
                schedules,
                schedule_id,
                Some(occurrence_id),
                mob_id,
                member,
            )
            .await
        {
            FireRead::Deliver => "deliver",
            FireRead::Kept(_) | FireRead::Refused(_) => "kept",
            FireRead::Ended(_) => "ended",
        }
    }

    /// What becomes of a fire of the schedule `schedule_id`, occurrence
    /// `occurrence_id`, addressed by name to the member `member` of the mob
    /// `mob_id` ([`FireRead`]), at the attempt `attempt`: the sentence a
    /// kept or an ended answer carries says what that attempt did not do
    /// ([`FireAttempt`]). A fire that is kept is logged here as a warning
    /// with the schedule, the occurrence, the mob, the member and the
    /// reason; a schedule made for an ended private member is deleted here.
    /// Nothing of what a schedule sends is read or logged.
    ///
    /// A wake outside a fired occurrence ([`FireAttempt::ExpiryWake`]) has
    /// no occurrence and is read over every member that held the name from
    /// the schedule's creation to its last write (below). Its schedule is
    /// not deleted here: the wake is asked for from inside the schedule's
    /// own visit, which still writes the schedule's refill deadline after
    /// the answer, and a delete in between would make that write a refused
    /// one, a refill fault of the tick. The end's follower deletes the
    /// schedules it is shown for an ended private member
    /// ([`EndedPrivateMemberSchedules`]); a schedule no follower saw stays
    /// stored after this answer, expired, and fires nothing.
    ///
    /// The fire is read against the member the roster holds under the name
    /// now, which this read asks the mob for. A delivery that holds its
    /// member in hand reads against that member ([`Self::read_in_hand`]),
    /// and one that looked the name up and found no member reads against
    /// none ([`Self::read_with_no_member_in_hand`]).
    async fn read(
        &self,
        attempt: FireAttempt,
        schedules: &ScheduleService,
        schedule_id: &meerkat::ScheduleId,
        occurrence_id: Option<&meerkat::OccurrenceId>,
        mob_id: &str,
        member: &str,
    ) -> FireRead {
        self.read_against(
            &ReadAgainst::TheRoster,
            attempt,
            schedules,
            schedule_id,
            occurrence_id,
            mob_id,
            member,
        )
        .await
    }

    /// [`Self::read`] against the member a delivery holds in hand
    /// ([`InHand`]): the member the delivery has read from the roster, or
    /// been told by Core, and will deliver to under that member's own
    /// runtime id and fence. So the member the fire is read against is the
    /// member the fire reaches, or the delivery is refused by the member's
    /// fence and the fire is read again.
    async fn read_in_hand(
        &self,
        in_hand: InHand<'_>,
        fire: &FireOfALane<'_>,
        schedules: &ScheduleService,
        mob_id: &str,
        member: &str,
    ) -> FireRead {
        self.read_against(
            &ReadAgainst::InHand(in_hand),
            fire.attempt,
            schedules,
            fire.schedule_id,
            fire.occurrence_id,
            mob_id,
            member,
        )
        .await
    }

    /// [`Self::read`] for a delivery that has looked the name up and found
    /// no member under it ([`ReadAgainst::NoMember`]). The delivery has no
    /// member to deliver to under a runtime id and a fence: what it hands
    /// on from here is delivered by name, to whichever member holds the
    /// name when it is sent. So the fire is read once more, against no
    /// member, after the record has read the mob's journal on for the name
    /// to its end: one whose schedule the record then shows was made or
    /// last changed under a member private to a person is ended where the
    /// record has noted that member's end, and kept where it has not; a
    /// journal that cannot be read to its end keeps the fire; every other
    /// fire is let through, to be handed on as before.
    async fn read_with_no_member_in_hand(
        &self,
        no_member: NoMemberInHand<'_>,
        fire: &FireOfALane<'_>,
        schedules: &ScheduleService,
        mob_id: &str,
        member: &str,
    ) -> FireRead {
        self.read_against(
            &ReadAgainst::NoMember(no_member),
            fire.attempt,
            schedules,
            fire.schedule_id,
            fire.occurrence_id,
            mob_id,
            member,
        )
        .await
    }

    /// [`Self::read`], against `against`.
    #[allow(clippy::too_many_arguments)]
    async fn read_against(
        &self,
        against: &ReadAgainst<'_>,
        attempt: FireAttempt,
        schedules: &ScheduleService,
        schedule_id: &meerkat::ScheduleId,
        occurrence_id: Option<&meerkat::OccurrenceId>,
        mob_id: &str,
        member: &str,
    ) -> FireRead {
        use crate::private_owners::{HolderThen, HoldersBetween};
        let fires = self.fires_of(mob_id).await;
        // A fire addressed to a member of a mob the host does not have is
        // not read here and goes on as before.
        if fires == FiresOfMob::NotTheHosts {
            return FireRead::Deliver;
        }
        let kept = |why: &str| {
            tracing::warn!(
                mob_id = %mob_id,
                schedule_id = %schedule_id,
                occurrence_id = occurrence_id.map(tracing::field::display),
                target_member = %member,
                attempt = attempt.as_str(),
                why,
                "nothing is delivered to a member a schedule addresses by name and the \
                 schedule is kept: who held the name when the schedule was made cannot be \
                 said now"
            );
            FireRead::Kept(format!(
                "{} and its schedule is kept (member {member}): {why}",
                attempt.kept()
            ))
        };
        // A cause that does not pass: nothing the record will read later
        // says more. A fire so kept ends when its claim lapses. A wake has
        // no claim, so for a wake such a cause is an answer of its own: the
        // wake is not delivered and is not to be asked for again.
        let lasting = |why: &str| {
            if attempt != FireAttempt::ExpiryWake {
                return kept(why);
            }
            tracing::warn!(
                mob_id = %mob_id,
                schedule_id = %schedule_id,
                target_member = %member,
                attempt = attempt.as_str(),
                why,
                "the wake that tells a member addressed by name that its schedule expired is \
                 not delivered and will not be asked for again: who held the name cannot be \
                 said, now or later"
            );
            FireRead::Refused(format!(
                "the wake that tells of the schedule's expiry is not delivered to a member \
                 addressed by name (member {member}): {why}"
            ))
        };
        if fires == FiresOfMob::NotServedNow {
            return kept("the host has the mob and could not serve it for this attempt");
        }
        let Some(owners) = self.owners.upgrade() else {
            return kept("the record of who held the name is gone with its runtime");
        };
        if !owners.reads_who_held_names_in(mob_id) {
            return kept("the record of who held the name has not read the mob's journal yet");
        }
        // A fire is delivered to the member the roster holds under the name
        // now. Where the newest seating the record has noted under the name
        // is older than that member, the record has not read the mob's
        // journal up to it, and what it says of the name is of an earlier
        // time. It reads those rows of the journal now, once for this ask,
        // and what it then says is answered as before. Where they cannot be
        // read, or are more than one read takes, nothing is answered from
        // the record, neither a delivery nor an end: the fire is kept, and
        // the read goes on at the next ask. The mob is waited for a bounded
        // time for both, the member its roster holds and the rows of its
        // journal: a mob that does not answer within it leaves the fire
        // kept too.
        let read_up = tokio::time::timeout(
            self.holder_read_wait,
            self.read_up_to_the_holder(&owners, mob_id, member, against),
        )
        .await;
        let no_holder = match read_up {
            Ok(ReadUpTo::Read) => false,
            Ok(ReadUpTo::NoHolder) => true,
            Ok(ReadUpTo::More) => {
                return kept(
                    "the record of who held the name is still reading the mob's journal up to \
                     the member that holds the name now",
                );
            }
            Ok(ReadUpTo::JournalUnread) => {
                return kept(
                    "the record of who held the name could not read the mob's journal up to the \
                     member that holds the name now",
                );
            }
            Ok(ReadUpTo::EndNotReached) => {
                return kept(
                    "no member holds the name now, and the record of who held it is still \
                     reading the mob's journal to its end",
                );
            }
            Ok(ReadUpTo::JournalUnreadToItsEnd) => {
                return kept(
                    "no member holds the name now, and the record of who held it could not read \
                     the mob's journal to its end",
                );
            }
            Ok(ReadUpTo::HolderUnread) => {
                return kept("the member that holds the name now could not be read");
            }
            Err(_not_in_time) => {
                return kept("the mob did not say in time which member holds the name now");
            }
        };
        // Where no member holds the name now, a member private to a person
        // that the record has not seen end keeps the fire: what goes on
        // from here is delivered by name, to whichever member holds the
        // name when it is sent. The guard's own read, against the roster,
        // keeps it for an ephemeral member only: a long-term agent may
        // stand without a member, its own delivery seats it, and the fire
        // is read again there against the member in hand. A delivery that
        // found no member has no such delivery left, and keeps it for
        // either.
        let keeps_unheld = |private: crate::private_owners::PrivateNotSeenToEnd| {
            no_holder
                && match against {
                    ReadAgainst::NoMember(_) => private.any(),
                    ReadAgainst::TheRoster | ReadAgainst::InHand(_) => private.ephemeral,
                }
        };
        let unheld = "no member holds the name now, and the record has not read the end of the \
                      member, private to a person, that held it when the schedule was made or \
                      last changed";
        // Ordinary fires can skip reading the schedule when no ended private
        // member is known and a member holds the name. An expiry uses the
        // journal's answer for its whole interval, including whether that
        // journal has been read.
        if attempt != FireAttempt::ExpiryWake
            && !no_holder
            && !owners.knows_an_ended_private_member()
        {
            return FireRead::Deliver;
        }
        let schedule = match schedules.get(schedule_id).await {
            Ok(schedule) => schedule,
            Err(error) => {
                tracing::debug!(%error, "a fired schedule's stored row could not be read");
                return kept("the schedule's stored row could not be read");
            }
        };
        // A schedule is its member's by when it was made and by when it was
        // last changed (an update, a pause, a resume): a schedule made for
        // an earlier holder and redefined under a private member is that
        // member's too.
        let (Ok(made_ms), Ok(changed_ms)) = (
            u64::try_from(schedule.config.created_at_utc.timestamp_millis()),
            u64::try_from(schedule.config.updated_at_utc.timestamp_millis()),
        ) else {
            return lasting("the schedule's times cannot be read against the journal");
        };
        // A wake is about a schedule that has ended, and the end's own
        // record set the schedule's time of last change: that moment is not
        // a holder's doing, and the time a holder last changed the schedule
        // is not kept. So the record is asked about every member that held
        // the name from the schedule's creation to that record. An ended
        // private member among them ends the wake for this schedule, also
        // where it never touched the schedule: the read fails closed for
        // the one schedule. Nothing is deleted here (see above).
        if attempt == FireAttempt::ExpiryWake {
            let (between, private) = owners.holders_between_noting_private(
                mob_id,
                member,
                made_ms,
                changed_ms.max(made_ms),
            );
            return match between {
                // One answer says both whether the record has read the mob
                // and what it says of the interval: a record that owes a
                // read passes, and is never taken for a journal that cannot
                // say.
                HoldersBetween::NotReadYet => {
                    kept("the record of who held the name has not read the mob's journal yet")
                }
                // No member holds the name now, and a private member that
                // held it in the interval is not seen to have ended: the
                // record will read its end, so the wake passes.
                HoldersBetween::Said(HolderThen::NoEndedPrivateMember) if keeps_unheld(private) => {
                    kept(unheld)
                }
                HoldersBetween::Said(HolderThen::NoEndedPrivateMember) => FireRead::Deliver,
                HoldersBetween::Said(HolderThen::NotKnown) => lasting(
                    "the record cannot say what became of a member that held the name between \
                     the schedule's creation and its end",
                ),
                HoldersBetween::Said(HolderThen::EndedPrivateMember) => FireRead::Ended(format!(
                    "a member private to a person held this schedule's target name and has \
                     ended; {} (member {member})",
                    attempt.ended()
                )),
            };
        }
        let (made, made_private) = owners.holder_then_noting_private(mob_id, member, made_ms);
        let (changed, changed_private) =
            owners.holder_then_noting_private(mob_id, member, changed_ms);
        if made != HolderThen::EndedPrivateMember && changed != HolderThen::EndedPrivateMember {
            if made == HolderThen::NotKnown || changed == HolderThen::NotKnown {
                return kept(
                    "the record cannot say what became of the member that held the name when \
                     the schedule was made or last changed",
                );
            }
            if keeps_unheld(made_private) || keeps_unheld(changed_private) {
                return kept(unheld);
            }
            return FireRead::Deliver;
        }
        match schedules.as_observed(&schedule).delete().await {
            Ok(_) => tracing::info!(
                mob_id = %mob_id,
                schedule_id = %schedule_id,
                target_member = %member,
                attempt = attempt.as_str(),
                "a schedule was deleted: the member it was made for, private to a person, \
                 ended"
            ),
            Err(error) => tracing::warn!(
                %error,
                mob_id = %mob_id,
                schedule_id = %schedule_id,
                target_member = %member,
                attempt = attempt.as_str(),
                "a schedule whose member, private to a person, ended could not be deleted: \
                 nothing is delivered, and the delete is tried at the next attempt"
            ),
        }
        FireRead::Ended(format!(
            "the member this schedule was made for has ended; {} (member {member})",
            attempt.ended()
        ))
    }
}

/// Which attempt at an occurrence [`EndedHolderFires::read`] judges, or the
/// wake outside an occurrence it judges the same way. The sentence an
/// answer carries says what that attempt did not do, and no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FireAttempt {
    /// The occurrence's fire: nothing of it was delivered before.
    Fire,
    /// The redelivery of a fire an earlier attempt's target admitted: the
    /// fire was delivered then, to the member that held the name then.
    AdmittedRedelivery,
    /// A redelivery of a kind this build does not know: what an earlier
    /// attempt did is not said.
    OtherRedelivery,
    /// No fire: the wake that tells the member a schedule targets by name
    /// that the schedule expired
    /// ([`SurfaceScheduleMobHost::deliver_identity_wake`]). It has no
    /// occurrence, and its words name the schedule.
    ExpiryWake,
}

impl FireAttempt {
    /// The attempt a redelivery of the kind `existing` is read as, or
    /// `None` for the one kind that is handed on unread: a late redelivery
    /// nothing proves was admitted
    /// ([`EndedHolderGuardedMobHost::deliver_existing_mob_target`]). Every
    /// other kind is read, a kind added later included.
    fn of_redelivery(existing: meerkat::ExistingDelivery) -> Option<Self> {
        match existing {
            meerkat::ExistingDelivery::UnprovenLate => None,
            meerkat::ExistingDelivery::Admitted => Some(Self::AdmittedRedelivery),
            _ => Some(Self::OtherRedelivery),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Fire => "fire",
            Self::AdmittedRedelivery => "admitted_redelivery",
            Self::OtherRedelivery => "other_redelivery",
            Self::ExpiryWake => "expiry_wake",
        }
    }

    /// What the attempt did not do, where the schedule is kept.
    fn kept(self) -> &'static str {
        match self {
            Self::Fire => "a fire addressed to a member by name is not delivered",
            Self::AdmittedRedelivery => {
                "a fire addressed to a member by name was delivered by an earlier attempt and \
                 is not delivered again"
            }
            Self::OtherRedelivery => {
                "nothing is delivered to a member addressed by name by this attempt"
            }
            Self::ExpiryWake => {
                "the wake that tells a member addressed by name that its schedule expired is \
                 not delivered now"
            }
        }
    }

    /// What the attempt did not do, where the member the schedule was made
    /// for has ended.
    fn ended(self) -> &'static str {
        match self {
            Self::Fire => "a fire addressed to its name is not delivered",
            Self::AdmittedRedelivery => {
                "its fire was delivered by an earlier attempt and is not delivered again to \
                 its name"
            }
            Self::OtherRedelivery => "nothing is delivered to its name by this attempt",
            Self::ExpiryWake => {
                "the wake that tells of the schedule's expiry is not delivered to its name"
            }
        }
    }
}

/// Whether [`EndedHolderFires`] reads the fires addressed to the members
/// of a mob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FiresOfMob {
    /// The launch's own mob, or a mob the host serves beside it: read.
    Read,
    /// A mob the host does not have: not read, delivered as before.
    NotTheHosts,
    /// A mob the host has and could not serve for this request: what the
    /// record would say of its names cannot be read now, and the fire is
    /// kept.
    NotServedNow,
}

/// What a mob's roster holds under a name now, as [`EndedHolderFires`]
/// reads it before it answers from the record
/// ([`crate::private_owners::PrivateOwners::read_on_up_to`]).
enum HeldNow {
    /// A member, seated at this generation, with the handle of its mob,
    /// whose journal the record reads on. The handle is boxed: it is far
    /// larger than the other answers, which carry nothing.
    Member(meerkat_mob::Generation, Box<meerkat_mob::MobHandle>),
    /// No member, with the handle of the mob, whose journal the record
    /// reads on to its end.
    NoMember(Box<meerkat_mob::MobHandle>),
    /// No roster is read: the reader was built without the resolver of the
    /// host's mobs.
    NoRoster,
    /// The roster could not be read now.
    Unread,
}

/// Whose an agent is that a wait's wake would reach as the holder of its
/// item, as the guard reads it ([`EndedHolderFires::holders_person`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoldersPerson {
    /// Private to a person: it holds no work itself.
    Private,
    /// Nothing that names a person names one for it.
    NotPrivate,
    /// What says whose it is cannot be read now.
    NotReadNow,
}

/// The member a fire addressed to a name is read against
/// ([`EndedHolderFires::read_against`]).
enum ReadAgainst<'a> {
    /// The member the mob's roster holds under the name now: the read asks
    /// the mob for it ([`EndedHolderFires::held_now`]).
    TheRoster,
    /// The member a delivery holds in hand.
    InHand(InHand<'a>),
    /// No member: a delivery looked the name up in its mob's roster and
    /// found none under it
    /// ([`EndedHolderFires::read_with_no_member_in_hand`]).
    NoMember(NoMemberInHand<'a>),
}

/// What a delivery that found no member under a name hands the read of its
/// fire ([`EndedHolderFires::read_with_no_member_in_hand`]).
struct NoMemberInHand<'a> {
    /// The handle of the mob whose roster held no member under the name:
    /// the record reads that mob's journal on for the name to its end.
    journal: &'a meerkat_mob::MobHandle,
    /// What the record's admission had admitted before the delivery looked
    /// the name up ([`EndedHolderFires::before_a_member_is_read`]).
    admitted_before: Option<crate::private_owners::CreatesAdmitted>,
}

/// The member a delivery holds in hand when it has a fire read
/// ([`EndedHolderFires::read_in_hand`]): the member it will deliver to,
/// under that member's own runtime id and fence.
struct InHand<'a> {
    /// The generation the member is seated at.
    generation: meerkat_mob::Generation,
    /// The handle of the member's mob, whose journal the record reads on.
    journal: &'a meerkat_mob::MobHandle,
    /// What the record's admission had admitted before the delivery read
    /// the member ([`EndedHolderFires::before_a_member_is_read`]).
    admitted_before: Option<crate::private_owners::CreatesAdmitted>,
}

/// The fire a lane's delivery is made for, as the lane has it read
/// ([`EndedHolderFires::read_in_hand`]).
struct FireOfALane<'a> {
    /// The fire of an occurrence, or the wake outside one.
    attempt: FireAttempt,
    schedule_id: &'a meerkat::ScheduleId,
    /// `None` for the wake outside an occurrence.
    occurrence_id: Option<&'a meerkat::OccurrenceId>,
}

impl<'a> FireOfALane<'a> {
    /// The fire of the occurrence `occurrence`.
    fn of(occurrence: &'a meerkat::Occurrence) -> Self {
        Self {
            attempt: FireAttempt::Fire,
            schedule_id: &occurrence.schedule_id,
            occurrence_id: Some(&occurrence.occurrence_id),
        }
    }

    /// The wake that tells of the expiry of the schedule `schedule_id`.
    fn expiry_wake(schedule_id: &'a meerkat::ScheduleId) -> Self {
        Self {
            attempt: FireAttempt::ExpiryWake,
            schedule_id,
            occurrence_id: None,
        }
    }
}

/// What a lane has its fires read by before it delivers them to the member
/// it holds in hand: the launch's guard of the fires addressed to a name,
/// and the schedules it reads.
#[derive(Clone)]
pub(crate) struct LaneFires {
    fires: EndedHolderFires,
    schedules: ScheduleService,
}

impl LaneFires {
    pub(crate) fn new(fires: EndedHolderFires, schedules: ScheduleService) -> Self {
        Self { fires, schedules }
    }

    /// The fire of a Console caller's scheduled send, for the Console's
    /// send path to have read against the member it sends to
    /// ([`ConsoleFire`]): the fire of the occurrence `occurrence_id` of the
    /// schedule `schedule_id`, for the send `send`. It is taken before the
    /// send path finds that member
    /// ([`EndedHolderFires::before_a_member_is_read`]).
    pub(crate) fn console_fire(
        &self,
        schedule_id: &meerkat::ScheduleId,
        occurrence_id: &meerkat::OccurrenceId,
        send: &crate::console_schedules::ConsoleScheduledSend,
    ) -> ConsoleFireOf {
        ConsoleFireOf {
            admitted_before: self.fires.before_a_member_is_read(),
            mob_id: send.mob(&self.fires.default_mob),
            member: send.identity.clone(),
            schedule_id: schedule_id.clone(),
            occurrence_id: occurrence_id.clone(),
            read: self.clone(),
        }
    }
}

/// The fire of a Console caller's scheduled send, as the console schedules'
/// runnable hands it to the Console's send path with the send
/// ([`crate::console_schedules::ConsoleScheduleDoor::send`]). The send path
/// reads it over the journal of the mob it serves ([`Self::over`]).
pub(crate) struct ConsoleFireOf {
    read: LaneFires,
    schedule_id: meerkat::ScheduleId,
    occurrence_id: meerkat::OccurrenceId,
    /// The mob and the name the send is addressed to, as the guard of the
    /// fires addressed to a name reads them
    /// ([`EndedHolderGuardedRunnables`]).
    mob_id: meerkat_mob::MobId,
    member: String,
    admitted_before: Option<crate::private_owners::CreatesAdmitted>,
}

impl ConsoleFireOf {
    /// The fire's read for the Console send path whose mob's handle is
    /// `journal`: the record reads that mob's journal on.
    pub(crate) fn over(self, journal: MobHandle) -> ConsoleFire {
        ConsoleFire {
            of: self,
            journal,
            not_sent: std::sync::Mutex::new(None),
        }
    }
}

/// The read of the fire of a Console caller's scheduled send against the
/// member the Console's send path sends to.
///
/// The send path finds the member it sends to itself, after the fire was
/// read against the member the roster held then
/// ([`EndedHolderGuardedRunnables`]). A lane of the send path asks this
/// read about the member it found, before it reserves or records anything
/// for the send, and then sends to that member under the member's own
/// runtime id. So the member the fire is read against is the member the
/// send reaches, or the send is refused by that member's fence.
///
/// The read is made where the member the lane found is the member the
/// send's name spells in its mob's roster ([`Self::names`]). A send whose
/// name the Console resolves to a member of another name, or to a member of
/// a mob inside the mob, is read before the send path only, as before.
pub(crate) struct ConsoleFire {
    of: ConsoleFireOf,
    /// The handle of the mob the send path serves.
    journal: MobHandle,
    /// Why the send is not made, once a read of the fire said so.
    not_sent: std::sync::Mutex<Option<String>>,
}

impl ConsoleFire {
    /// Whether `roster_member`, a member of the mob the send path serves,
    /// is the member the send's name spells in that mob's roster: the
    /// member the fire's reads are noted under. A lane asks only about a
    /// member of that mob.
    pub(crate) fn names(&self, roster_member: &str) -> bool {
        crate::member_comms_id::roster_member_id_for_supplied_id(&self.of.member).as_str()
            == roster_member
    }

    /// Read the fire against the member the send is about to be made to,
    /// seated at `generation`. `true`: the send goes on, to that member.
    /// `false`: it is not made, and [`Self::not_sent`] says why.
    pub(crate) async fn lets_through(&self, generation: meerkat_mob::Generation) -> bool {
        let fire = FireOfALane {
            attempt: FireAttempt::Fire,
            schedule_id: &self.of.schedule_id,
            occurrence_id: Some(&self.of.occurrence_id),
        };
        let read = self
            .of
            .read
            .fires
            .read_in_hand(
                InHand {
                    generation,
                    journal: &self.journal,
                    admitted_before: self.of.admitted_before.clone(),
                },
                &fire,
                &self.of.read.schedules,
                self.of.mob_id.as_str(),
                &self.of.member,
            )
            .await;
        let why = match read {
            FireRead::Deliver => return true,
            FireRead::Kept(detail) | FireRead::Ended(detail) | FireRead::Refused(detail) => detail,
        };
        *self
            .not_sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(why);
        false
    }

    /// Why the send was not made, where a read of the fire said so.
    pub(crate) fn not_sent(&self) -> Option<String> {
        self.not_sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// The reader a lane hands the identity runtime with a fire's dispatch
/// ([`crate::identity_first::runtime::DeliveryReader`]). The dispatch tells
/// it the member Core holds for the identity, under the identity's
/// lifecycle lock; it reads the fire against that member and keeps what it
/// read.
struct InHandReader {
    read: Option<LaneFires>,
    /// The direct member reservation travels through to Core, after
    /// any private holder check under the identity lifecycle lock.
    intent: Option<MobExternalDeliveryIntent>,
    attempt: FireAttempt,
    schedule_id: meerkat::ScheduleId,
    occurrence_id: Option<meerkat::OccurrenceId>,
    mob_id: String,
    member: String,
    /// The handle of the member's mob, whose journal the record reads on.
    journal: MobHandle,
    admitted_before: Option<crate::private_owners::CreatesAdmitted>,
    /// Test builds only: the correlation id of the fire's delivery, by
    /// which a row tells the fire.
    #[cfg(test)]
    correlation_id: String,
    /// What the fire was read as, once it was read.
    read_as: std::sync::Mutex<Option<FireRead>>,
}

impl InHandReader {
    /// What the fire was read as, taken; `None` where the reader was not
    /// asked.
    fn read_as(&self) -> Option<FireRead> {
        self.read_as
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl crate::identity_first::runtime::DeliveryReader for InHandReader {
    fn internal_member_intent(&self) -> Option<&MobExternalDeliveryIntent> {
        self.intent.as_ref()
    }

    fn lets_through<'life0, 'async_trait>(
        &'life0 self,
        generation: Option<meerkat_mob::Generation>,
    ) -> BoxedSend<'async_trait, bool>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        self.lets_through_boxed(generation)
    }
}

/// The body of [`InHandReader`]'s delivery reader method.
///
/// The impl above carries no `#[async_trait]`: its async method is the
/// attribute's expansion written out, and hands its body on to the method
/// of the same name here. A body is boxed in a method without lifetime
/// bounds, so the proof that its future is `Send` is made once for the
/// crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl InHandReader {
    fn lets_through_boxed(
        &self,
        generation: Option<meerkat_mob::Generation>,
    ) -> BoxedSend<'_, bool> {
        Box::pin(async move {
            let fire = FireOfALane {
                attempt: self.attempt,
                schedule_id: &self.schedule_id,
                occurrence_id: self.occurrence_id.as_ref(),
            };
            let read = match (&self.read, generation) {
                (None, _) => FireRead::Deliver,
                (Some(guard), Some(generation)) => {
                    guard
                        .fires
                        .read_in_hand(
                            InHand {
                                generation,
                                journal: &self.journal,
                                admitted_before: self.admitted_before.clone(),
                            },
                            &fire,
                            &guard.schedules,
                            &self.mob_id,
                            &self.member,
                        )
                        .await
                }
                // Core binds the member to no session scope and tells no
                // generation: the fire is read against the member the roster
                // holds under the name.
                (Some(guard), None) => {
                    guard
                        .fires
                        .read(
                            self.attempt,
                            &guard.schedules,
                            &self.schedule_id,
                            self.occurrence_id.as_ref(),
                            &self.mob_id,
                            &self.member,
                        )
                        .await
                }
            };
            let through = matches!(read, FireRead::Deliver);
            #[cfg(test)]
            if through && let Some(guard) = &self.read {
                guard
                    .fires
                    .read_in_hand_in_tests(&self.correlation_id)
                    .await;
            }
            *self
                .read_as
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(read);
            through
        })
    }
}

/// What becomes of a fire addressed to a member by its name
/// ([`EndedHolderFires::read`]).
enum FireRead {
    /// The record shows no ended private member held the name when the
    /// schedule was made: the fire is delivered as before.
    Deliver,
    /// The record cannot say who held the name then: the fire is not
    /// delivered and the schedule is kept as it is. With the sentence the
    /// occurrence's record carries.
    Kept(String),
    /// The record shows that a member private to a person held the name
    /// then and has ended since: the fire is not delivered, and the
    /// schedule was asked to be deleted. With the sentence the occurrence's
    /// record carries.
    Ended(String),
    /// A wake only ([`FireAttempt::ExpiryWake`]): the record cannot say who
    /// held the name and nothing it will read later says more. The wake is
    /// not delivered and is not to be asked for again. A fire is never
    /// answered so: it is kept, and ends when its claim lapses.
    Refused(String),
}

/// A schedule mob host behind [`EndedHolderFires`].
struct EndedHolderGuardedMobHost {
    inner: Arc<dyn SurfaceScheduleMobHost>,
    fires: EndedHolderFires,
    schedules: ScheduleService,
}

impl EndedHolderGuardedMobHost {
    /// What an attempt (`attempt`: the fire, or a redelivery) at
    /// `occurrence`, addressed to the member `member` of the mob `mob_id`
    /// by name, is answered with instead of its delivery, when nothing is
    /// delivered ([`EndedHolderFires`]); `None` lets it through. An attempt
    /// that is kept is answered as a deferred delivery. A kept fire is
    /// asked again under its claim while the occurrence's misfire window is
    /// open, and each ask is read here anew; one still kept when the window
    /// closes ends when its claim lapses, misfired under the default
    /// misfire policy. A kept redelivery of an admitted fire is claimed
    /// again for as long as the occurrence's own lifecycle admits a
    /// reclaim (inside the misfire window, and a bounded number of attempts
    /// past it), and each such claim is read here anew.
    /// An attempt at an ended private member's schedule ends as a delivery
    /// whose target is missing.
    async fn not_delivered(
        &self,
        attempt: FireAttempt,
        occurrence: &meerkat::Occurrence,
        delivery_identity: &meerkat::ScheduleDeliveryIdentity,
        mob_id: &str,
        member: &str,
    ) -> Option<Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>> {
        match self
            .fires
            .read(
                attempt,
                &self.schedules,
                &occurrence.schedule_id,
                Some(&occurrence.occurrence_id),
                mob_id,
                member,
            )
            .await
        {
            FireRead::Deliver => None,
            // The read answers no fire as refused; were it to, the fire
            // is kept, as where the record cannot say.
            FireRead::Kept(detail) | FireRead::Refused(detail) => {
                Some(Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                    detail,
                }))
            }
            FireRead::Ended(detail) => Some(Ok(immediate_delivery_failure(
                occurrence,
                detail,
                meerkat::DeliveryFailureReason::TargetMissing,
                Some(delivery_identity.correlation_id.clone()),
                None,
            ))),
        }
    }

    /// Test builds only: the fire `fire` (the correlation id of its
    /// delivery) was read by this guard and let through, and the wrapped
    /// host has not been asked for its delivery yet. A row can have one such
    /// fire stand still here
    /// ([`crate::private_owners::PrivateOwners::stand_the_next_fire_let_through_still_in_tests`]).
    #[cfg(test)]
    async fn let_through_in_tests(&self, fire: &str) {
        if let Some(owners) = self.fires.owners.upgrade() {
            owners
                .a_fire_is_let_through_in_tests(fire.to_string())
                .await;
        }
    }

    /// Test builds only: the wrapped host has answered the delivery asked
    /// for the fire `fire` after this guard let it through. A row that had
    /// the fire stand still is told
    /// ([`crate::private_owners::PrivateOwners::the_fire_that_stood_still_is_answered_in_tests`]).
    #[cfg(test)]
    fn answered_in_tests(&self, fire: &str) {
        if let Some(owners) = self.fires.owners.upgrade() {
            owners.a_fire_let_through_is_answered_in_tests(fire);
        }
    }
}

/// Test builds only: the fires a delivery lane delivered to a member, by
/// the correlation id of their delivery
/// ([`InternalDeliveryScheduleMobHost::deliver_on_internal_lane`]). A row
/// reads here whether a lane delivered a fire, where the member's model
/// request would only show it later.
#[cfg(test)]
static LANE_DELIVERIES_IN_TESTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Test builds only: a lane delivered the fire `fire` to a member.
#[cfg(test)]
fn note_a_lane_delivery_in_tests(fire: &str) {
    LANE_DELIVERIES_IN_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(fire.to_string());
}

/// Test builds only: whether a lane delivered the fire `fire` to a member.
#[cfg(test)]
pub(crate) fn a_lane_delivered_in_tests(fire: &str) -> bool {
    LANE_DELIVERIES_IN_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|delivered| delivered == fire)
}

/// Test builds only: the fires of Console callers' scheduled sends the
/// Console's send path accepted, by their occurrence's id
/// ([`EndedHolderGuardedRunnables`]). A row reads here whether the Console
/// took a send for a fire, where the member's model request would only show
/// it later.
#[cfg(test)]
static CONSOLE_SENDS_IN_TESTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Test builds only: whether the Console's send path accepted the send of
/// the fire `fire` (its occurrence's id).
#[cfg(test)]
pub(crate) fn the_console_accepted_a_send_in_tests(fire: &str) -> bool {
    CONSOLE_SENDS_IN_TESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|accepted| accepted == fire)
}

/// The Console callers' scheduled sends behind [`EndedHolderFires`]: a
/// Console send is addressed to an agent by its name too
/// ([`crate::console_schedules::ConsoleScheduledSend`]), and its fire is a
/// send by its sender to whichever member holds the name now.
///
/// A fire of a send that was defined for a member private to a person that
/// has ended since is not sent, and its schedule is deleted. A fire the
/// record cannot decide is not sent and its schedule is kept; a host
/// runnable's fire has no deferred answer, so that occurrence ends as
/// failed with the reason, and the schedule's next occurrence is read
/// anew. A record whose first reads are on their first attempt is waited
/// for first, [`crate::private_owners::FIRST_READ_WAIT`] at most, as a
/// Console request waits for it. Every other runnable, and a send that
/// cannot be read, goes on as before.
struct EndedHolderGuardedRunnables {
    inner: Arc<dyn ScheduleRunnableHost>,
    fires: EndedHolderFires,
    schedules: ScheduleService,
}

impl ScheduleRunnableHost for EndedHolderGuardedRunnables {
    fn probe_runnable(&self, runnable: &HostRunnableName) -> meerkat::RunnableProbe {
        self.inner.probe_runnable(runnable)
    }

    fn run_occurrence<'life0, 'async_trait>(
        &'life0 self,
        invocation: HostRunnableInvocation,
    ) -> BoxedSend<'async_trait, Result<HostRunnableOutcome, HostRunnableError>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        self.run_occurrence_boxed(invocation)
    }
}

/// The body of [`EndedHolderGuardedRunnables`]'s schedule runnable host method.
///
/// The impl above carries no `#[async_trait]`: its async method is the
/// attribute's expansion written out, and hands its body on to the method
/// of the same name here. A body is boxed in a method without lifetime
/// bounds, so the proof that its future is `Send` is made once for the
/// crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl EndedHolderGuardedRunnables {
    fn run_occurrence_boxed(
        &self,
        invocation: HostRunnableInvocation,
    ) -> BoxedSend<'_, Result<HostRunnableOutcome, HostRunnableError>> {
        Box::pin(async move {
            let send = (invocation.runnable.as_str()
                == crate::console_schedules::CONSOLE_SCHEDULE_RUNNABLE)
                .then_some(invocation.params.as_deref())
                .flatten()
                .and_then(|params| {
                    crate::console_schedules::ConsoleScheduledSend::from_params(params.get())
                });
            if let Some(send) = send {
                if let Some(owners) = self.fires.owners.upgrade() {
                    owners
                        .first_attempts_settled(crate::private_owners::FIRST_READ_WAIT)
                        .await;
                }
                let mob_id = send.mob(&self.fires.default_mob);
                match self
                    .fires
                    .read(
                        FireAttempt::Fire,
                        &self.schedules,
                        &invocation.schedule_id,
                        Some(&invocation.occurrence_id),
                        mob_id.as_str(),
                        &send.identity,
                    )
                    .await
                {
                    FireRead::Deliver => {}
                    FireRead::Kept(detail)
                    | FireRead::Ended(detail)
                    | FireRead::Refused(detail) => {
                        return Err(HostRunnableError::Failed { detail });
                    }
                }
                // Test builds only: a row can have the fire stand still here,
                // read and let through and not yet handed to the Console's send
                // path, and reads what the Console answered.
                #[cfg(test)]
                {
                    return self.run_let_through_in_tests(invocation).await;
                }
            }
            self.inner.run_occurrence(invocation).await
        })
    }
}

#[cfg(test)]
impl EndedHolderGuardedRunnables {
    /// Test builds only: the run of a Console send's fire that this guard
    /// read and let through. A row can have one such fire stand still
    /// before the wrapped host is asked
    /// ([`crate::private_owners::PrivateOwners::stand_the_next_fire_let_through_still_in_tests`]),
    /// by the id of its occurrence; a send the wrapped host accepted is
    /// noted ([`the_console_accepted_a_send_in_tests`]), and the row is told
    /// once the wrapped host has answered
    /// ([`crate::private_owners::PrivateOwners::the_fire_that_stood_still_is_answered_in_tests`]).
    async fn run_let_through_in_tests(
        &self,
        invocation: HostRunnableInvocation,
    ) -> Result<HostRunnableOutcome, HostRunnableError> {
        let fire = invocation.occurrence_id.to_string();
        let owners = self.fires.owners.upgrade();
        if let Some(owners) = owners.as_ref() {
            owners.a_fire_is_let_through_in_tests(fire.clone()).await;
        }
        let answer = self.inner.run_occurrence(invocation).await;
        if answer.is_ok() {
            CONSOLE_SENDS_IN_TESTS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(fire.clone());
        }
        if let Some(owners) = owners.as_ref() {
            owners.a_fire_let_through_is_answered_in_tests(&fire);
        }
        answer
    }
}

/// `runnable_host` behind [`EndedHolderFires`]
/// ([`EndedHolderGuardedRunnables`]).
pub(crate) fn guard_console_schedule_fires(
    runnable_host: Arc<dyn ScheduleRunnableHost>,
    fires: EndedHolderFires,
    schedules: ScheduleService,
) -> Arc<dyn ScheduleRunnableHost> {
    Arc::new(EndedHolderGuardedRunnables {
        inner: runnable_host,
        fires,
        schedules,
    })
}

/// `mob_host` behind [`EndedHolderFires`]
/// ([`EndedHolderGuardedMobHost`]).
pub(crate) fn guard_mob_schedule_fires(
    mob_host: Arc<dyn SurfaceScheduleMobHost>,
    fires: EndedHolderFires,
    schedules: ScheduleService,
) -> Arc<dyn SurfaceScheduleMobHost> {
    Arc::new(EndedHolderGuardedMobHost {
        inner: mob_host,
        fires,
        schedules,
    })
}

impl SurfaceScheduleMobHost for EndedHolderGuardedMobHost {
    fn probe_mob_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 MobTargetBinding,
    ) -> BoxedSend<'async_trait, Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.probe_mob_target_boxed(binding)
    }

    fn deliver_mob_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 MobTargetBinding,
    ) -> BoxedSend<'async_trait, Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_mob_target_boxed(occurrence, identity, binding)
    }

    fn probe_identity_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::TargetProbeOutcome>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.probe_identity_target_boxed(binding)
    }

    fn resolve_identity_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat_core::types::SessionId>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.resolve_identity_target_boxed(binding)
    }

    fn deliver_identity_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_identity_target_boxed(occurrence, delivery_identity, binding)
    }

    /// The same read as [`Self::deliver_mob_target`] and
    /// [`Self::deliver_identity_target`], by the target the occurrence
    /// names, and then the wrapped host's delivery with the fire's wake: a
    /// fire this guard lets through reaches the wrapped host with its wake,
    /// and one it keeps or ends reaches it by no delivery.
    fn deliver_owned_occurrence_with_wake<'life0, 'life1, 'life2, 'life3, 'life4, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        wake: &'life3 meerkat::surface::ScheduledWake<'life4>,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_owned_occurrence_with_wake_boxed(occurrence, delivery_identity, wake)
    }

    /// The wrapped host's own answer: this guard holds no mob, and who
    /// holds a mob is not what it reads.
    fn identity_holding<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobIdentityHolding>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.identity_holding_boxed(binding)
    }

    /// The wrapped host's own answer to which member of a mob a name
    /// names, with one judgment of this guard's on a member it names: an
    /// agent private to a person is no holder of work, whatever lane or
    /// host would deliver its wake
    /// ([`EndedHolderFires::a_holder_of_work`]). A wake for the member an
    /// answer names is then delivered by the member's id, and that
    /// delivery is read here as every delivery to a member is.
    fn member_named<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        mob_id: &'life1 str,
        name: &'life2 str,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobMemberNamed>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.member_named_boxed(mob_id, name)
    }

    /// The wrapped host's own answer to which member the id of a holder's
    /// member owner key names, judged as a name's is
    /// ([`Self::member_named`]); where the wrapped host states nothing for
    /// the key, the member the key's own id names is judged, since the
    /// delivery by the key would decide. A wake the answer lets through is
    /// then delivered by the key, and that delivery is read here as every
    /// delivery to a member is.
    fn member_keyed<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        mob_id: &'life1 str,
        member_id: &'life2 str,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobMemberNamed>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.member_keyed_boxed(mob_id, member_id)
    }

    /// A wake outside a fired occurrence is addressed to a member by name
    /// as a fire is, and its words name the schedule it is about. It is
    /// read as a fire is, by that schedule, before the wrapped host is
    /// asked ([`FireAttempt::ExpiryWake`]): a wake the record lets through
    /// reaches the wrapped host; one the record cannot decide yet is
    /// deferred, so it is asked for again; one the record will never be
    /// able to decide is refused for good, so it is not asked for again;
    /// one whose schedule was made for a member
    /// private to a person that has ended is answered as ended, and the
    /// wrapped host is asked for nothing.
    ///
    /// The caller resolves an identity to a session itself only where this
    /// answer says that no mob host owns it
    /// ([`Self::resolve_identity_target`], handed on unread), so this read
    /// stands before that route as well.
    fn deliver_identity_wake<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        schedule_id: &'life1 meerkat::ScheduleId,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::surface::IdentityWakeDelivery>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_identity_wake_boxed(schedule_id, delivery_identity, binding)
    }

    /// The redelivery of a mob target whose earlier attempt recorded its
    /// dispatch, as the wrapped host answers it.
    ///
    /// Every kind of redelivery is read first as a fire is
    /// ([`Self::not_delivered`]), a kind this build does not know included
    /// ([`FireAttempt::of_redelivery`]): an admitted one is delivered again
    /// to the name as it is held now, and the admission it replays is
    /// deduplicated only within the session that took it, so a later
    /// holder's session would admit it fresh.
    ///
    /// One kind is handed on unread: a late redelivery nothing proves was
    /// admitted. That rests on what the hosts under this guard do with it,
    /// not on the kind alone. The lanes ([`InternalDeliveryScheduleMobHost`],
    /// [`HostMobsInternalDelivery`]) keep every member message and every
    /// plain prompt of the launch mob and of a mob the host serves, and
    /// never submit a late one. A direct send can read its mob's receipt
    /// even if that loads the mob. What they hand on for those mobs is refused by
    /// the host they wrap before any delivery, or is a form no redelivery
    /// drives. So no later holder of a name this guard reads is reached,
    /// and the guard itself reads nothing. A form
    /// of member send that a lane came to hand on would reach the wrapped
    /// host late and unread: such a form needs the read here.
    fn deliver_existing_mob_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 MobTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<
        'async_trait,
        Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_existing_mob_target_boxed(occurrence, identity, binding, existing)
    }

    /// The same for an identity target
    /// ([`Self::deliver_existing_mob_target`]).
    fn deliver_existing_identity_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_existing_identity_target_boxed(
            occurrence,
            delivery_identity,
            binding,
            existing,
        )
    }
}

/// The bodies of [`EndedHolderGuardedMobHost`]'s schedule host methods.
///
/// The impl above carries no `#[async_trait]`: each of its methods is the
/// attribute's expansion written out, and hands its body on to the method
/// of the same name here. A body is boxed in a method without lifetime
/// bounds, so the proof that its future is `Send` is made once for the
/// crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl EndedHolderGuardedMobHost {
    fn probe_mob_target_boxed<'a>(
        &'a self,
        binding: &'a MobTargetBinding,
    ) -> BoxedSend<'a, Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError>> {
        Box::pin(async move { self.inner.probe_mob_target(binding).await })
    }

    fn deliver_mob_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a MobTargetBinding,
    ) -> BoxedSend<'a, Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            if let Some((mob_id, member)) = EndedHolderFires::named_by_mob_target(binding)
                && let Some(answer) = self
                    .not_delivered(FireAttempt::Fire, occurrence, identity, &mob_id, &member)
                    .await
            {
                return answer;
            }
            #[cfg(test)]
            {
                self.let_through_in_tests(&identity.correlation_id).await;
            }
            let answer = self
                .inner
                .deliver_mob_target(occurrence, identity, binding)
                .await;
            #[cfg(test)]
            {
                self.answered_in_tests(&identity.correlation_id);
            }
            answer
        })
    }

    fn probe_identity_target_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::TargetProbeOutcome>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move { self.inner.probe_identity_target(binding).await })
    }

    fn resolve_identity_target_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat_core::types::SessionId>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move { self.inner.resolve_identity_target(binding).await })
    }

    fn deliver_identity_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            let (mob_id, member) = self.fires.named_by_identity(binding);
            if let Some(answer) = self
                .not_delivered(
                    FireAttempt::Fire,
                    occurrence,
                    delivery_identity,
                    &mob_id,
                    &member,
                )
                .await
            {
                return answer.map(Some);
            }
            #[cfg(test)]
            {
                self.let_through_in_tests(&delivery_identity.correlation_id)
                    .await;
            }
            let answer = self
                .inner
                .deliver_identity_target(occurrence, delivery_identity, binding)
                .await;
            #[cfg(test)]
            {
                self.answered_in_tests(&delivery_identity.correlation_id);
            }
            answer
        })
    }

    fn deliver_owned_occurrence_with_wake_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        wake: &'a meerkat::surface::ScheduledWake<'a>,
    ) -> BoxedSend<'a, Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            let named = match &occurrence.target_snapshot {
                TargetBinding::Mob(binding) => EndedHolderFires::named_by_mob_target(binding),
                TargetBinding::Identity(binding) => Some(self.fires.named_by_identity(binding)),
                TargetBinding::Session(_) | TargetBinding::HostRunnable(_) => None,
            };
            if let Some((mob_id, member)) = named
                && let Some(answer) = self
                    .not_delivered(
                        FireAttempt::Fire,
                        occurrence,
                        delivery_identity,
                        &mob_id,
                        &member,
                    )
                    .await
            {
                return answer.map(Some);
            }
            #[cfg(test)]
            {
                self.let_through_in_tests(&delivery_identity.correlation_id)
                    .await;
            }
            let answer = self
                .inner
                .deliver_owned_occurrence_with_wake(occurrence, delivery_identity, wake)
                .await;
            #[cfg(test)]
            {
                self.answered_in_tests(&delivery_identity.correlation_id);
            }
            answer
        })
    }

    fn identity_holding_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, meerkat::surface::MobIdentityHolding> {
        Box::pin(async move { self.inner.identity_holding(binding).await })
    }

    fn member_named_boxed<'a>(
        &'a self,
        mob_id: &'a str,
        name: &'a str,
    ) -> BoxedSend<'a, meerkat::surface::MobMemberNamed> {
        Box::pin(async move {
            let answered = self.inner.member_named(mob_id, name).await;
            self.fires
                .a_holder_of_work(mob_id, name, false, answered)
                .await
        })
    }

    fn member_keyed_boxed<'a>(
        &'a self,
        mob_id: &'a str,
        member_id: &'a str,
    ) -> BoxedSend<'a, meerkat::surface::MobMemberNamed> {
        Box::pin(async move {
            let answered = self.inner.member_keyed(mob_id, member_id).await;
            self.fires
                .a_holder_of_work(mob_id, member_id, true, answered)
                .await
        })
    }

    fn deliver_identity_wake_boxed<'a>(
        &'a self,
        schedule_id: &'a meerkat::ScheduleId,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'a,
        Result<Option<meerkat::surface::IdentityWakeDelivery>, meerkat::ScheduleDomainError>,
    > {
        Box::pin(async move {
            let (mob_id, member) = self.fires.named_by_identity(binding);
            match self
                .fires
                .read(
                    FireAttempt::ExpiryWake,
                    &self.schedules,
                    schedule_id,
                    None,
                    &mob_id,
                    &member,
                )
                .await
            {
                FireRead::Deliver => {
                    #[cfg(test)]
                    {
                        self.let_through_in_tests(&delivery_identity.correlation_id)
                            .await;
                    }
                    let answer = self
                        .inner
                        .deliver_identity_wake(schedule_id, delivery_identity, binding)
                        .await;
                    #[cfg(test)]
                    {
                        self.answered_in_tests(&delivery_identity.correlation_id);
                    }
                    answer
                }
                FireRead::Kept(detail) => {
                    Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail })
                }
                FireRead::Ended(detail) => {
                    Ok(Some(meerkat::surface::IdentityWakeDelivery::ended(detail)))
                }
                FireRead::Refused(detail) => Ok(Some(
                    meerkat::surface::IdentityWakeDelivery::refused(detail),
                )),
            }
        })
    }

    fn deliver_existing_mob_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a MobTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<'a, Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            if let Some(attempt) = FireAttempt::of_redelivery(existing)
                && let Some((mob_id, member)) = EndedHolderFires::named_by_mob_target(binding)
                && let Some(answer) = self
                    .not_delivered(attempt, occurrence, identity, &mob_id, &member)
                    .await
            {
                return answer.map(meerkat::ExistingDeliveryAnswer::Dispatch);
            }
            self.inner
                .deliver_existing_mob_target(occurrence, identity, binding, existing)
                .await
        })
    }

    fn deliver_existing_identity_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<'a, Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            if let Some(attempt) = FireAttempt::of_redelivery(existing) {
                let (mob_id, member) = self.fires.named_by_identity(binding);
                if let Some(answer) = self
                    .not_delivered(attempt, occurrence, delivery_identity, &mob_id, &member)
                    .await
                {
                    return answer
                        .map(|dispatch| Some(meerkat::ExistingDeliveryAnswer::Dispatch(dispatch)));
                }
            }
            self.inner
                .deliver_existing_identity_target(occurrence, delivery_identity, binding, existing)
                .await
        })
    }
}

/// Two rules keep a schedule off an agent's schedule tools: its list leaves
/// the schedule out, and every verb naming it by id answers as for an id no
/// schedule holds.
///
/// A schedule aimed at a member private to a person is hidden from every
/// agent not private to that person (an agent whose turn no member's
/// session makes is private to no one).
///
/// A schedule aimed at a member whose person is not known is hidden from
/// every caller, a host's own session included: the launch's record of
/// whose its members are has not read the member's mob (the mob was not
/// loaded since the process started, or its read is still owed) and no
/// roster holds the member. No mob is loaded to answer. So until a mob of
/// the host beside the launch's own is first loaded, no agent's schedule
/// tools show or change a schedule aimed at its members. The launch's own
/// mob is never read so. A schedule aimed at the session of a member is
/// judged as one aimed at the member: for a session no loaded mob's roster
/// holds, the member is the one the session's stored record names, read
/// without a load, so the schedule stays its person's, and stays off every
/// caller's tools where that person is not known, while the member's mob
/// is not loaded.
///
/// On a host that serves several mobs, a schedule that names a mob is
/// hidden from an agent whose turn is a member of another mob: an agent's
/// schedule tools show its own mob's schedules. The mob a schedule names is
/// the mob of its member, flow or helper target, of the member its identity
/// target names, or of the announcement source it runs; a session target
/// names the mob of the member that holds the session, where a roster
/// knows it. A schedule that names no mob is the default mob's: an identity
/// target that gives a name alone, a session no roster knows, and a host
/// runnable that names no mob are hidden from an agent of every other mob.
/// While the tools do not know the host's default mob such a schedule is no
/// mob's, and it is hidden from every mob's agents. A caller whose turn no
/// member's session makes (a host's own session) sees as it did.
///
/// While the mobs cannot be read (the adopted mob state is gone, or it or
/// its mobs cannot be read), which mob's member makes a turn or holds a
/// session is not known, and every schedule is hidden from that call: a
/// caller is taken for a host's own session only when the mobs were read
/// and no member holds its session. The caller is read first, so the same
/// answer for a session target's holder arises only when the mobs stop
/// being readable between the two reads of one call.
///
/// While the mob state knows a mob whose roster was not read (a managed
/// mob whose handle is withheld while it is asked whether it is idle, a
/// mob that is not loaded, one held before activation, a quarantined one),
/// a session found in no roster is not placed: a member of that mob may
/// hold it. A schedule that names such a session is hidden from every
/// member's tools, and a host's own session still sees it. A caller found
/// in no roster is shown no schedule while a managed mob's handle is
/// withheld, a host's own session too, because a member of that mob can be
/// in a turn; a mob that has no actor takes no schedule off a caller's
/// tools. A managed mob whose destroy was admitted is not read any more
/// and counts for neither. The rule for a mob that has no actor rests on
/// a member's session taking a turn only through its mob, which loads it:
/// a host that also gives a member's session a turn by its session id,
/// beside its mob set, while the mob is not loaded is outside it.
#[async_trait]
impl crate::console_schedules::AgentScheduleAudience for ScheduleMobTargetRegistry {
    async fn hides(
        &self,
        schedule: &meerkat::Schedule,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        match self.target_person(&schedule.target).await {
            // A member whose person is not known: the schedule is shown to
            // no caller, a host's own session included.
            TargetPerson::NotKnown => return true,
            TargetPerson::Private(owner) => {
                if self.caller_private_owner(context).await.as_deref() != Some(owner.as_str()) {
                    return true;
                }
            }
            TargetPerson::NoOne => {}
        }
        // A turn no session makes is a host's own call.
        let Some(caller) = context.origin_session_id() else {
            return false;
        };
        let callers_mob = match self.audience_session(&caller.to_string()).await {
            AudienceSession::Member(mob_id) => mob_id,
            AudienceSession::NoMember => return false,
            // Found in no roster while a mob was not read: a member of a
            // managed mob whose handle is withheld can make this turn, so
            // nothing is shown for that time. A mob that has no actor makes
            // no turn: the caller is a host's own session.
            AudienceSession::NotPlaced { handle_withheld } => return handle_withheld,
            AudienceSession::Unreadable => return true,
        };
        // The timer of a work item wait and the carrier of its wakes are
        // the host's own schedules: both are hidden from every member, a
        // member of the wait's own mob included, so no member's schedule
        // tools list them and no gate lets a member read or change one.
        if is_work_wait_host_schedule(schedule) {
            return true;
        }
        let named = match target_mob(schedule) {
            Some(named) => Some(named),
            None => match &schedule.target {
                TargetBinding::Session(session) => match session_target_session(session) {
                    Some(session_id) => match self.audience_session(&session_id).await {
                        AudienceSession::Member(mob_id) => Some(mob_id),
                        AudienceSession::NoMember => None,
                        // Whose the session is is not known: it is not the
                        // default mob's to show, nor the caller's mob's.
                        AudienceSession::NotPlaced { .. } | AudienceSession::Unreadable => {
                            return true;
                        }
                    },
                    None => None,
                },
                _ => None,
            },
        };
        match named {
            Some(named) => named != callers_mob,
            // A schedule that names no mob is the default mob's, and no
            // mob's while the default mob is not known.
            None => self
                .default_mob()
                .is_none_or(|default_mob| default_mob.mob_id().as_str() != callers_mob),
        }
    }

    /// The target of `schedule` names the calling agent where it names
    /// exactly the member that holds the call's session
    /// ([`Self::target_names_member`]): a member target of it, an identity
    /// target naming it, or a session target naming its session. A call no
    /// member's session makes is named by no target here.
    async fn targets_the_caller(
        &self,
        schedule: &meerkat::Schedule,
        context: &meerkat_core::ToolDispatchContext,
    ) -> bool {
        match self.calling_member(context).await {
            Some((mob_id, member)) => {
                self.target_names_member(&schedule.target, &mob_id, &member)
                    .await
            }
            None => false,
        }
    }
}

/// The mob and member a bridge session belongs to in `state`'s mobs.
async fn bridge_session_member(state: &MobMcpState, session_id: &str) -> Option<(String, String)> {
    let parsed_session_id = meerkat::SessionId::parse(session_id).ok()?;
    let handles = state.mob_handles_snapshot().await.ok()?;
    session_among_rosters(roster_reads(&handles, &parsed_session_id).await).0
}

pub struct AttachedScheduleTools {
    pub service: ScheduleService,
    pub mob_target_registry: ScheduleMobTargetRegistry,
    /// Firing-host liveness the write gate consults (Bug C stopgap: no store
    /// may accept a firing-intent write that no driver drains). Gateway
    /// compositions start this `pending` and [`ScheduleFiringHostBinding::bind`]
    /// it once their in-process host spawns; the caller-injected store seam
    /// starts it `external_driver` because firing responsibility rides with
    /// the injector and meta must not rule on a store it does not own.
    pub firing_host_binding: ScheduleFiringHostBinding,
}

/// Shared firing state between a schedule-tools attachment and the firing
/// host that drains its store.
///
/// Bug C (2026-07-08) was a schedule write accepted into a store no driver
/// read: 30 occurrences rotted silently while healthz stayed green. The
/// meta-side stopgap turns that class into a typed refusal at write time:
/// firing-intent tool verbs (`create`, `update`, `resume`) refuse while the
/// binding is `pending`. Reads and rot-reducing verbs (`pause`, `delete`,
/// `get`, `list`, `occurrences`) always pass.
///
/// A candidate launch quiesces the binding instead. It runs no firing host and
/// boots against the state its promoted, authoritative boot adopts, so a
/// schedule change it accepted would land in that state without any authority
/// to make it: every mutating verb (`create`, `update`, `resume`, `pause`,
/// `delete`) refuses, and only reads pass.
#[derive(Clone)]
pub struct ScheduleFiringHostBinding(Arc<std::sync::atomic::AtomicU8>);

const FIRING_HOST_PENDING: u8 = 0;
const FIRING_HOST_BOUND: u8 = 1;
const FIRING_HOST_QUIESCED_CANDIDATE: u8 = 2;

impl ScheduleFiringHostBinding {
    /// An in-process firing host is expected but has not spawned yet.
    /// Firing-intent writes refuse until [`Self::bind`] is called.
    pub fn pending_in_process_host() -> Self {
        Self(Arc::new(std::sync::atomic::AtomicU8::new(
            FIRING_HOST_PENDING,
        )))
    }

    /// The store's driver lives outside this process (caller-injected store,
    /// library mode). Never gates: whether that driver exists is the
    /// injector's ruling to make, not meta's.
    pub fn external_driver() -> Self {
        Self(Arc::new(std::sync::atomic::AtomicU8::new(
            FIRING_HOST_BOUND,
        )))
    }

    /// Record that a firing host now drains the store. A quiesced candidate
    /// binding stays quiesced: a candidate never becomes its store's executor.
    pub fn bind(&self) {
        let _ = self.0.compare_exchange(
            FIRING_HOST_PENDING,
            FIRING_HOST_BOUND,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        );
    }

    /// Record that this attachment belongs to a candidate launch, which takes
    /// no firing authority over its store. It holds for the process:
    /// promotion is a fresh authoritative boot, never an in-process switch.
    pub(crate) fn quiesce_for_candidate(&self) {
        self.0.store(
            FIRING_HOST_QUIESCED_CANDIDATE,
            std::sync::atomic::Ordering::Release,
        );
    }

    pub fn is_bound(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) == FIRING_HOST_BOUND
    }

    /// Whether a candidate launch quiesced this binding.
    pub(crate) fn is_quiesced_candidate(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire) == FIRING_HOST_QUIESCED_CANDIDATE
    }
}

/// Schedule tool verbs that create or revive firing intent. These are the
/// writes that rot when no driver drains the store; everything else either
/// reads or reduces rot.
const FIRING_INTENT_SCHEDULE_TOOLS: &[&str] = &[
    "meerkat_schedule_create",
    "meerkat_schedule_update",
    "meerkat_schedule_resume",
];

/// Every schedule tool verb that changes durable schedule state. A candidate
/// launch refuses all of them; `get`, `list` and `occurrences` read.
const MUTATING_SCHEDULE_TOOLS: &[&str] = &[
    "meerkat_schedule_create",
    "meerkat_schedule_update",
    "meerkat_schedule_resume",
    "meerkat_schedule_pause",
    "meerkat_schedule_delete",
];

/// Write gate over the schedule tool dispatcher: firing-intent verbs refuse
/// typed while no firing host is bound to the target store, and every
/// mutating verb refuses on a candidate launch.
struct FiringHostGatedScheduleTools {
    inner: Arc<dyn meerkat_core::AgentToolDispatcher>,
    binding: ScheduleFiringHostBinding,
}

impl FiringHostGatedScheduleTools {
    fn refusal(&self, name: &str) -> Option<meerkat_core::ToolError> {
        if self.binding.is_quiesced_candidate() {
            if !MUTATING_SCHEDULE_TOOLS.contains(&name) {
                return None;
            }
            return Some(meerkat_core::ToolError::execution_failed(format!(
                "{name} refused: this gateway is a candidate launch, which takes no firing \
                 authority over the schedule store and changes no durable schedule. Schedule \
                 changes belong to the authoritative gateway. Get, list, and occurrences \
                 remain available."
            )));
        }
        if !FIRING_INTENT_SCHEDULE_TOOLS.contains(&name) || self.binding.is_bound() {
            return None;
        }
        Some(meerkat_core::ToolError::execution_failed(format!(
            "{name} refused: no schedule firing host is bound to this store, so the \
             schedule would be accepted durably and then never fire (this gateway \
             is running without its schedule host - ephemeral mode or a failed \
             host spawn). Reads, pause, and delete remain available."
        )))
    }
}

#[async_trait]
impl meerkat_core::AgentToolDispatcher for FiringHostGatedScheduleTools {
    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<meerkat_core::service::MobToolAuthorityContext>>>,
    ) {
        self.inner.bind_session_mob_tool_authority(authority);
    }

    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        self.inner.tools()
    }

    /// The gate refuses calls at dispatch time; it advertises the inner
    /// surface unchanged, so the inner catalog declarations are forwarded
    /// verbatim rather than downgraded to the non-exact trait default.
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner.tool_catalog()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if let Some(refusal) = self.refusal(call.name) {
            return Err(refusal);
        }
        self.inner.dispatch(call).await
    }

    async fn dispatch_with_context(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if let Some(refusal) = self.refusal(call.name) {
            return Err(refusal);
        }
        // Forward AS the context entry point — the trait default drops the
        // ToolDispatchContext (verified witness-loss class, see tool_compose).
        self.inner.dispatch_with_context(call, context).await
    }
}

type MobSessionResolver =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = MobSessionResolution> + Send>> + Send + Sync>;

/// A rewrite candidate met a stopped mob state.
struct MobStateStopped;

struct MobIdentityScheduleToolDispatcher {
    inner: Arc<dyn meerkat_core::AgentToolDispatcher>,
    resolve_mob_session: MobSessionResolver,
    /// The registry that tells who a target member and the calling agent are
    /// private to, and the service whose schedule an update changes; `None`
    /// judges no target.
    reach: Option<(ScheduleMobTargetRegistry, ScheduleService)>,
}

/// The session a session target names: the one an exact or resumable
/// target names, or the one a materialize-on-demand target is bound to.
pub(crate) fn session_target_session(session: &SessionTargetBinding) -> Option<String> {
    match session {
        SessionTargetBinding::ExactSession { session_id, .. }
        | SessionTargetBinding::ResumableSession { session_id, .. } => Some(session_id.to_string()),
        SessionTargetBinding::MaterializeOnDemandSession {
            bound_session_id, ..
        } => bound_session_id.as_ref().map(ToString::to_string),
    }
}

/// The policy denial code of a schedule a member private to a person writes
/// for, or changes on, another member than itself.
const PRIVATE_MEMBER_SCHEDULE_TARGET: &str = "private_member_schedule_target";

/// The schedule target a create or update writes, when it writes one that
/// parses. An unparseable target is the schedule service's to refuse.
fn written_target(args: &Value) -> Option<TargetBinding> {
    args.get("target")
        .and_then(|target| serde_json::from_value::<TargetBinding>(target.clone()).ok())
}

/// The policy denial code of a schedule that would point at an archived
/// agent: the kind a delivery to an archived agent is refused with.
const ARCHIVED_SCHEDULE_TARGET: &str = "identity_archived";

/// Why a schedule create or update is refused for its target, if it is: by
/// the calling member's reach ([`private_target_refusal`]), else because
/// the schedule would point at an archived agent
/// ([`archived_target_refusal`]).
///
/// An archived agent out of the writing member's reach answers as every
/// target out of its reach does ([`meerkat::schedule_target_not_a_peer`]),
/// so the refusal does not say that a name it cannot reach is an archived
/// agent. A member that could reach the agent, and a call of no member's
/// turn, are told it is archived.
async fn schedule_target_refusal(
    registry: &ScheduleMobTargetRegistry,
    service: &ScheduleService,
    name: &str,
    args: &Value,
    context: &meerkat_core::ToolDispatchContext,
) -> Option<meerkat_core::ToolError> {
    if let Some(refusal) = private_target_refusal(registry, service, name, args, context).await {
        return Some(refusal);
    }
    let archived = archived_target_refusal(registry, service, name, args).await?;
    if let Some(writer) = context.origin_session_id()
        && let Some(target) = target_after(service, name, args).await
        && registry.judge_schedule_write(writer, &target).await
            == meerkat::ScheduleWriteVerdict::OutOfReach
    {
        return Some(meerkat::schedule_target_not_a_peer(name));
    }
    Some(archived)
}

/// The target a schedule has after a create or update: the one the call
/// writes, when it writes one that parses, else, for an update, the one
/// the schedule holds.
async fn target_after(
    service: &ScheduleService,
    name: &str,
    args: &Value,
) -> Option<TargetBinding> {
    match written_target(args) {
        Some(target) => Some(target),
        None if name == "meerkat_schedule_update" => {
            let schedule_id = args
                .get("schedule_id")
                .and_then(Value::as_str)
                .and_then(|raw| meerkat::ScheduleId::parse(raw).ok())?;
            Some(service.get(&schedule_id).await.ok()?.target)
        }
        None => None,
    }
}

/// Why a schedule create or update is refused because the schedule would
/// point at an archived agent, if it is. The target a schedule has after
/// the call is the one the call writes, else, for an update, the one the
/// schedule holds: when it names an agent Core holds archived (a member
/// target or an identity target; Core's entry of the name is read at the
/// call), the call is refused as a policy denial
/// ([`ARCHIVED_SCHEDULE_TARGET`]). An archive pauses its agent's schedules,
/// and nothing would pause one pointed at the agent afterwards. A pause, a
/// resume and a delete of the agent's schedules stay, and so does an update
/// that moves a schedule to another agent. An entry Core could not read
/// refuses the call as temporarily unavailable: it is never read as "not
/// archived".
async fn archived_target_refusal(
    registry: &ScheduleMobTargetRegistry,
    service: &ScheduleService,
    name: &str,
    args: &Value,
) -> Option<meerkat_core::ToolError> {
    let target = target_after(service, name, args).await?;
    match registry.archived_target(&target) {
        Ok(None) => None,
        Ok(Some(agent)) => Some(meerkat_core::ToolError::policy_denied(
            meerkat_core::ToolConsequenceDenial::new(
                ARCHIVED_SCHEDULE_TARGET,
                format!(
                    "{name} refused: {agent} is archived and takes no deliveries until it is \
                     unarchived. No schedule is created for it or changed while it is archived; \
                     its schedules can still be paused, resumed, deleted or moved to another agent"
                ),
            ),
        )),
        Err(error) => {
            tracing::warn!(
                %error,
                "whether a schedule's target is archived could not be read: the call is refused"
            );
            Some(meerkat_core::ToolError::unavailable(
                name,
                meerkat_core::ToolUnavailableReason::TemporarilyUnavailable,
            ))
        }
    }
}

/// Why a schedule create or update is refused for its target by the calling
/// member's reach, if it is.
///
/// A member private to a person (`caller` names it, with its owner) writes
/// only schedules aimed at itself, so nothing of that person's conversation
/// runs in another member's turns: the target a call writes, and for an
/// update the target of the schedule it changes, must name the member
/// itself, or the call is refused as a policy denial
/// ([`PRIVATE_MEMBER_SCHEDULE_TARGET`]). Any other caller's target that names
/// a member private to a person the caller is not private to is refused as
/// every target out of a writer's reach is
/// ([`meerkat::schedule_target_not_a_peer`]): the same code and the same
/// sentence a name no member holds gets, so the refusal does not say that
/// the name is somebody's private member. A target that names a member
/// whose person is not known
/// ([`ScheduleMobTargetRegistry::target_person_not_known`]) is refused the
/// same way, whoever the caller is: no mob is loaded to learn whose the
/// member is.
async fn private_target_refusal(
    registry: &ScheduleMobTargetRegistry,
    service: &ScheduleService,
    name: &str,
    args: &Value,
    context: &meerkat_core::ToolDispatchContext,
) -> Option<meerkat_core::ToolError> {
    let target = written_target(args);
    let caller = registry.calling_member(context).await;
    let caller_owner = match &caller {
        Some((mob_id, member)) => registry.member_private_owner(Some(mob_id), member).await,
        None => None,
    };
    if let (Some((mob_id, member)), Some(_)) = (&caller, &caller_owner) {
        let mut aimed_elsewhere = match &target {
            Some(target) => !registry.target_names_member(target, mob_id, member).await,
            None => false,
        };
        if !aimed_elsewhere
            && name == "meerkat_schedule_update"
            && let Some(schedule_id) = args
                .get("schedule_id")
                .and_then(Value::as_str)
                .and_then(|raw| meerkat::ScheduleId::parse(raw).ok())
            && let Ok(schedule) = service.get(&schedule_id).await
        {
            aimed_elsewhere = !registry
                .target_names_member(&schedule.target, mob_id, member)
                .await;
        }
        return aimed_elsewhere.then(|| {
            meerkat_core::ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
                PRIVATE_MEMBER_SCHEDULE_TARGET,
                format!(
                    "{name} refused: a member private to a person schedules only into itself, \
                     so nothing of that person's conversation runs in another member's turns"
                ),
            ))
        });
    }
    match registry.target_person(target.as_ref()?).await {
        TargetPerson::NotKnown => Some(meerkat::schedule_target_not_a_peer(name)),
        TargetPerson::Private(owner) => (caller_owner.as_deref() != Some(owner.as_str()))
            .then(|| meerkat::schedule_target_not_a_peer(name)),
        TargetPerson::NoOne => None,
    }
}

impl MobIdentityScheduleToolDispatcher {
    fn new(
        inner: Arc<dyn meerkat_core::AgentToolDispatcher>,
        mob_target_registry: ScheduleMobTargetRegistry,
        service: ScheduleService,
    ) -> Self {
        let reach = (mob_target_registry.clone(), service);
        let resolve_mob_session = Arc::new(move |session_id: String| {
            let mob_target_registry = mob_target_registry.clone();
            Box::pin(async move { mob_target_registry.resolve_mob_session(&session_id).await })
                as Pin<Box<dyn Future<Output = MobSessionResolution> + Send>>
        });
        Self {
            inner,
            resolve_mob_session,
            reach: Some(reach),
        }
    }

    #[cfg(test)]
    fn new_for_test<F, Fut>(inner: Arc<dyn meerkat_core::AgentToolDispatcher>, resolve: F) -> Self
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<(String, String)>> + Send + 'static,
    {
        let resolve = Arc::new(resolve);
        let resolve_mob_session = Arc::new(move |session_id: String| {
            let resolve = resolve.clone();
            Box::pin(async move { MobSessionResolution::Resolved(resolve(session_id).await) })
                as Pin<Box<dyn Future<Output = MobSessionResolution> + Send>>
        });
        Self {
            inner,
            resolve_mob_session,
            reach: None,
        }
    }

    /// Rewrite a create or update whose resumable-session target is a mob
    /// member's bridge session to that member. A rewrite candidate whose mob
    /// state is gone is refused: it is neither judged by the dead state nor
    /// let through unrewritten.
    async fn rewrite_args(&self, call_name: &str, args: Value) -> Result<Value, MobStateStopped> {
        if call_name != "meerkat_schedule_create" && call_name != "meerkat_schedule_update" {
            return Ok(args);
        }
        let stopped = AtomicBool::new(false);
        let rewritten = rewrite_resumable_session_target_to_mob_member(args, |session_id| {
            let stopped = &stopped;
            async move {
                match (self.resolve_mob_session)(session_id).await {
                    MobSessionResolution::Resolved(found) => found,
                    MobSessionResolution::Stopped => {
                        stopped.store(true, Ordering::Relaxed);
                        None
                    }
                }
            }
        })
        .await;
        if stopped.load(Ordering::Relaxed) {
            return Err(MobStateStopped);
        }
        Ok(rewritten)
    }
}

impl meerkat_core::AgentToolDispatcher for MobIdentityScheduleToolDispatcher {
    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<meerkat_core::service::MobToolAuthorityContext>>>,
    ) {
        self.inner.bind_session_mob_tool_authority(authority);
    }

    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        self.inner.tools()
    }

    /// Argument rewriting does not change the advertised surface; forward the
    /// inner catalog declarations verbatim.
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner.tool_catalog()
    }

    fn dispatch<'life0, 'life1, 'async_trait>(
        &'life0 self,
        call: meerkat_core::types::ToolCallView<'life1>,
    ) -> BoxedSend<'async_trait, Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.dispatch_boxed(call)
    }

    /// The rewrite keeps the turn's dispatch context for the inner dispatcher,
    /// rewritten or not: the trait default would drop it and call `dispatch`.
    fn dispatch_with_context<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        call: meerkat_core::types::ToolCallView<'life1>,
        context: &'life2 meerkat_core::ToolDispatchContext,
    ) -> BoxedSend<'async_trait, Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.dispatch_with_context_boxed(call, context)
    }
}

/// The bodies of [`MobIdentityScheduleToolDispatcher`]'s tool dispatcher methods.
///
/// The impl above carries no `#[async_trait]`: each of its async methods is
/// the attribute's expansion written out, and hands its body on to the
/// method of the same name here. A body is boxed in a method without
/// lifetime bounds, so the proof that its future is `Send` is made once for
/// the crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl MobIdentityScheduleToolDispatcher {
    fn dispatch_boxed<'a>(
        &'a self,
        call: meerkat_core::types::ToolCallView<'a>,
    ) -> BoxedSend<'a, Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>> {
        Box::pin(async move {
            self.dispatch_with_context(call, &meerkat_core::ToolDispatchContext::default())
                .await
        })
    }

    fn dispatch_with_context_boxed<'a>(
        &'a self,
        call: meerkat_core::types::ToolCallView<'a>,
        context: &'a meerkat_core::ToolDispatchContext,
    ) -> BoxedSend<'a, Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>> {
        Box::pin(async move {
            if call.name != "meerkat_schedule_create" && call.name != "meerkat_schedule_update" {
                return self.inner.dispatch_with_context(call, context).await;
            }

            let args: Value = serde_json::from_str(call.args.get()).map_err(|error| {
                meerkat_core::ToolError::invalid_arguments(
                    call.name,
                    format!("invalid schedule tool-call arguments JSON: {error}"),
                )
            })?;
            // A stopped mob state is Meta's stopped driver: refused as
            // temporarily unavailable, as Core refuses a stopped driver.
            let rewritten =
                self.rewrite_args(call.name, args)
                    .await
                    .map_err(|MobStateStopped| {
                        meerkat_core::ToolError::unavailable(
                            call.name,
                            meerkat_core::ToolUnavailableReason::TemporarilyUnavailable,
                        )
                    })?;
            // A private member's schedule aimed at another member than itself,
            // and any caller's schedule aimed at a member private to a person the
            // caller is not private to, is refused (`schedule_target_refusal`).
            if let Some((registry, service)) = self.reach.as_ref()
                && let Some(refusal) =
                    schedule_target_refusal(registry, service, call.name, &rewritten, context).await
            {
                return Err(refusal);
            }
            let rewritten_raw = serde_json::value::RawValue::from_string(rewritten.to_string())
                .map_err(|error| {
                    meerkat_core::ToolError::invalid_arguments(
                        call.name,
                        format!("failed to encode rewritten schedule arguments: {error}"),
                    )
                })?;
            self.inner
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: call.id,
                        name: call.name,
                        args: &rewritten_raw,
                    },
                    context,
                )
                .await
        })
    }
}

async fn rewrite_resumable_session_target_to_mob_member<F, Fut>(
    mut args: Value,
    mut resolve: F,
) -> Value
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Option<(String, String)>>,
{
    let Some(target) = args
        .as_object_mut()
        .and_then(|object| object.get_mut("target"))
        .and_then(Value::as_object_mut)
    else {
        return args;
    };

    let is_resumable_session_target = target
        .get("target_kind")
        .and_then(Value::as_str)
        .is_some_and(|value| value == "session")
        && target
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|value| value == "resumable_session");
    if !is_resumable_session_target {
        return args;
    }
    let Some(session_id) = target
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return args;
    };
    let Some(action) = target.get("action").and_then(Value::as_object) else {
        return args;
    };
    if action
        .get("type")
        .and_then(Value::as_str)
        .is_none_or(|value| value != "prompt")
    {
        return args;
    }
    // A `reasoning_effort` member written on the prompt action is not a
    // member of a mob send: the target goes on as it was written, so the
    // schedule reader sees the member and refuses it (a `null` member names
    // no level, as the reader reads it).
    if action_value_is_non_empty(action.get("system_prompt"))
        || action_value_is_non_empty(action.get("skill_refs"))
        || action_value_is_non_empty(action.get("additional_instructions"))
        || action
            .get("reasoning_effort")
            .is_some_and(|level| !level.is_null())
    {
        return args;
    }
    let Some(prompt) = action.get("prompt").cloned() else {
        return args;
    };
    let Some((mob_id, member_id)) = resolve(session_id).await else {
        return args;
    };

    let mut mob_action = Map::new();
    mob_action.insert("type".to_string(), Value::String("send".to_string()));
    mob_action.insert("content".to_string(), prompt);
    if let Some(render_metadata) = action.get("render_metadata").cloned() {
        mob_action.insert("render_metadata".to_string(), render_metadata);
    }

    let mut rewritten = Map::new();
    rewritten.insert("target_kind".to_string(), Value::String("mob".to_string()));
    rewritten.insert("type".to_string(), Value::String("member".to_string()));
    rewritten.insert("mob_id".to_string(), Value::String(mob_id));
    rewritten.insert("member_id".to_string(), Value::String(member_id));
    rewritten.insert("action".to_string(), Value::Object(mob_action));
    *target = rewritten;
    args
}

fn action_value_is_non_empty(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Array(values)) => !values.is_empty(),
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Object(values)) => !values.is_empty(),
        Some(Value::Bool(_) | Value::Number(_)) => true,
    }
}

async fn rewrite_target_binding_to_mob_member<F, Fut>(
    target: &TargetBinding,
    resolve: &mut F,
) -> Option<TargetBinding>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Option<(String, String)>>,
{
    let TargetBinding::Session(binding) = target else {
        return None;
    };
    let SessionTargetBinding::ResumableSession { session_id, action } = binding.as_ref() else {
        return None;
    };
    let ScheduledSessionAction::Prompt {
        prompt,
        system_prompt,
        render_metadata,
        skill_refs,
        additional_instructions,
    } = action
    else {
        return None;
    };
    if system_prompt.is_some() || !skill_refs.is_empty() || !additional_instructions.is_empty() {
        return None;
    }
    let (mob_id, member_id) = resolve(session_id.to_string()).await?;
    Some(TargetBinding::Mob(Box::new(MobTargetBinding::Member {
        mob_id,
        member_id,
        action: ScheduledMobAction::Send {
            content: prompt.clone(),
            render_metadata: render_metadata.clone(),
        },
    })))
}

async fn repair_resumable_session_targets_with_resolver<F, Fut>(
    service: &ScheduleService,
    mut resolve: F,
) -> Result<usize, String>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = Option<(String, String)>>,
{
    let schedules = service
        .list()
        .await
        .map_err(|error| format!("list schedules: {error}"))?;
    let mut repaired = 0usize;
    for schedule in schedules {
        let Some(target) =
            rewrite_target_binding_to_mob_member(&schedule.target, &mut resolve).await
        else {
            continue;
        };
        match service
            .update(
                &schedule.schedule_id,
                UpdateScheduleRequest {
                    target: Some(target),
                    ..Default::default()
                },
            )
            .await
        {
            Ok(_) => repaired += 1,
            Err(error) => {
                tracing::warn!(
                    schedule_id = %schedule.schedule_id,
                    error = %error,
                    "failed to repair legacy resumable_session schedule target; continuing",
                );
            }
        }
    }
    Ok(repaired)
}

/// Best-effort migration for schedules authored before Meta preserved the
/// identity target. If the old session id still maps to a mob member, rewrite
/// simple resumable-session prompts to durable mob/member delivery before the
/// schedule host starts firing due occurrences.
pub async fn repair_resumable_session_targets_to_mob_members(
    service: &ScheduleService,
    mob_target_registry: &ScheduleMobTargetRegistry,
) -> Result<usize, String> {
    repair_resumable_session_targets_with_resolver(service, |session_id| async move {
        mob_target_registry
            .resolve_bridge_session(&session_id)
            .await
    })
    .await
}

/// Build a durable (Sqlite) [`ScheduleService`] under `state_dir` and attach its
/// tool dispatcher to `builder`'s default schedule-tools slot.
///
/// After this, any member whose profile resolves schedule tools on
/// (`tools.schedule = true` → `override_schedule = Enable`) is built with the
/// `meerkat_schedule_{create,get,list,update,pause,resume,delete,occurrences}`
/// surface. Returns the service so the same instance can back the firing host.
///
/// Call this on the `FactoryAgentBuilder` BEFORE it is consumed into a session
/// service. Returns `None` (with a warning) if the store cannot be opened — the
/// gateway then boots without schedule tools rather than failing closed.
#[must_use]
pub fn attach_schedule_tools(
    builder: &FactoryAgentBuilder,
    state_dir: &Path,
) -> Option<ScheduleService> {
    attach_schedule_tools_with_identity_targets(builder, state_dir).map(|attached| attached.service)
}

#[must_use]
pub fn attach_schedule_tools_with_identity_targets(
    builder: &FactoryAgentBuilder,
    state_dir: &Path,
) -> Option<AttachedScheduleTools> {
    attach_schedule_tools_with_identity_targets_reporting(builder, state_dir).ok()
}

/// [`attach_schedule_tools_with_identity_targets`] with the open failure
/// reported instead of swallowed, so composition sites can record the
/// sanctioned boot-without posture as a health-visible storage-slot
/// degradation (M4) rather than a warn line alone.
pub fn attach_schedule_tools_with_identity_targets_reporting(
    builder: &FactoryAgentBuilder,
    state_dir: &Path,
) -> Result<AttachedScheduleTools, String> {
    let path = state_dir.join(SCHEDULE_STORE_FILE);
    let store = match SqliteScheduleStore::open(&path) {
        Ok(store) => store,
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                error = %error,
                "failed to open schedule store; schedule tools disabled for this gateway",
            );
            return Err(format!("{}: {error}", path.display()));
        }
    };
    // Gateway-owned local store: the only driver that can ever drain it is
    // this process's schedule host. Firing-intent writes refuse until the
    // composition marks the host bound (Bug C stopgap) — the alternative is
    // a durably accepted schedule that silently never fires.
    let attached = attach_schedule_tools_with_store_and_binding(
        builder,
        Arc::new(store),
        ScheduleFiringHostBinding::pending_in_process_host(),
    );
    stand_in_the_installations_realm(&attached.service, state_dir);
    Ok(attached)
}

/// State the realm the schedules of a gateway over `state_dir` stand in: the
/// installation's meerkat-level realm
/// ([`crate::storage_predecessor::resolve_installation`]), under which the
/// gateway opens its stores. A create spec that names that realm, or none,
/// is taken, and the session host builds it as it is stored; one that names
/// another realm is refused when it is written and builds no session when
/// its schedule fires ([`ScheduleService::stand_in_realm`]). Where the
/// installation does not resolve, the service states no realm and a spec
/// that names any realm is refused. A service over a caller's store
/// ([`attach_schedule_tools_with_store`]) is not a gateway's: its firing
/// rides with the injector, and no realm is stated for it here.
fn stand_in_the_installations_realm(service: &ScheduleService, state_dir: &Path) {
    match crate::storage_predecessor::resolve_installation(state_dir) {
        Ok(realm) => service.stand_in_realm(Some(realm)),
        Err(error) => tracing::warn!(
            state_dir = %state_dir.display(),
            error = %error,
            "the installation's realm does not resolve; this gateway's schedule service \
             states no realm",
        ),
    }
}

/// Attach the agent-facing schedule tools over a caller-supplied
/// [`ScheduleStore`] (the public store seam, M4): the store no longer has to
/// be the bundled SQLite file — a downstream backend (BigQuery, Postgres)
/// injects its own implementation and gets the identical tool surface.
///
/// Injection is a *foundation*: any shadow-scheduler deletion downstream
/// requires a feature-parity audit first (multi-replica claims, timezone
/// cron, jitter, delivery-policy handoffs).
pub fn attach_schedule_tools_with_store(
    builder: &FactoryAgentBuilder,
    store: Arc<dyn ScheduleStore>,
) -> AttachedScheduleTools {
    // Caller-injected store (library mode): firing responsibility rides with
    // the injector — the embedder's own driver, or a gateway pointed at the
    // same store, drains it. Whether that driver exists is the injector's
    // ruling; meta never gates a store it does not own.
    attach_schedule_tools_with_store_and_binding(
        builder,
        store,
        ScheduleFiringHostBinding::external_driver(),
    )
}

fn attach_schedule_tools_with_store_and_binding(
    builder: &FactoryAgentBuilder,
    store: Arc<dyn ScheduleStore>,
    firing_host_binding: ScheduleFiringHostBinding,
) -> AttachedScheduleTools {
    let service = ScheduleService::new(store);
    // Whether this gateway's agents may write a schedule that creates a
    // session, from the configuration the builder was created with (the
    // operator's file over the defaults).
    service.allow_agent_session_creation(
        builder
            .initial_config()
            .tools
            .agent_schedules_may_create_sessions,
    );
    keep_the_labels_only_meta_writes(&service);
    let mob_target_registry = ScheduleMobTargetRegistry::default();
    let gated = FiringHostGatedScheduleTools {
        inner: agent_schedule_tool_chain(service.clone(), mob_target_registry.clone()),
        binding: firing_host_binding.clone(),
    };
    meerkat::surface::set_default_schedule_tools(builder, Some(Arc::new(gated)));
    AttachedScheduleTools {
        service,
        mob_target_registry,
        firing_host_binding,
    }
}

/// Keep the labels only Meta writes on a session
/// ([`crate::member_comms_id::RESERVED_AUTHORITY_LABELS`]) off the create
/// spec of every schedule of `service`. A schedule that creates a session
/// builds it from a spec its writer chose, and Meta reads these labels as
/// facts about a session: whose side chat it is, who created it, whom it is
/// private to. The service then takes no write whose create spec carries
/// one, the schedule tools over it refuse one from an agent's turn, and the
/// fire of a schedule that holds one builds no session
/// ([`ScheduleService::reserve_session_label`]). Every composition of the
/// schedule tools goes through
/// [`attach_schedule_tools_with_store_and_binding`], which calls this.
pub(crate) fn keep_the_labels_only_meta_writes(service: &ScheduleService) {
    for label in crate::member_comms_id::RESERVED_AUTHORITY_LABELS {
        service.reserve_session_label(label);
    }
}

/// The agent-facing schedule tools over `service`, below the firing-host
/// gate: a session target of a mob member is rewritten to that member, a
/// target outside the calling agent's reach is refused, console schedules
/// are left to the console, and the schedules aimed at a member private to
/// a person the calling agent does not act for are on no surface of its
/// tools.
///
/// `service` also gets the launch's judge of its agents' schedule writes
/// here ([`MemberReachScheduleJudge`]), so no composition of these tools is
/// without it: the innermost tools ask it on the target the schedule has
/// after the rewrite, once the private and the archived refusals have
/// answered.
fn agent_schedule_tool_chain(
    service: ScheduleService,
    mob_target_registry: ScheduleMobTargetRegistry,
) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
    service.attach_write_judge(Arc::new(MemberReachScheduleJudge {
        registry: mob_target_registry.clone(),
    }));
    let dispatcher = MobIdentityScheduleToolDispatcher::new(
        Arc::new(ScheduleToolDispatcher::new(service.clone())),
        mob_target_registry.clone(),
        service.clone(),
    );
    // Console schedules are a person's deferred sends: agents' tools leave
    // them alone (`crate::console_schedules`).
    Arc::new(
        crate::console_schedules::ConsoleScheduleToolGate::new(Arc::new(dispatcher), service)
            .with_audience(Arc::new(mob_target_registry)),
    )
}

/// The agent-facing schedule tools a composition installs, over `service`,
/// without the firing-host gate, over a registry that adopts `runtime`'s mobs
/// as a gateway composition adopts its runtime's
/// ([`crate::gateway_composition::adopt_schedule_mob_targets`]): rows outside
/// this module drive an agent's schedule tool call through them.
#[cfg(test)]
pub(crate) fn agent_schedule_tools_over_runtime_for_test(
    service: ScheduleService,
    runtime: &crate::mob_handle_runtime::MobRuntime,
) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
    let mob_target_registry = ScheduleMobTargetRegistry::default();
    // The fixture's runtime is its host's launch mob.
    mob_target_registry.adopt_mob_runtime(
        runtime,
        &crate::member_key::DefaultMob::new(runtime.handle().mob_id().clone()),
    );
    agent_schedule_tool_chain(service, mob_target_registry)
}

/// The agent-facing schedule tools over `service` and a registry a
/// composition attached its own tools with (a clone shares what it
/// adopts), without the firing-host gate.
#[cfg(test)]
pub(crate) fn agent_schedule_tools_over_registry_for_test(
    service: ScheduleService,
    mob_target_registry: ScheduleMobTargetRegistry,
) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
    agent_schedule_tool_chain(service, mob_target_registry)
}

/// Spawn the runtime-backed schedule host so authored schedules fire: at due
/// time the driver materializes a session and runs the scheduled prompt as a
/// real agent turn. Session targets are served by meerkat's runtime-backed
/// host; mob targets by `meerkat-mob-mcp`'s host when a mob runtime is present.
///
/// Requires a persistent session service + the runtime adapter (the firing
/// driver is not available for ephemeral sessions). The returned handle MUST be
/// kept alive for the gateway's lifetime — dropping it shuts the host down.
/// Returns `None` if the store kind cannot host.
///
/// Generic over the session builder `B` so both gateways can drive firing: the
/// console gateway with `FactoryAgentBuilder`, and the SDK gateway with its
/// `StdioCallbackAgentBuilder` (so scheduled sessions are materialized through
/// the SDK build callback and keep their identity-scoped tools).
/// Mob host wrapper: mob-member schedule deliveries are INTERNAL addressing.
///
/// A schedule targeting a member of this mob was authored inside the mob (the
/// agent tool rewrite or delivery-time identity recovery produced it), so its
/// delivery is mob coordination — `WorkOrigin::Internal` — not external
/// ingress. The stock meerkat-mob-mcp host routes `member_send` through the
/// EXTERNAL work door, which rejects members whose profile is
/// `external_addressable = false` ("mob member is not externally
/// addressable") — the downstream app's domain agents are internal-only by design, and
/// flipping them externally addressable to receive their own schedules would
/// be the wrong fix. This wrapper delivers member-addressed prompts through
/// the same internal work lane the identity bridge uses
/// (`submit_work_with_mode` + `WorkOrigin::Internal`); everything else
/// (flows, helpers, probes) delegates to the wrapped host.
///
/// The questions a schedule host asks beside a delivery are split in two
/// ways. Which session an identity is in is split by the mob: none is
/// resolved here for a member of the mob this lane serves, and any other
/// identity is the wrapped host's to resolve. The redelivery of a fire whose
/// earlier attempt recorded its dispatch is split by what this lane itself
/// delivers ([`LaneFire`]), so that the host that delivers a fire is the
/// one asked about it: for a member's message and a plain prompt of the mob
/// this lane serves, a late unproven fire is never delivered fresh. A
/// direct member send recovers its admission from the mob's ledger. An
/// identity prompt takes the identity's deduplicating path. Every other
/// redelivery goes to the wrapped host, whose own record can prove a late
/// admission: another mob's fire, and a fire of this mob that the delivery
/// hands to the wrapped host (a flow, a helper, a prompt with a system
/// prompt, skills or instructions of its own, an identity target that is
/// no prompt). One limit: a message or a plain prompt for a member name
/// this lane finds no identity and no roster entry for is handed to the
/// wrapped host's delivery after the lookup, and its late unproven
/// redelivery keeps the provided answer.
struct InternalDeliveryScheduleMobHost {
    inner: Arc<dyn SurfaceScheduleMobHost>,
    /// The mob whose members this host delivers to through the internal
    /// lane.
    lane: MobInternalLane,
}

/// The internal delivery lane of one mob: what a schedule fire addressed to
/// one of that mob's members is delivered through.
struct MobInternalLane {
    /// The host is handed to the gateway, so this is the caller's public
    /// (owning) handle; it keeps the mob owned while the host lives, and
    /// `identity_runtime` beside it is the plain runtime.
    handle: MobHandle,
    /// The identity runtime attached to this mob, when it has one.
    identity_runtime: Option<Arc<crate::identity_first::IdentityRuntime>>,
    /// What the lane has a fire read by before it delivers it to the member
    /// it holds in hand ([`LaneFires`]); `None` on a host composed without
    /// the guard of the fires addressed to a name, whose lane reads none.
    fires: Option<LaneFires>,
}

/// A fire a mob's internal lane delivers itself: words for one member of a
/// mob. Every other target form is handed to the wrapped host. The delivery
/// and the redelivery of both schedule mob host wrappers ask
/// [`lane_fire_of_mob_target`] and [`lane_fire_of_identity_target`], and so
/// does their delivery of a fire with its wake ([`lane_fire_of_target`]),
/// so a redelivery never keeps a fire its delivery hands on, and no wrapper
/// resolves a mob for a fire of a form its lane does not deliver.
struct LaneFire<'a> {
    /// Only a direct member send uses the mob's durable member receipt.
    direct: Option<&'a MobTargetBinding>,
    mob_id: std::borrow::Cow<'a, str>,
    member_id: std::borrow::Cow<'a, str>,
    content: &'a meerkat_core::ContentInput,
}

/// The fire a lane itself delivers for the mob target `binding`: a message
/// for a member. A flow's run and a helper are the wrapped host's.
fn lane_fire_of_mob_target(binding: &MobTargetBinding) -> Option<LaneFire<'_>> {
    let MobTargetBinding::Member {
        mob_id,
        member_id,
        action: ScheduledMobAction::Send { content, .. },
    } = binding
    else {
        return None;
    };
    Some(LaneFire {
        direct: Some(binding),
        mob_id: std::borrow::Cow::Borrowed(mob_id.as_str()),
        member_id: std::borrow::Cow::Borrowed(member_id.as_str()),
        content,
    })
}

/// The fire a lane itself delivers for the identity target `binding`: a
/// plain prompt for a member of a mob. A prompt that brings a system prompt,
/// skills or further instructions of its own, any other action, and an
/// identity that names no member of a mob are the wrapped host's.
fn lane_fire_of_identity_target(binding: &meerkat::IdentityTargetBinding) -> Option<LaneFire<'_>> {
    let named = parse_mob_member_schedule_identity(binding.identity())?;
    let meerkat::ScheduledSessionAction::Prompt {
        prompt,
        system_prompt: None,
        skill_refs,
        additional_instructions,
        ..
    } = binding.action()
    else {
        return None;
    };
    if !skill_refs.is_empty() || !additional_instructions.is_empty() {
        return None;
    }
    Some(LaneFire {
        direct: None,
        mob_id: std::borrow::Cow::Owned(named.mob_id),
        member_id: std::borrow::Cow::Owned(named.member),
        content: prompt,
    })
}

/// The fire a lane itself delivers for an occurrence's `target`: what
/// [`lane_fire_of_mob_target`] answers for a mob target and
/// [`lane_fire_of_identity_target`] for an identity target, and nothing for
/// a target of any other kind. The deliveries that carry a fire's wake ask
/// it, so they take and resolve exactly what the deliveries without one do.
fn lane_fire_of_target(target: &TargetBinding) -> Option<LaneFire<'_>> {
    match target {
        TargetBinding::Mob(binding) => lane_fire_of_mob_target(binding),
        TargetBinding::Identity(binding) => lane_fire_of_identity_target(binding),
        TargetBinding::Session(_) | TargetBinding::HostRunnable(_) => None,
    }
}

/// How a schedule fire meets an identity's refusal of its delivery.
#[derive(Debug, PartialEq, Eq)]
enum IdentityFireRefusal {
    /// A refusal that clears on its own (Core's history or wake could not
    /// answer now, a pending first-boot row, an owed held completion, a full
    /// admission backlog, Core's retryable wake refusals): the occurrence
    /// stays reclaimable and the same delivery identity is driven again,
    /// which the identity's deduplicating submit delivers once.
    Retry,
    /// A final refusal, typed: the identity is not a member, or its member
    /// cannot be materialized (Core holds it broken, or its session cannot
    /// be resumed).
    Final(meerkat::DeliveryFailureReason),
    /// Any other refusal: the runtime rejected the delivery.
    Rejected,
}

/// Classify `error`, the identity runtime's refusal of a schedule fire to
/// `identity`. Any refusal of a member Core holds broken is final, whatever
/// its kind: the member does not clear on its own, and a final wake refusal
/// of it (Core's restore failure) reaches the submit path as plain text.
/// Whether Core holds it Broken is read from Core's entry of its name for
/// the fire; a read Core could not serve leaves the fire reclaimable, never
/// read as "not Broken".
async fn classify_identity_fire_refusal(
    identity_runtime: &crate::identity_first::IdentityRuntime,
    identity: &crate::identity_first::AgentIdentity,
    error: &crate::identity_first::IdentityRuntimeError,
) -> IdentityFireRefusal {
    use crate::identity_first::IdentityRuntimeError as Refusal;
    match error {
        Refusal::UnknownIdentity(_) => {
            IdentityFireRefusal::Final(meerkat::DeliveryFailureReason::TargetMissing)
        }
        Refusal::IdentityUnresumable { .. } => {
            IdentityFireRefusal::Final(meerkat::DeliveryFailureReason::TargetMaterializationFailed)
        }
        _ => match identity_runtime.core_entry_state(identity).await {
            Ok(crate::identity_first::IdentityLifecycleState::Broken) => {
                IdentityFireRefusal::Final(
                    meerkat::DeliveryFailureReason::TargetMaterializationFailed,
                )
            }
            Ok(_) if error.clears_on_its_own() => IdentityFireRefusal::Retry,
            Ok(_) => IdentityFireRefusal::Rejected,
            // Unregistered since the refusal: no target to deliver to.
            Err(Refusal::UnknownIdentity(_)) => {
                IdentityFireRefusal::Final(meerkat::DeliveryFailureReason::TargetMissing)
            }
            Err(_) => IdentityFireRefusal::Retry,
        },
    }
}

/// Which member of the mob behind `handle` a holder's name names, among the
/// members that can hold work themselves.
///
/// The stock rule says which member the name names
/// ([`meerkat_mob_mcp::member_named_in`]). A member that is private to a
/// person is built without WorkGraph tools of its mob's realm, so it never
/// holds an item by a claim of its own: a name that resolves to it is
/// another writer's doing, and names no member here. The one read of that
/// fact for WorkGraph work decides
/// ([`crate::workgraph_admission::member_private_to_a_person`]); where the
/// read cannot be made, that is no statement about the member, and the name
/// is asked for again.
async fn member_named_among_holders_of_work(
    handle: &meerkat_mob::MobHandle,
    name: &str,
) -> meerkat::surface::MobMemberNamed {
    use meerkat::surface::MobMemberNamed;
    match meerkat_mob_mcp::member_named_in(handle, name).await {
        MobMemberNamed::Member { member_id } => {
            match crate::workgraph_admission::member_private_to_a_person(handle, &member_id).await {
                Ok(false) => MobMemberNamed::Member { member_id },
                Ok(true) => MobMemberNamed::NoMember,
                Err(_) => MobMemberNamed::NotNow,
            }
        }
        answer => answer,
    }
}

/// Which member of the mob behind `handle` the id of a holder's member
/// owner key names, among the members that can hold work themselves: the
/// answer a holder's name gets ([`member_named_among_holders_of_work`]),
/// by the same reading of the id.
///
/// A member that is private to a person, a member whose life ended and an
/// id the mob holds nothing for are answered alike, as no member: the
/// answer says nothing about which ids the mob holds. An identity entry
/// with no seated member, and an archived one, is a member still: the
/// delivery by the key decides for it, as before. Where the private fact
/// cannot be read, that is no statement about the id, and it is asked for
/// again.
///
/// The id is read in both forms a member id has, as a name is, and not as
/// the one string the key holds. The lane's delivery reads it in both too
/// ([`InternalDeliveryScheduleMobHost::deliver_on_internal_lane`]): it
/// takes the name an encoded id spells (an id that is no encoding spells
/// itself) and seats the delivery under that name's encoding, so a key
/// written with a member's name reaches the member seated under the name's
/// encoding, and a delivery the lane does not take is the wrapped host's,
/// by the id as written. So wherever this answer names exactly one member,
/// a delivery by the key reaches that member or nobody, and no member is
/// reached that was not judged here; where the id's two readings are two
/// members it names none, and nothing is delivered. That rests on three
/// facts about [`crate::member_comms_id`]:
///
/// 1. the lane's encoding of a name into a roster id is the mob's one
///    encoding ([`meerkat_mob::ids::member_id_for_name`]), the encoding
///    this answer reads the id's second form by;
/// 2. encoding the name an encoded id spells gives that id back;
/// 3. the lane's alias step is that encoding's decode, or the id itself,
///    and nothing else.
///
/// The first and the third hold by construction: the lane's encoding
/// (`mob_member_id_str`) is that function, and its alias step
/// (`runtime_alias_str`) is its inverse
/// ([`meerkat_mob::ids::name_for_member_id`]). The row
/// `a_lane_reads_a_member_id_by_the_mobs_one_encoding_and_its_inverse`
/// holds all three for the forms of id the lane rows use, so that a change
/// of either function that breaks one of them fails there.
///
/// An id in the generated form of one incarnation of an agent
/// (`rt:<identity>:<generation>`) names no member here: no member is
/// seated under it or under its encoding.
async fn member_keyed_among_holders_of_work(
    handle: &meerkat_mob::MobHandle,
    member_id: &str,
) -> meerkat::surface::MobMemberNamed {
    member_named_among_holders_of_work(handle, member_id).await
}

/// The internal lane completes a direct send at Core ingress. Its work
/// reference deduplicates within a member session only. Keep the completed
/// ingress in the mob's delivery ledger before publishing DispatchAccepted,
/// so recovery has no reason to resolve (or wake) the current name holder.
fn internal_member_intent(
    handle: &MobHandle,
    identity: &meerkat::ScheduleDeliveryIdentity,
    binding: &MobTargetBinding,
) -> Result<MobExternalDeliveryIntent, meerkat::ScheduleDomainError> {
    let identity = meerkat_mob::MobDeliveryIdentity::new(
        identity.idempotency_key.clone(),
        identity.correlation_id.clone(),
    )
    .map_err(|error| meerkat::ScheduleDomainError::Internal(error.to_string()))?;
    MobExternalDeliveryIntent::new(
        handle.definition().id.clone(),
        identity,
        MobExternalDeliveryTargetKind::InternalMemberSend,
        binding
            .stable_key()
            .map_err(meerkat::ScheduleDomainError::InvalidSchedule)?
            .as_bytes(),
    )
    .map_err(|error| meerkat::ScheduleDomainError::Internal(error.to_string()))
}

fn member_receipt_deferred(error: impl std::fmt::Display) -> meerkat::ScheduleDomainError {
    meerkat::ScheduleDomainError::DeliveryRepairDeferred {
        detail: format!("scheduled member admission could not be confirmed: {error}"),
    }
}

/// Which host, if any, already owns this send. A crash between submitting
/// and recording acceptance leaves Begin ambiguous. Neither a new member
/// under the name nor the wrapped host may accept it again.
enum MemberReceipt {
    Absent,
    Completed,
    Wrapped,
}

async fn member_receipt(
    handle: &MobHandle,
    expected: &MobExternalDeliveryIntent,
) -> Result<MemberReceipt, meerkat::ScheduleDomainError> {
    let Some(record) = handle
        .load_external_delivery(&expected.identity.idempotency_key)
        .await
        .map_err(member_receipt_deferred)?
    else {
        return Ok(MemberReceipt::Absent);
    };
    if record.intent.target_kind == MobExternalDeliveryTargetKind::MemberSend {
        // The stock host validates and enforces its own original member scope.
        let mut wrapped = expected.clone();
        wrapped.target_kind = MobExternalDeliveryTargetKind::MemberSend;
        wrapped.member_scope = record.intent.member_scope.clone();
        if wrapped == record.intent {
            return Ok(MemberReceipt::Wrapped);
        }
    }
    if record.intent == *expected
        && matches!(
            record.phase,
            MobExternalDeliveryPhase::Terminal {
                terminal: MobExternalDeliveryTerminal::Completed,
            }
        )
    {
        return Ok(MemberReceipt::Completed);
    }
    Err(member_receipt_deferred(
        "no matching completed member receipt",
    ))
}

fn recovered_member_dispatch(
    occurrence: &Occurrence,
    identity: &meerkat::ScheduleDeliveryIdentity,
) -> meerkat::DeliveryDispatch {
    meerkat::surface::immediate_completed_dispatch_with_admission_outcome(
        occurrence,
        Some(identity.correlation_id.clone()),
        meerkat::surface::ScheduleAdmissionOutcome::Deduplicated,
    )
}

impl InternalDeliveryScheduleMobHost {
    /// The internal lane a fire addressed to a member of `mob_id` takes:
    /// this host's, when `mob_id` names the mob it serves.
    fn lane_of(&self, mob_id: &str) -> Option<&MobInternalLane> {
        (self.lane.handle.definition().id.as_str() == mob_id).then_some(&self.lane)
    }

    /// Deliver a schedule fire addressed to a member of this mob through the
    /// internal lane. `None` when the fire is not this host's to deliver
    /// here; `Err` only for a retryable refusal of an identity's delivery
    /// (`DeliveryRepairDeferred`: the occurrence stays reclaimable).
    async fn deliver_internal_member_prompt(
        &self,
        occurrence: &meerkat::Occurrence,
        delivery_identity: &meerkat::ScheduleDeliveryIdentity,
        mob_id: &str,
        member_id: &str,
        content: &meerkat_core::ContentInput,
    ) -> Option<Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>> {
        self.deliver_internal_member_wake(
            occurrence,
            delivery_identity,
            LaneFire {
                direct: None,
                mob_id: mob_id.into(),
                member_id: member_id.into(),
                content,
            },
            None,
        )
        .await
    }

    /// [`Self::deliver_internal_member_prompt`] with the fire's wake: the
    /// request-only context the shared adapter composes for the turn the
    /// fire starts is asked as the member's current session and carried by
    /// the lane the fire takes. A member whose lane carries no turn context
    /// (an autonomous member's inbox) gets the released delivery, under the
    /// same delivery identity. `wake` is absent for the released delivery.
    async fn deliver_internal_member_wake(
        &self,
        occurrence: &meerkat::Occurrence,
        delivery_identity: &meerkat::ScheduleDeliveryIdentity,
        target: LaneFire<'_>,
        wake: Option<&meerkat::surface::ScheduledWake<'_>>,
    ) -> Option<Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>> {
        let lane = self.lane_of(&target.mob_id)?;
        let intent = match target.direct {
            Some(binding) => match internal_member_intent(&lane.handle, delivery_identity, binding)
            {
                Ok(intent) => Some(intent),
                Err(error) => return Some(Err(error)),
            },
            None => None,
        };
        if let Some(intent) = &intent {
            match member_receipt(&lane.handle, intent).await {
                Ok(MemberReceipt::Absent) => {
                    if let Err(error) = occurrence.require_member_begin() {
                        return Some(Err(error));
                    }
                }
                Ok(MemberReceipt::Completed) => {
                    return Some(Ok(recovered_member_dispatch(occurrence, delivery_identity)));
                }
                Ok(MemberReceipt::Wrapped) => return None,
                Err(error) => return Some(Err(error)),
            }
        }
        let delivered = self
            .deliver_on_internal_lane(
                &FireOfALane::of(occurrence),
                delivery_identity,
                target,
                intent.as_ref(),
                wake,
            )
            .await?;
        if let Some(intent) = intent
            && matches!(delivered, Ok(LaneDelivery::Delivered { .. }))
            && let Err(error) = lane
                .handle
                .complete_external_delivery(&intent, &MobExternalDeliveryTerminal::Completed)
                .await
        {
            return Some(Err(member_receipt_deferred(error)));
        }
        Some(delivered.and_then(|delivery| delivery.into_dispatch(occurrence, delivery_identity)))
    }

    /// The delivery the internal lane makes for a member of this mob, with
    /// no occurrence in it: what a fire's dispatch is built from
    /// ([`Self::deliver_internal_member_wake`]), and what a wake outside a
    /// fired occurrence is answered from
    /// ([`SurfaceScheduleMobHost::deliver_identity_wake`]). `None` when the
    /// delivery is not this host's to make here; `Err` only for a retryable
    /// refusal (`DeliveryRepairDeferred`).
    ///
    /// Where the lane has its fires read ([`LaneFires`]), `fire` is read
    /// against the member the delivery is made to, once the lane holds that
    /// member in hand and before anything is submitted for it
    /// ([`EndedHolderFires::read_in_hand`]): the roster's entry for a plain
    /// member, Core's member of the identity for an identity. The delivery
    /// is then submitted under that member's own runtime id and fence, so a
    /// member seated under the name since is never reached unread: Core
    /// refuses the submit, and the fire is deferred and read again.
    ///
    /// Where the lane finds no member under a plain member's name, it has
    /// none to bind the delivery to, and what it answers `None` for is
    /// delivered by the wrapped host by name. A lane that has its fires
    /// read has the fire read once more first, against no member
    /// ([`EndedHolderFires::read_with_no_member_in_hand`]): the record
    /// reads the mob's journal on for the name to its end, and a fire whose
    /// schedule it then shows was made or last changed under a member
    /// private to a person is ended or kept there and is not handed on.
    async fn deliver_on_internal_lane(
        &self,
        fire: &FireOfALane<'_>,
        delivery_identity: &meerkat::ScheduleDeliveryIdentity,
        target: LaneFire<'_>,
        intent: Option<&MobExternalDeliveryIntent>,
        wake: Option<&meerkat::surface::ScheduledWake<'_>>,
    ) -> Option<Result<LaneDelivery, meerkat::ScheduleDomainError>> {
        let mob_id = target.mob_id.as_ref();
        let member_id = target.member_id.as_ref();
        let content = target.content;
        let lane = self.lane_of(mob_id)?;
        // Before any member is read for the delivery
        // ([`EndedHolderFires::before_a_member_is_read`]).
        let admitted_before = lane
            .fires
            .as_ref()
            .and_then(|read| read.fires.before_a_member_is_read());
        // Binding member ids arrive in ROSTER space (the authoring rewrite
        // stores `entry.agent_identity`, and meerkat's delivery-time identity
        // recovery stamps the same roster id from the session's mob-member
        // binding) or occasionally in alias space. Roster ids of
        // identity-first members are already `mk--`-encoded, and the codec
        // deliberately RE-encodes marker-prefixed input — encoding the raw
        // binding id double-encodes those and misses the roster (the 0.7.28
        // Downstream app field failure: the miss fell through to the external
        // door). Decode-then-encode canonicalizes both spaces to the roster
        // key; it is the identity on plain member names.
        let member_alias = crate::member_comms_id::runtime_alias_str(member_id).into_owned();
        // A name the identity runtime refuses (Core holds it for an identity
        // the runtime has not registered, or its entry could not be read)
        // ends the fire typed, or leaves it reclaimable when the refusal
        // clears on its own: never the raw member door.
        let identity = match lane.identity_runtime.as_ref() {
            Some(identity_runtime) => match identity_runtime
                .identity_for_member_mutation(&member_alias)
                .await
            {
                Ok(identity) => identity,
                Err(error) => {
                    let detail =
                        format!("identity schedule delivery refused (member {member_id}): {error}");
                    if error.clears_on_its_own() {
                        return Some(Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                            detail,
                        }));
                    }
                    let reason = match error {
                        crate::identity_first::IdentityRuntimeError::UnknownIdentity(_) => {
                            meerkat::DeliveryFailureReason::TargetMissing
                        }
                        _ => meerkat::DeliveryFailureReason::RuntimeRejected,
                    };
                    return Some(Ok(LaneDelivery::failed(detail, reason)));
                }
            },
            None => None,
        };
        // Composed before anything is delivered: a wake that cannot be
        // composed fails here, with nothing admitted. The member's work
        // items are read as its current session; a member whose session
        // cannot be named gets the wake's own line and nothing is read.
        //
        // A work item is read as a live session only, and a dormant member
        // (seated, its session kept, no live session actor) has none until
        // its delivery wakes it, which is after this context is composed.
        // So where the wake reads a work item and the mob holds the member
        // unmaterialized, the session's owner is asked to wake it first,
        // through the entry of the session-owner wake registry that names
        // the session; the session is then named again. A member placed on
        // another host is not unmaterialized here and has no entry, so
        // nothing is asked for it. A refused wake is logged and fails
        // nothing: the items answer as unavailable and the delivery is made
        // as before.
        let wake_context = match wake {
            Some(wake) => {
                let wake_member = crate::member_comms_id::mob_member_id(&member_alias);
                let mut session = lane.handle.resolve_bridge_session_id(&wake_member).await;
                if let Some(bound) = session.as_ref()
                    && wake.reads_a_work_item().await
                    && lane.handle.member_unmaterialized(&wake_member)
                {
                    match meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global()
                        .wake_published(bound)
                        .await
                    {
                        // No entry of an owner in this process names the
                        // session.
                        None => {}
                        Some(Ok(_)) => {
                            session = lane.handle.resolve_bridge_session_id(&wake_member).await;
                        }
                        Some(Err(error)) => tracing::info!(
                            member = %wake_member,
                            %error,
                            "a dormant member was not woken before its scheduled wake's work items were read; they answer as unavailable"
                        ),
                    }
                }
                match wake.turn_context(session.as_ref()).await {
                    Ok(context) => Some(context),
                    Err(error) => return Some(Err(error)),
                }
            }
            None => None,
        };
        if let Some(identity_runtime) = lane.identity_runtime.as_ref()
            && let Some(identity) = identity
        {
            // meerkat 0.8.15: the driver replays this exact identity on every
            // lease-expiry reclaim, and the identity dispatch path now
            // consumes BOTH halves at admission - the runtime threads them
            // into the internal work lane's deduplicating submit
            // (`submit_work_with_mode_and_delivery_identity`, WorkRef derived
            // from mob + member identity + idempotency key), so a crash
            // redelivery of the same occurrence resolves to the SAME work
            // instead of a duplicate turn. The correlation is the occurrence
            // UUID by construction (canonical non-nil, as upstream requires).
            let input = crate::identity_first::DispatchInput {
                content: content.clone(),
                origin: crate::identity_first::DispatchOrigin::Scheduler,
                correlation_id: Some(crate::identity_first::CorrelationId::new(
                    delivery_identity.correlation_id.clone(),
                )),
                idempotency_key: Some(crate::identity_first::DispatchIdempotencyKey::new(
                    delivery_identity.idempotency_key.clone(),
                )),
            };
            // Where the lane has its fires read, the fire is read against
            // the member Core holds for the identity once the dispatch knows
            // it, under the identity's lifecycle lock, and the dispatch is
            // made to that member ([`InHandReader`]).
            let reader = (lane.fires.is_some() || intent.is_some()).then(|| {
                Arc::new(InHandReader {
                    read: lane.fires.clone(),
                    intent: intent.cloned(),
                    attempt: fire.attempt,
                    schedule_id: fire.schedule_id.clone(),
                    occurrence_id: fire.occurrence_id.cloned(),
                    mob_id: mob_id.to_string(),
                    member: member_id.to_string(),
                    journal: lane.handle.observer(),
                    admitted_before: admitted_before.clone(),
                    #[cfg(test)]
                    correlation_id: delivery_identity.correlation_id.clone(),
                    read_as: std::sync::Mutex::new(None),
                })
            });
            let dispatched = match reader.as_ref() {
                Some(reader) => {
                    use crate::identity_first::runtime::ReadDelivery;
                    match identity_runtime
                        .dispatch_member_alias_read_before_admission(
                            &identity,
                            &member_alias,
                            &input,
                            wake_context,
                            Arc::clone(reader)
                                as Arc<dyn crate::identity_first::runtime::DeliveryReader>,
                        )
                        .await
                    {
                        Ok(ReadDelivery::Made(session)) => Ok(session),
                        Ok(ReadDelivery::Stopped) => {
                            return Some(match reader.read_as() {
                                Some(FireRead::Kept(detail)) => {
                                    Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                                        detail,
                                    })
                                }
                                Some(FireRead::Ended(detail)) => Ok(LaneDelivery::Ended { detail }),
                                Some(FireRead::Refused(detail)) => {
                                    Ok(LaneDelivery::Refused { detail })
                                }
                                // A reader that stopped the delivery keeps
                                // why; one that does not is read as a fire
                                // that is kept.
                                Some(FireRead::Deliver) | None => {
                                    Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                                        detail: format!(
                                            "{} (member {member_id}): its read against the \
                                             member the identity holds did not say why",
                                            fire.attempt.kept()
                                        ),
                                    })
                                }
                            });
                        }
                        Ok(ReadDelivery::MemberChanged) => {
                            return Some(Err(
                                meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                                    detail: format!(
                                        "{} (member {member_id}): the member the identity \
                                         holds changed while the fire was read, and it is read \
                                         again against the member the identity holds then",
                                        fire.attempt.kept()
                                    ),
                                },
                            ));
                        }
                        Err(error) => Err(error),
                    }
                }
                None => {
                    identity_runtime
                        .dispatch_member_alias_with_session_tracked_and_wake(
                            &identity,
                            &member_alias,
                            &input,
                            wake_context,
                        )
                        .await
                }
            };
            return Some(match dispatched {
                Ok(Some(_)) => {
                    #[cfg(test)]
                    {
                        note_a_lane_delivery_in_tests(&delivery_identity.correlation_id);
                    }
                    Ok(LaneDelivery::delivered(None))
                }
                Ok(None) => Ok(LaneDelivery::failed(
                    format!(
                        "identity schedule delivery has no bound session bridge \
                             (member {member_id})"
                    ),
                    meerkat::DeliveryFailureReason::RuntimeRejected,
                )),
                // Refusals are mapped by type: a retryable one leaves the
                // occurrence reclaimable, a final one ends it typed.
                Err(error) => {
                    let detail =
                        format!("identity schedule delivery refused (member {member_id}): {error}");
                    match classify_identity_fire_refusal(identity_runtime, &identity, &error).await
                    {
                        IdentityFireRefusal::Retry => {
                            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail })
                        }
                        IdentityFireRefusal::Final(reason) => {
                            Ok(LaneDelivery::failed(detail, reason))
                        }
                        IdentityFireRefusal::Rejected => Ok(LaneDelivery::failed(
                            format!(
                                "identity schedule delivery failed (member {member_id}): \
                                     {error}"
                            ),
                            meerkat::DeliveryFailureReason::RuntimeRejected,
                        )),
                    }
                }
            });
        }
        if crate::member_comms_id::is_reserved_generated_alias(&member_alias) {
            return Some(Ok(LaneDelivery::failed(
                format!(
                    "generated member alias requires current identity authority: {member_alias}"
                ),
                meerkat::DeliveryFailureReason::RuntimeRejected,
            )));
        }
        let member = crate::member_comms_id::mob_member_id(&member_alias);
        let entry = match lane.handle.get_member(&member).await {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                // No member holds the name. The lane has none to submit to
                // under a runtime id and a fence: what it hands on from
                // here the wrapped host delivers by name, to whichever
                // member holds the name when that host sends. So the fire
                // is read once more, against no member, once the record
                // has read this mob's journal on for the name to its end,
                // and one the record then shows was made for a member
                // private to a person is not handed on.
                if let Some(read) = lane.fires.as_ref() {
                    match Box::pin(read.fires.read_with_no_member_in_hand(
                        NoMemberInHand {
                            journal: &lane.handle,
                            admitted_before,
                        },
                        fire,
                        &read.schedules,
                        mob_id,
                        member_id,
                    ))
                    .await
                    {
                        FireRead::Deliver => {}
                        FireRead::Kept(detail) => {
                            return Some(Err(
                                meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail },
                            ));
                        }
                        FireRead::Ended(detail) => {
                            return Some(Ok(LaneDelivery::Ended { detail }));
                        }
                        FireRead::Refused(detail) => {
                            return Some(Ok(LaneDelivery::Refused { detail }));
                        }
                    }
                }
                return None;
            }
            Err(error) => {
                return Some(Ok(LaneDelivery::failed(
                    format!("member lookup failed (member {member_id}): {error}"),
                    meerkat::DeliveryFailureReason::RuntimeRejected,
                )));
            }
        };
        // The fire is read against the member the lane holds in hand, the
        // one it submits to below under that member's own runtime id and
        // fence.
        if let Some(read) = lane.fires.as_ref() {
            let in_hand = InHand {
                generation: entry.generation,
                journal: &lane.handle,
                admitted_before,
            };
            match Box::pin(read.fires.read_in_hand(
                in_hand,
                fire,
                &read.schedules,
                mob_id,
                member_id,
            ))
            .await
            {
                FireRead::Deliver => {}
                FireRead::Kept(detail) => {
                    return Some(Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                        detail,
                    }));
                }
                FireRead::Ended(detail) => return Some(Ok(LaneDelivery::Ended { detail })),
                FireRead::Refused(detail) => return Some(Ok(LaneDelivery::Refused { detail })),
            }
            #[cfg(test)]
            {
                read.fires
                    .read_in_hand_in_tests(&delivery_identity.correlation_id)
                    .await;
            }
        }
        let mut spec =
            meerkat_mob::WorkSpec::new(content.clone(), meerkat_mob::WorkOrigin::Internal);
        if let Some(intent) = intent {
            spec = spec.with_internal_member_intent(intent.clone());
        }
        // meerkat 0.8.15 deduplicating internal work door: the WorkRef
        // derives from mob + member identity + idempotency key, so replaying
        // this occurrence after a crash resolves to the SAME work. The
        // correlation is the occurrence UUID by construction; a validation
        // refusal is a real bug in that construction and fails the delivery
        // typed rather than silently downgrading to at-least-once.
        let mob_delivery_identity = match meerkat_mob::MobDeliveryIdentity::new(
            delivery_identity.idempotency_key.clone(),
            delivery_identity.correlation_id.clone(),
        ) {
            Ok(identity) => identity,
            Err(error) => {
                return Some(Ok(LaneDelivery::failed(
                    format!(
                        "schedule delivery identity rejected upstream validation \
                         (member {member_id}): {error}"
                    ),
                    meerkat::DeliveryFailureReason::RuntimeRejected,
                )));
            }
        };
        // A wake's context rides the member's turn where its lane carries
        // one. An autonomous member's inbox carries none: the mob actor
        // refuses such a submit when it validates it, before anything is
        // admitted, and tells the wake submit so as a typed fact; the
        // released delivery is then made under the same delivery identity.
        let submitted = match wake_context {
            Some(context) => lane
                .handle
                .submit_scheduled_wake(
                    entry.agent_runtime_id.clone(),
                    entry.fence_token,
                    spec,
                    context,
                    meerkat_core::types::HandlingMode::Queue,
                    mob_delivery_identity,
                )
                .await
                .map(|(receipt, carried)| {
                    if carried == meerkat_mob::ScheduledWakeContext::NotCarried {
                        tracing::info!(
                            member = %member,
                            "a scheduled wake reaches an autonomous member without its request-only context: the member's inbox delivery carries none"
                        );
                    }
                    receipt
                }),
            None => {
                lane.handle
                    .submit_work_with_mode_and_delivery_identity(
                        entry.agent_runtime_id.clone(),
                        entry.fence_token,
                        spec,
                        meerkat_core::types::HandlingMode::Queue,
                        mob_delivery_identity,
                    )
                    .await
            }
        };
        if intent.is_some()
            && let Err(error @ meerkat_mob::MobError::StorageError(_)) = &submitted
        {
            return Some(Err(member_receipt_deferred(error)));
        }
        match submitted {
            // The lower admission identity is kept for the schedule receipt.
            // This is both useful diagnostics and a durable-carrier proof:
            // a replay of one occurrence must expose the same derived work
            // reference instead of minting a second unit of work.
            Ok(receipt) => {
                #[cfg(test)]
                {
                    note_a_lane_delivery_in_tests(&delivery_identity.correlation_id);
                }
                Some(Ok(LaneDelivery::delivered(Some(format!(
                    "work_ref={}",
                    receipt.work_ref
                )))))
            }
            // Core refused SubmitWork before admission. A stopped mob keeps
            // the same member and generation, so checking the roster below
            // cannot detect this race. As for the host's NotNow, leave the
            // same delivery to the scheduler, even if the mob has resumed.
            Err(
                error @ meerkat_mob::MobError::InvalidTransition {
                    from: meerkat_mob::MobState::Stopped,
                    to: meerkat_mob::MobState::Running,
                },
            ) => Some(Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                detail: format!("{} (member {member_id}): {error}", fire.attempt.kept()),
            })),
            Err(error) => {
                // Core refused the submit. Where the fire was read against
                // the member in hand and that member no longer holds the
                // name (it ended, or another was seated under the name
                // since), nothing was delivered and nothing final is said:
                // the fire is deferred, and its next ask reads it against
                // the member that holds the name then.
                if lane.fires.is_some() {
                    let holds_the_name_still = match lane.handle.get_member(&member).await {
                        Ok(Some(now)) => now.generation == entry.generation,
                        Ok(None) => false,
                        // The roster could not be read: the refusal stands
                        // as Core gave it.
                        Err(_) => true,
                    };
                    if !holds_the_name_still {
                        return Some(Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                            detail: format!(
                                "{} (member {member_id}): the member it was read against no \
                                 longer holds the name, and it is read again against the member \
                                 that holds the name then",
                                fire.attempt.kept()
                            ),
                        }));
                    }
                }
                Some(Ok(LaneDelivery::failed(
                    format!("internal schedule delivery failed (member {member_id}): {error}"),
                    meerkat::DeliveryFailureReason::RuntimeRejected,
                )))
            }
        }
    }
}

/// What the internal lane made of one delivery to a member, with no
/// occurrence in it.
enum LaneDelivery {
    /// The lane took the delivery. `detail` is what the schedule receipt of
    /// a fire keeps of it (the work reference of the internal work lane).
    Delivered { detail: Option<String> },
    /// The delivery ended as a failure of this class.
    Failed {
        detail: String,
        reason: meerkat::DeliveryFailureReason,
    },
    /// The fire was read against the member the lane held in hand, and the
    /// read ended it: the member its schedule was made for, private to a
    /// person, has ended ([`FireRead::Ended`]). Nothing was delivered.
    Ended { detail: String },
    /// A wake only: the read against the member in hand refused it for
    /// good ([`FireRead::Refused`]). Nothing was delivered.
    Refused { detail: String },
}

impl LaneDelivery {
    fn delivered(detail: Option<String>) -> Self {
        Self::Delivered { detail }
    }

    fn failed(detail: String, reason: meerkat::DeliveryFailureReason) -> Self {
        Self::Failed { detail, reason }
    }

    /// The dispatch of the fired occurrence this delivery was made for. A
    /// fire the read against the member in hand ended is answered as the
    /// guard's own read answers it: a delivery whose target is missing
    /// ([`EndedHolderGuardedMobHost::not_delivered`]). That read answers no
    /// fire as refused; were it to, the fire is deferred, as a kept one is.
    fn into_dispatch(
        self,
        occurrence: &meerkat::Occurrence,
        delivery_identity: &meerkat::ScheduleDeliveryIdentity,
    ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
        Ok(match self {
            Self::Delivered { detail } => {
                let mut dispatch = immediate_completed_dispatch(
                    occurrence,
                    Some(delivery_identity.correlation_id.clone()),
                );
                if detail.is_some() {
                    dispatch.receipt.detail = detail;
                }
                dispatch
            }
            Self::Failed { detail, reason } => immediate_delivery_failure(
                occurrence,
                detail,
                reason,
                Some(delivery_identity.correlation_id.clone()),
                None,
            ),
            Self::Ended { detail } => immediate_delivery_failure(
                occurrence,
                detail,
                meerkat::DeliveryFailureReason::TargetMissing,
                Some(delivery_identity.correlation_id.clone()),
                None,
            ),
            Self::Refused { detail } => {
                return Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail });
            }
        })
    }

    /// A missing or unresumable target cannot take a wake here. Neither is
    /// a record that the member ended. Other lane failures leave delivery
    /// pending; only an authority with a terminal record may settle the wake.
    /// A wake the read against the member in hand ended or refused is
    /// answered as the guard's own read answers it
    /// ([`EndedHolderGuardedMobHost::deliver_identity_wake`]).
    fn into_identity_wake(
        self,
    ) -> Result<meerkat::surface::IdentityWakeDelivery, meerkat::ScheduleDomainError> {
        use meerkat::DeliveryFailureReason::{TargetMaterializationFailed, TargetMissing};
        use meerkat::surface::{IdentityWakeDelivery, ScheduleAdmissionOutcome};
        match self {
            Self::Delivered { .. } => Ok(IdentityWakeDelivery::admitted(
                ScheduleAdmissionOutcome::Accepted,
            )),
            Self::Failed {
                detail,
                reason: TargetMissing | TargetMaterializationFailed,
            } => Ok(IdentityWakeDelivery::never_delivered_here(detail)),
            Self::Failed { detail, .. } => {
                Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail })
            }
            Self::Ended { detail } => Ok(IdentityWakeDelivery::ended(detail)),
            Self::Refused { detail } => Ok(IdentityWakeDelivery::refused(detail)),
        }
    }
}

impl SurfaceScheduleMobHost for InternalDeliveryScheduleMobHost {
    fn probe_mob_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 MobTargetBinding,
    ) -> BoxedSend<'async_trait, Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.probe_mob_target_boxed(binding)
    }

    fn deliver_mob_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 MobTargetBinding,
    ) -> BoxedSend<'async_trait, Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_mob_target_boxed(occurrence, identity, binding)
    }

    fn probe_identity_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::TargetProbeOutcome>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.probe_identity_target_boxed(binding)
    }

    fn deliver_identity_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_identity_target_boxed(occurrence, delivery_identity, binding)
    }

    /// A wake outside a fired occurrence for a member of this mob takes the
    /// internal lane, as a fire for the member does; every other wake goes
    /// to the wrapped host. Where the lane has its fires read
    /// ([`LaneFires`]), the wake is read by its schedule against the member
    /// the lane holds in hand, as a fire is ([`FireAttempt::ExpiryWake`]).
    fn deliver_identity_wake<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        schedule_id: &'life1 meerkat::ScheduleId,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::surface::IdentityWakeDelivery>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_identity_wake_boxed(schedule_id, delivery_identity, binding)
    }

    /// The same deliveries as [`Self::deliver_mob_target`] and
    /// [`Self::deliver_identity_target`], with the fire's wake: a fire this
    /// mob's internal lane takes carries the wake's context, and every other
    /// fire goes to the wrapped host with its wake.
    fn deliver_owned_occurrence_with_wake<'life0, 'life1, 'life2, 'life3, 'life4, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        wake: &'life3 meerkat::surface::ScheduledWake<'life4>,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_owned_occurrence_with_wake_boxed(occurrence, delivery_identity, wake)
    }

    /// The mob this lane serves is held by its host: the lane holds the
    /// mob's handle. Any other mob, and an identity that names no member of
    /// a mob, is the wrapped host's to answer. Nothing is read or loaded for
    /// the answer, and it is written to no log.
    fn identity_holding<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobIdentityHolding>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.identity_holding_boxed(binding)
    }

    /// Which member of the mob this lane serves a name names, by that mob's
    /// recorded membership, read on the handle the lane holds; a name in
    /// any other mob is the wrapped host's to answer. The answer is the
    /// member's id as the roster holds it, so a wake for it is delivered
    /// through this lane exactly as a wake for a member named by its id is.
    /// A name is resolved among the members that can hold work themselves
    /// ([`member_named_among_holders_of_work`]). It is written to no log.
    fn member_named<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        mob_id: &'life1 str,
        name: &'life2 str,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobMemberNamed>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.member_named_boxed(mob_id, name)
    }

    /// Which member of the mob this lane serves the id of a holder's member
    /// owner key names, among the members that can hold work themselves,
    /// read on the handle the lane holds as a holder's name is
    /// ([`member_keyed_among_holders_of_work`]); a key of any other mob is
    /// the wrapped host's to answer. A wake the answer lets through is
    /// delivered by the key through this lane, as before. It is written to
    /// no log.
    fn member_keyed<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        mob_id: &'life1 str,
        member_id: &'life2 str,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobMemberNamed>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.member_keyed_boxed(mob_id, member_id)
    }

    /// Which session an identity is in. A member of the mob this lane serves
    /// keeps the provided answer (none here: the session host resolves it);
    /// an identity of any other mob, and one that names no member of a mob,
    /// is the wrapped host's to resolve.
    fn resolve_identity_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'async_trait, Result<Option<meerkat::SessionId>, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.resolve_identity_target_boxed(binding)
    }

    /// The redelivery of a mob target whose earlier attempt recorded its
    /// dispatch. For a direct member send, only the original receipt can
    /// answer an admitted replay. A receipt owned by the wrapped host is
    /// handed to its existing-only path. No member is resolved by name.
    /// Every other mob target is the wrapped host's, whose own record can
    /// prove a late admission: a target of any other mob, and a flow or a
    /// helper of this one, which that host delivers.
    fn deliver_existing_mob_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 MobTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<
        'async_trait,
        Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_existing_mob_target_boxed(occurrence, identity, binding, existing)
    }

    /// The same for an identity target. A plain prompt for a member of the
    /// mob this lane serves is this host's own: an admitted fire is
    /// delivered again through this host's delivery, and a late fire nothing
    /// proves was admitted is answered as never admitted by this host
    /// itself, without asking the wrapped host's probe. Every other identity
    /// target is the wrapped host's: another mob's member, a name alone, a
    /// prompt for this mob's member that brings a system prompt, skills or
    /// instructions of its own, and an action that is no prompt: the fires
    /// its delivery hands on.
    fn deliver_existing_identity_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_existing_identity_target_boxed(occurrence, identity, binding, existing)
    }
}

/// The bodies of [`InternalDeliveryScheduleMobHost`]'s schedule host methods.
///
/// The impl above carries no `#[async_trait]`: each of its methods is the
/// attribute's expansion written out, and hands its body on to the method
/// of the same name here. A body is boxed in a method without lifetime
/// bounds, so the proof that its future is `Send` is made once for the
/// crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl InternalDeliveryScheduleMobHost {
    fn probe_mob_target_boxed<'a>(
        &'a self,
        binding: &'a MobTargetBinding,
    ) -> BoxedSend<'a, Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError>> {
        Box::pin(async move { self.inner.probe_mob_target(binding).await })
    }

    fn deliver_mob_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a MobTargetBinding,
    ) -> BoxedSend<'a, Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_mob_target(binding)
                && let Some(dispatch) = self
                    .deliver_internal_member_wake(occurrence, identity, fire, None)
                    .await
            {
                return dispatch;
            }
            self.inner
                .deliver_mob_target(occurrence, identity, binding)
                .await
        })
    }

    fn probe_identity_target_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::TargetProbeOutcome>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move { self.inner.probe_identity_target(binding).await })
    }

    fn deliver_identity_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_identity_target(binding)
                && let Some(dispatch) = self
                    .deliver_internal_member_prompt(
                        occurrence,
                        delivery_identity,
                        &fire.mob_id,
                        &fire.member_id,
                        fire.content,
                    )
                    .await
            {
                return dispatch.map(Some);
            }
            self.inner
                .deliver_identity_target(occurrence, delivery_identity, binding)
                .await
        })
    }

    fn deliver_identity_wake_boxed<'a>(
        &'a self,
        schedule_id: &'a meerkat::ScheduleId,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'a,
        Result<Option<meerkat::surface::IdentityWakeDelivery>, meerkat::ScheduleDomainError>,
    > {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_identity_target(binding)
                && let Some(delivered) = self
                    .deliver_on_internal_lane(
                        &FireOfALane::expiry_wake(schedule_id),
                        delivery_identity,
                        fire,
                        None,
                        None,
                    )
                    .await
            {
                return delivered
                    .and_then(LaneDelivery::into_identity_wake)
                    .map(Some);
            }
            self.inner
                .deliver_identity_wake(schedule_id, delivery_identity, binding)
                .await
        })
    }

    fn deliver_owned_occurrence_with_wake_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        wake: &'a meerkat::surface::ScheduledWake<'a>,
    ) -> BoxedSend<'a, Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_target(&occurrence.target_snapshot)
                && let Some(dispatch) = self
                    .deliver_internal_member_wake(occurrence, delivery_identity, fire, Some(wake))
                    .await
            {
                return dispatch.map(Some);
            }
            self.inner
                .deliver_owned_occurrence_with_wake(occurrence, delivery_identity, wake)
                .await
        })
    }

    fn identity_holding_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, meerkat::surface::MobIdentityHolding> {
        Box::pin(async move {
            if let Some(named) = parse_mob_member_schedule_identity(binding.identity())
                && self.lane_of(&named.mob_id).is_some()
            {
                return meerkat::surface::MobIdentityHolding::HeldHere;
            }
            self.inner.identity_holding(binding).await
        })
    }

    fn member_named_boxed<'a>(
        &'a self,
        mob_id: &'a str,
        name: &'a str,
    ) -> BoxedSend<'a, meerkat::surface::MobMemberNamed> {
        Box::pin(async move {
            match self.lane_of(mob_id) {
                Some(lane) => member_named_among_holders_of_work(&lane.handle, name).await,
                None => self.inner.member_named(mob_id, name).await,
            }
        })
    }

    fn member_keyed_boxed<'a>(
        &'a self,
        mob_id: &'a str,
        member_id: &'a str,
    ) -> BoxedSend<'a, meerkat::surface::MobMemberNamed> {
        Box::pin(async move {
            match self.lane_of(mob_id) {
                Some(lane) => member_keyed_among_holders_of_work(&lane.handle, member_id).await,
                None => self.inner.member_keyed(mob_id, member_id).await,
            }
        })
    }

    fn resolve_identity_target_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::SessionId>, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            if let Some(named) = parse_mob_member_schedule_identity(binding.identity())
                && self.lane_of(&named.mob_id).is_some()
            {
                return Ok(None);
            }
            self.inner.resolve_identity_target(binding).await
        })
    }

    fn deliver_existing_mob_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a MobTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<'a, Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_mob_target(binding)
                && let Some(lane) = self.lane_of(&fire.mob_id)
            {
                // Core can commit the receipt before the driver persists
                // DispatchAccepted. A late lookup must still observe it.
                let late = existing == meerkat::ExistingDelivery::UnprovenLate;
                if !late && existing != meerkat::ExistingDelivery::Admitted {
                    return Ok(meerkat::ExistingDeliveryAnswer::NotAdmittedPastDeadline);
                }
                let intent = internal_member_intent(&lane.handle, identity, binding)?;
                match member_receipt(&lane.handle, &intent).await? {
                    MemberReceipt::Completed => {
                        return Ok(meerkat::ExistingDeliveryAnswer::Dispatch(
                            recovered_member_dispatch(occurrence, identity),
                        ));
                    }
                    MemberReceipt::Absent if late => {
                        return Ok(meerkat::ExistingDeliveryAnswer::NotAdmittedPastDeadline);
                    }
                    MemberReceipt::Absent => {
                        return Err(member_receipt_deferred("no original member receipt"));
                    }
                    // The private holder guard hands late lookups through
                    // unread. A wrapped Begin may still drive a submission.
                    MemberReceipt::Wrapped if late => {
                        return Err(member_receipt_deferred("wrapped member receipt"));
                    }
                    MemberReceipt::Wrapped => {}
                }
            }
            self.inner
                .deliver_existing_mob_target(occurrence, identity, binding, existing)
                .await
        })
    }

    fn deliver_existing_identity_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<'a, Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_identity_target(binding)
                && self.lane_of(&fire.mob_id).is_some()
            {
                return match existing {
                    meerkat::ExistingDelivery::Admitted => Ok(self
                        .deliver_identity_target(occurrence, identity, binding)
                        .await?
                        .map(meerkat::ExistingDeliveryAnswer::Dispatch)),
                    _ => Ok(Some(
                        meerkat::ExistingDeliveryAnswer::NotAdmittedPastDeadline,
                    )),
                };
            }
            self.inner
                .deliver_existing_identity_target(occurrence, identity, binding, existing)
                .await
        })
    }
}

/// The internal delivery lanes of the mobs a host serves beside its launch
/// mob.
///
/// A schedule fire addressed to a member of the launch's mob takes that
/// mob's internal lane ([`InternalDeliveryScheduleMobHost`]). A fire
/// addressed to a member of another mob the host serves takes that mob's
/// own lane in the same way: its own handle, and the identity runtime
/// attached to it when the fire is delivered. Which mobs the host serves is
/// the mob set's to say: the mob is resolved at the fire, through the
/// resolver the runtime's request doors use, so a mob the set has not
/// loaded is loaded by the fire that addresses it, and nothing is resolved
/// or kept before a fire names such a mob. A fire that names no mob of the
/// host (a mob a member created, an id no mob has) goes to the wrapped
/// host, as before.
///
/// The questions a schedule host asks beside a delivery are answered on the
/// mob set's read that loads nothing. Which session an identity is in is
/// split by the mob: none is resolved here for a member of a mob the set
/// serves or cannot be read for, and an identity of a mob the set says the
/// host does not serve is the wrapped host's to resolve. The redelivery of a
/// fire whose earlier attempt recorded its dispatch is split by what a lane
/// itself delivers ([`LaneFire`]) and by the mob ([`RedeliveryOwner`]). A
/// member's message and a plain prompt of a mob the set serves take the
/// lane's own recovery path. A late fire nothing proves was admitted is
/// never delivered fresh. A direct message can load its mob to read a
/// receipt. Where the set cannot be read,
/// such a fire is deferred, late and unproven or admitted (an admitted one
/// is still delivered through its lane where the mob resolves): nothing
/// final is said, the wrapped host, which holds no record of an admission
/// a lane made, is handed nothing, the occurrence stays owed, and the
/// schedule's misfire rule ends it as it ends every owed occurrence. An
/// admitted fire of a mob the set serves is deferred in the same way where
/// the mob does not resolve now (its store did not load); a first delivery
/// of such a fire is handed to the wrapped host as before. Every other
/// redelivery goes to the wrapped host, whose own record can prove a late
/// admission: a fire of a mob the set says the host does not serve, and a
/// fire the delivery hands to the wrapped host for any mob (a flow, a
/// helper, a prompt with a system prompt, skills or instructions of its
/// own, an identity target that is no prompt). These lanes resolve no mob
/// for a fire of a form they do not deliver; what the wrapped host loads
/// for it is its own. One limit, shared with the launch mob's lane: a
/// message or a plain prompt for a member name the lane finds no identity
/// and no roster entry for is handed to the wrapped host's delivery after
/// the lookup, and its late unproven redelivery keeps the provided answer.
/// The wrapped host delivers by name. A lane that has its fires read hands
/// on no such fire of a schedule that the launch's record, once it has read
/// the mob's journal on for the name to its end, shows was made or last
/// changed under a member private to a person
/// ([`EndedHolderFires::read_with_no_member_in_hand`]).
struct HostMobsInternalDelivery {
    /// What a fire takes that names no mob of the host, and what a mob's
    /// lane falls back to.
    inner: Arc<dyn SurfaceScheduleMobHost>,
    /// Resolves the mobs the host serves.
    mobs: crate::unified_runtime::MobResolver,
    /// What each mob's lane has its fires read by ([`LaneFires`]).
    fires: Option<LaneFires>,
}

/// Whose the redelivery of a fire is, for the lanes of the host's other
/// mobs.
enum RedeliveryOwner {
    /// A fire a lane itself delivers, for a mob the mob set serves.
    Lane,
    /// A fire the delivery hands to the wrapped host, or one for a mob the
    /// mob set says the host does not serve.
    WrappedHost,
    /// A fire a lane itself delivers, for a mob the mob set cannot be read
    /// for: whose it is cannot be said.
    CannotSay,
}

/// The one detail a redelivery is deferred with: where the host's mobs
/// cannot be read, and where an admitted fire's mob does not resolve now
/// (its words name the first case for both). It is the same for every fire,
/// so it names no mob and tells nothing about which mobs exist.
const REDELIVERY_DEFERRED_MOBS_UNREAD: &str =
    "schedule redelivery deferred: the mobs this host serves could not be read";

/// The deferral of a redelivery where the host's mobs cannot be read, or
/// an admitted fire's mob does not resolve now: the occurrence stays owed
/// and is claimed again. One detail for both, so it tells no caller which
/// of the two it was.
fn redelivery_deferred() -> meerkat::ScheduleDomainError {
    meerkat::ScheduleDomainError::DeliveryRepairDeferred {
        detail: REDELIVERY_DEFERRED_MOBS_UNREAD.to_string(),
    }
}

impl HostMobsInternalDelivery {
    /// The schedule mob host of the mob `mob_id`, when the host serves that
    /// mob beside its launch mob. The launch mob's own lane is held by the
    /// host that wraps this one, so the default mob has none here.
    async fn host_of(&self, mob_id: &str) -> Option<InternalDeliveryScheduleMobHost> {
        self.try_host_of(mob_id).await.ok().flatten()
    }

    /// Expiry may delegate to another route only for a mob known not to be
    /// served here. Preserve an unavailable resolver's refusal for that caller.
    async fn try_host_of(
        &self,
        mob_id: &str,
    ) -> Result<Option<InternalDeliveryScheduleMobHost>, crate::unified_runtime::MobResolveError>
    {
        let named = meerkat_mob::MobId::from(mob_id);
        let resolved = self.mobs.resolve(Some(&named)).await?;
        if resolved.is_default() {
            return Ok(None);
        }
        Ok(Some(InternalDeliveryScheduleMobHost {
            inner: Arc::clone(&self.inner),
            lane: MobInternalLane {
                handle: resolved.mob_handle(),
                identity_runtime: resolved.identity_runtime_ref(),
                fires: self.fires.clone(),
            },
        }))
    }

    /// Whether the session question about the mob `mob_id` is the wrapped
    /// host's: only when the mob set says, without a load, that the host
    /// does not serve the mob. A mob the set serves, and one the set cannot
    /// be read for, keep this host's own answer (no session).
    async fn is_the_wrapped_hosts(&self, mob_id: &str) -> bool {
        self.mobs
            .serves_without_a_load(&meerkat_mob::MobId::from(mob_id))
            .await
            == Some(false)
    }

    /// Whose the redelivery of a target is, where `fire` is what a lane
    /// itself delivers of it (`None`: nothing, the delivery hands it to the
    /// wrapped host). Read from the mob set without a load.
    async fn redelivery_owner(&self, fire: Option<&LaneFire<'_>>) -> RedeliveryOwner {
        let Some(fire) = fire else {
            return RedeliveryOwner::WrappedHost;
        };
        let mob_id = meerkat_mob::MobId::from(fire.mob_id.as_ref());
        // The launch lane already checked its own ledger. A direct send it
        // hands through here belongs to the wrapped host.
        if fire.direct.is_some()
            && self
                .mobs
                .resolve_if_loaded(&mob_id)
                .is_some_and(|mob| mob.is_default())
        {
            return RedeliveryOwner::WrappedHost;
        }
        match self.mobs.serves_without_a_load(&mob_id).await {
            Some(true) => RedeliveryOwner::Lane,
            Some(false) => RedeliveryOwner::WrappedHost,
            None => RedeliveryOwner::CannotSay,
        }
    }

    /// The lane that checks the original admission: the lane of
    /// the fire's mob, where the mob resolves (a resolve loads a mob the
    /// set has not loaded, as a fire does). `None` where it does not
    /// resolve now: the set could not be read and the mob resolves no lane
    /// either (the two are separate reads: a resolve runs a pass of its
    /// own, and reads the mob's record again), or the set serves the mob
    /// and its store did not load. The redelivery is deferred then: the
    /// stable-key admission that answers a replay is the lane's, so the
    /// fire is not handed to the wrapped host, which holds no record of it.
    async fn lane_for_recovery(
        &self,
        fire: Option<&LaneFire<'_>>,
    ) -> Option<InternalDeliveryScheduleMobHost> {
        self.host_of(&fire?.mob_id).await
    }
}

impl SurfaceScheduleMobHost for HostMobsInternalDelivery {
    fn probe_mob_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 MobTargetBinding,
    ) -> BoxedSend<'async_trait, Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.probe_mob_target_boxed(binding)
    }

    fn deliver_mob_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 MobTargetBinding,
    ) -> BoxedSend<'async_trait, Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_mob_target_boxed(occurrence, identity, binding)
    }

    fn probe_identity_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::TargetProbeOutcome>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.probe_identity_target_boxed(binding)
    }

    fn deliver_identity_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_identity_target_boxed(occurrence, delivery_identity, binding)
    }

    /// The same routing for a wake outside a fired occurrence: a wake for a
    /// member of another mob the host serves goes to that mob's lane, and
    /// every other wake to the wrapped host, each with the schedule's id.
    fn deliver_identity_wake<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        schedule_id: &'life1 meerkat::ScheduleId,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::surface::IdentityWakeDelivery>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_identity_wake_boxed(schedule_id, delivery_identity, binding)
    }

    /// The same routing as [`Self::deliver_mob_target`] and
    /// [`Self::deliver_identity_target`], with the fire's wake: a fire a
    /// lane itself delivers, addressed to a member of another mob the host
    /// serves, goes to that mob's lane with its wake, and every other fire
    /// to the wrapped host. No mob is resolved, and so none is loaded, for
    /// a fire of a form no lane delivers.
    fn deliver_owned_occurrence_with_wake<'life0, 'life1, 'life2, 'life3, 'life4, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        delivery_identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        wake: &'life3 meerkat::surface::ScheduledWake<'life4>,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        'life4: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_owned_occurrence_with_wake_boxed(occurrence, delivery_identity, wake)
    }

    /// Whether the host holds the mob of the member `binding` names, from
    /// the mob set's own read of the mobs it serves, which builds and loads
    /// nothing: a mob the set serves, loaded or stored and not loaded, is
    /// held here. A mob the set does not serve is the wrapped host's to
    /// answer, and so is an identity that names no member of a mob. Where
    /// the set cannot be read, the answer is never "not held here": the
    /// wrapped host's "held here" stands, and whatever else it says is
    /// "cannot say". The answer is written to no log.
    fn identity_holding<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobIdentityHolding>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.identity_holding_boxed(binding)
    }

    /// Which member of a mob a name names. For a mob the host serves beside
    /// its launch mob, the mob is resolved as a fire for one of its members
    /// resolves it, which loads a mob the set has not loaded, and its lane
    /// answers from that mob's recorded membership. A name in a mob the set
    /// says the host does not serve is the wrapped host's to answer. Where
    /// the mob could not be served for the question, it is asked again: the
    /// host has the mob and cannot read it now. The answer is written to no
    /// log.
    fn member_named<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        mob_id: &'life1 str,
        name: &'life2 str,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobMemberNamed>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.member_named_boxed(mob_id, name)
    }

    /// Which member of a mob the id of a holder's member owner key names,
    /// routed as a holder's name is ([`Self::member_named`]): the lane of a
    /// mob the host serves beside its launch mob answers, which loads a mob
    /// the set has not loaded; a key of a mob the set says the host does
    /// not serve is the wrapped host's; and where the mob could not be
    /// served for the question, it is asked again. The answer is written
    /// to no log.
    fn member_keyed<'life0, 'life1, 'life2, 'async_trait>(
        &'life0 self,
        mob_id: &'life1 str,
        member_id: &'life2 str,
    ) -> BoxedSend<'async_trait, meerkat::surface::MobMemberNamed>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        Self: 'async_trait,
    {
        self.member_keyed_boxed(mob_id, member_id)
    }

    /// Which session an identity is in. A member of a mob the host serves
    /// keeps the provided answer (none here: the session host resolves it);
    /// an identity of a mob the set says the host does not serve, and one
    /// that names no member of a mob, is the wrapped host's to resolve.
    fn resolve_identity_target<'life0, 'life1, 'async_trait>(
        &'life0 self,
        binding: &'life1 meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'async_trait, Result<Option<meerkat::SessionId>, meerkat::ScheduleDomainError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.resolve_identity_target_boxed(binding)
    }

    /// The redelivery of a mob target whose earlier attempt recorded its
    /// dispatch. A member's message for a mob the host serves is recovered
    /// from the original receipt through that mob's lane. A late fire
    /// nothing proves was admitted can load the mob to read that receipt,
    /// without submitting work. Where the mob set cannot be read, it is deferred, late
    /// or admitted: the occurrence stays owed, nothing final is said about
    /// a mob this host cannot tell is its own, and the wrapped host, which
    /// holds no record of a lane's admission, is not handed an admitted
    /// fire to deliver fresh (an admitted one is still delivered through
    /// its lane where the mob resolves). An admitted fire of a mob the set
    /// serves that does not resolve now (its store did not load) is
    /// deferred in the same way. Every other mob target is the wrapped
    /// host's, whose own record can prove a late admission: a target of a
    /// mob the set says the host does not serve, and a flow or a helper of
    /// any mob, which that host delivers.
    fn deliver_existing_mob_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 MobTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<
        'async_trait,
        Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_existing_mob_target_boxed(occurrence, identity, binding, existing)
    }

    /// The same for an identity target. A plain prompt for a member of a
    /// mob the host serves is this host's own: an admitted fire is delivered
    /// again through this host's delivery, and a late fire nothing proves
    /// was admitted is answered as never admitted by this host itself,
    /// without asking the wrapped host's probe about a mob that host does
    /// not hold. Where the mob set cannot be read, such a fire is deferred,
    /// late or admitted, as a mob target is. Every other identity target is
    /// the wrapped host's: a member of a mob the set says the host does not
    /// serve, a name alone, a prompt that brings a system prompt, skills or
    /// instructions of its own, and an action that is no prompt: the fires
    /// its delivery hands on.
    fn deliver_existing_identity_target<'life0, 'life1, 'life2, 'life3, 'async_trait>(
        &'life0 self,
        occurrence: &'life1 meerkat::Occurrence,
        identity: &'life2 meerkat::ScheduleDeliveryIdentity,
        binding: &'life3 meerkat::IdentityTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<
        'async_trait,
        Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        'life2: 'async_trait,
        'life3: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_existing_identity_target_boxed(occurrence, identity, binding, existing)
    }
}

/// The bodies of [`HostMobsInternalDelivery`]'s schedule host methods.
///
/// The impl above carries no `#[async_trait]`: each of its methods is the
/// attribute's expansion written out, and hands its body on to the method
/// of the same name here. A body is boxed in a method without lifetime
/// bounds, so the proof that its future is `Send` is made once for the
/// crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl HostMobsInternalDelivery {
    fn probe_mob_target_boxed<'a>(
        &'a self,
        binding: &'a MobTargetBinding,
    ) -> BoxedSend<'a, Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError>> {
        Box::pin(async move { self.inner.probe_mob_target(binding).await })
    }

    fn deliver_mob_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a MobTargetBinding,
    ) -> BoxedSend<'a, Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_mob_target(binding)
                && let Some(host) = self.host_of(&fire.mob_id).await
            {
                return host.deliver_mob_target(occurrence, identity, binding).await;
            }
            self.inner
                .deliver_mob_target(occurrence, identity, binding)
                .await
        })
    }

    fn probe_identity_target_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::TargetProbeOutcome>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move { self.inner.probe_identity_target(binding).await })
    }

    fn deliver_identity_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_identity_target(binding)
                && let Some(host) = self.host_of(&fire.mob_id).await
            {
                return host
                    .deliver_identity_target(occurrence, delivery_identity, binding)
                    .await;
            }
            self.inner
                .deliver_identity_target(occurrence, delivery_identity, binding)
                .await
        })
    }

    fn deliver_identity_wake_boxed<'a>(
        &'a self,
        schedule_id: &'a meerkat::ScheduleId,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<
        'a,
        Result<Option<meerkat::surface::IdentityWakeDelivery>, meerkat::ScheduleDomainError>,
    > {
        Box::pin(async move {
            use crate::unified_runtime::MobResolveError;
            if let Some(fire) = lane_fire_of_identity_target(binding) {
                match self.try_host_of(&fire.mob_id).await {
                    Ok(Some(host)) => {
                        return host
                            .deliver_identity_wake(schedule_id, delivery_identity, binding)
                            .await;
                    }
                    Ok(None) | Err(MobResolveError::NotHosted { .. }) => {}
                    Err(MobResolveError::Unavailable { .. }) => {
                        return Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred {
                            detail: "schedule expiry deferred: the target mob could not be served"
                                .to_string(),
                        });
                    }
                }
            }
            self.inner
                .deliver_identity_wake(schedule_id, delivery_identity, binding)
                .await
        })
    }

    fn deliver_owned_occurrence_with_wake_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        delivery_identity: &'a meerkat::ScheduleDeliveryIdentity,
        wake: &'a meerkat::surface::ScheduledWake<'a>,
    ) -> BoxedSend<'a, Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            if let Some(fire) = lane_fire_of_target(&occurrence.target_snapshot)
                && let Some(host) = self.host_of(&fire.mob_id).await
            {
                return host
                    .deliver_owned_occurrence_with_wake(occurrence, delivery_identity, wake)
                    .await;
            }
            self.inner
                .deliver_owned_occurrence_with_wake(occurrence, delivery_identity, wake)
                .await
        })
    }

    fn identity_holding_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, meerkat::surface::MobIdentityHolding> {
        Box::pin(async move {
            use meerkat::surface::MobIdentityHolding;
            let Some(named) = parse_mob_member_schedule_identity(binding.identity()) else {
                return self.inner.identity_holding(binding).await;
            };
            let served = self
                .mobs
                .serves_without_a_load(&meerkat_mob::MobId::from(named.mob_id.as_str()))
                .await;
            if served == Some(true) {
                return MobIdentityHolding::HeldHere;
            }
            match (served, self.inner.identity_holding(binding).await) {
                (Some(_), wrapped) => wrapped,
                (None, MobIdentityHolding::HeldHere) => MobIdentityHolding::HeldHere,
                (None, _) => MobIdentityHolding::CannotSay,
            }
        })
    }

    fn member_named_boxed<'a>(
        &'a self,
        mob_id: &'a str,
        name: &'a str,
    ) -> BoxedSend<'a, meerkat::surface::MobMemberNamed> {
        Box::pin(async move {
            use crate::unified_runtime::MobResolveError;
            match self.try_host_of(mob_id).await {
                Ok(Some(host)) => host.member_named(mob_id, name).await,
                Ok(None) | Err(MobResolveError::NotHosted { .. }) => {
                    self.inner.member_named(mob_id, name).await
                }
                Err(MobResolveError::Unavailable { .. }) => {
                    meerkat::surface::MobMemberNamed::NotNow
                }
            }
        })
    }

    fn member_keyed_boxed<'a>(
        &'a self,
        mob_id: &'a str,
        member_id: &'a str,
    ) -> BoxedSend<'a, meerkat::surface::MobMemberNamed> {
        Box::pin(async move {
            use crate::unified_runtime::MobResolveError;
            match self.try_host_of(mob_id).await {
                Ok(Some(host)) => host.member_keyed(mob_id, member_id).await,
                Ok(None) | Err(MobResolveError::NotHosted { .. }) => {
                    self.inner.member_keyed(mob_id, member_id).await
                }
                Err(MobResolveError::Unavailable { .. }) => {
                    meerkat::surface::MobMemberNamed::NotNow
                }
            }
        })
    }

    fn resolve_identity_target_boxed<'a>(
        &'a self,
        binding: &'a meerkat::IdentityTargetBinding,
    ) -> BoxedSend<'a, Result<Option<meerkat::SessionId>, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            if let Some(named) = parse_mob_member_schedule_identity(binding.identity())
                && !self.is_the_wrapped_hosts(&named.mob_id).await
            {
                return Ok(None);
            }
            self.inner.resolve_identity_target(binding).await
        })
    }

    fn deliver_existing_mob_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a MobTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<'a, Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError>> {
        Box::pin(async move {
            let fire = lane_fire_of_mob_target(binding);
            let lane;
            let owner: &dyn SurfaceScheduleMobHost =
                match (self.redelivery_owner(fire.as_ref()).await, existing) {
                    (RedeliveryOwner::WrappedHost, _) => self.inner.as_ref(),
                    (
                        RedeliveryOwner::Lane | RedeliveryOwner::CannotSay,
                        meerkat::ExistingDelivery::Admitted,
                    )
                    | (RedeliveryOwner::Lane, meerkat::ExistingDelivery::UnprovenLate) => {
                        lane = self
                            .lane_for_recovery(fire.as_ref())
                            .await
                            .ok_or_else(redelivery_deferred)?;
                        &lane
                    }
                    (RedeliveryOwner::Lane, _) => {
                        return Ok(meerkat::ExistingDeliveryAnswer::NotAdmittedPastDeadline);
                    }
                    (RedeliveryOwner::CannotSay, _) => return Err(redelivery_deferred()),
                };
            owner
                .deliver_existing_mob_target(occurrence, identity, binding, existing)
                .await
        })
    }

    fn deliver_existing_identity_target_boxed<'a>(
        &'a self,
        occurrence: &'a meerkat::Occurrence,
        identity: &'a meerkat::ScheduleDeliveryIdentity,
        binding: &'a meerkat::IdentityTargetBinding,
        existing: meerkat::ExistingDelivery,
    ) -> BoxedSend<'a, Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError>>
    {
        Box::pin(async move {
            let fire = lane_fire_of_identity_target(binding);
            match (self.redelivery_owner(fire.as_ref()).await, existing) {
                (RedeliveryOwner::WrappedHost, existing) => {
                    self.inner
                        .deliver_existing_identity_target(occurrence, identity, binding, existing)
                        .await
                }
                (
                    RedeliveryOwner::Lane | RedeliveryOwner::CannotSay,
                    meerkat::ExistingDelivery::Admitted,
                ) => match self.lane_for_recovery(fire.as_ref()).await {
                    Some(lane) => Ok(lane
                        .deliver_identity_target(occurrence, identity, binding)
                        .await?
                        .map(meerkat::ExistingDeliveryAnswer::Dispatch)),
                    None => Err(redelivery_deferred()),
                },
                (RedeliveryOwner::Lane, _) => Ok(Some(
                    meerkat::ExistingDeliveryAnswer::NotAdmittedPastDeadline,
                )),
                (RedeliveryOwner::CannotSay, _) => Err(redelivery_deferred()),
            }
        })
    }
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn spawn_schedule_host<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    schedule_service: ScheduleService,
    mob_state: Option<Arc<MobMcpState>>,
    mob_handle: MobHandle,
    runnable_host: Option<Arc<dyn meerkat::ScheduleRunnableHost>>,
    workgraph_service: Option<meerkat::WorkGraphService>,
    owner_id: impl Into<String>,
) -> Option<ScheduleHostHandle> {
    spawn_schedule_host_with_identity_runtime(
        service,
        adapter,
        schedule_service,
        mob_state,
        mob_handle,
        None,
        runnable_host,
        workgraph_service,
        owner_id,
    )
}

/// Identity-aware schedule host. Generated member aliases are dispatched
/// through the durable runtime instead of the raw member plane.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn spawn_schedule_host_with_identity_runtime<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    schedule_service: ScheduleService,
    mob_state: Option<Arc<MobMcpState>>,
    mob_handle: MobHandle,
    identity_runtime: Option<Arc<crate::identity_first::IdentityRuntime>>,
    runnable_host: Option<Arc<dyn meerkat::ScheduleRunnableHost>>,
    workgraph_service: Option<meerkat::WorkGraphService>,
    owner_id: impl Into<String>,
) -> Option<ScheduleHostHandle> {
    spawn_schedule_host_over_host_mobs(
        service,
        adapter,
        schedule_service,
        mob_state,
        mob_handle,
        identity_runtime,
        None,
        None,
        runnable_host,
        workgraph_service,
        owner_id,
    )
}

/// The schedule mob host of a launch over `inner`, the host of its mob set:
/// the launch mob's internal lane, and under it, with `host_mobs`, the lanes
/// of the other mobs the host serves. What neither takes goes to `inner`.
/// With `fires`, each lane has a fire read against the member it holds in
/// hand before it delivers it ([`LaneFires`]).
pub(crate) fn launch_mob_host_over(
    inner: Arc<dyn SurfaceScheduleMobHost>,
    mob_handle: MobHandle,
    identity_runtime: Option<Arc<crate::identity_first::IdentityRuntime>>,
    host_mobs: Option<crate::unified_runtime::MobResolver>,
    fires: Option<LaneFires>,
) -> Arc<dyn SurfaceScheduleMobHost> {
    // A fire for a member of another mob the host serves takes that mob's
    // own internal lane; every other fire that is not the launch mob's
    // goes to the stock host as before.
    let inner: Arc<dyn SurfaceScheduleMobHost> = match host_mobs {
        Some(mobs) => Arc::new(HostMobsInternalDelivery {
            inner,
            mobs,
            fires: fires.clone(),
        }),
        None => inner,
    };
    // Member-addressed deliveries take the INTERNAL work lane (schedule
    // delivery to a mob member is mob coordination, not external ingress),
    // so internal-only members receive their own schedules.
    Arc::new(InternalDeliveryScheduleMobHost {
        inner,
        lane: MobInternalLane {
            handle: mob_handle,
            identity_runtime,
            fires,
        },
    })
}

/// The schedule mob host a launch hands its schedule firing host: the lanes
/// over `inner`, the host of its mob set ([`launch_mob_host_over`]), and in
/// front of them, with `ended_holders`, the guard
/// ([`guard_mob_schedule_fires`]). With the guard, each lane has a fire read
/// again against the member it holds in hand, with the same guard, before
/// it delivers it. The one composition of the three: the launch's
/// ([`spawn_schedule_host_over_host_mobs`]), and the one a row asks when it
/// asks what a gateway's mob host answers.
pub(crate) fn guarded_launch_mob_host_over(
    inner: Arc<dyn SurfaceScheduleMobHost>,
    mob_handle: MobHandle,
    identity_runtime: Option<Arc<crate::identity_first::IdentityRuntime>>,
    host_mobs: Option<crate::unified_runtime::MobResolver>,
    ended_holders: Option<EndedHolderFires>,
    schedule_service: &ScheduleService,
) -> Arc<dyn SurfaceScheduleMobHost> {
    // A lane reads a fire again against the member it holds in hand, with
    // the same guard, before it delivers it.
    let lane_fires = ended_holders
        .clone()
        .map(|fires| LaneFires::new(fires, schedule_service.clone()));
    let mob_host = launch_mob_host_over(inner, mob_handle, identity_runtime, host_mobs, lane_fires);
    // A fire addressed to a name is read against the record of who held
    // the name before any lane takes it, and a holder a wait would wake is
    // judged there too.
    match ended_holders {
        Some(fires) => guard_mob_schedule_fires(mob_host, fires, schedule_service.clone()),
        None => mob_host,
    }
}

/// [`spawn_schedule_host_with_identity_runtime`] for a launch whose host
/// may serve further mobs: with `host_mobs`, the resolver of the launch's
/// runtime, a fire addressed to a member of another mob the host serves is
/// delivered through that mob's own internal lane
/// ([`HostMobsInternalDelivery`]). Without it only the launch's mob has an
/// internal lane. With `ended_holders`, a fire addressed to a name is first
/// read against the launch's record of who held the name
/// ([`EndedHolderFires`]).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_schedule_host_over_host_mobs<B: SessionAgentBuilder + 'static>(
    service: Arc<PersistentSessionService<B>>,
    adapter: Arc<MeerkatMachine>,
    schedule_service: ScheduleService,
    mob_state: Option<Arc<MobMcpState>>,
    mob_handle: MobHandle,
    identity_runtime: Option<Arc<crate::identity_first::IdentityRuntime>>,
    host_mobs: Option<crate::unified_runtime::MobResolver>,
    ended_holders: Option<EndedHolderFires>,
    runnable_host: Option<Arc<dyn meerkat::ScheduleRunnableHost>>,
    workgraph_service: Option<meerkat::WorkGraphService>,
    owner_id: impl Into<String>,
) -> Option<ScheduleHostHandle> {
    let inner_mob_host: Arc<dyn SurfaceScheduleMobHost> = match mob_state {
        Some(state) => Arc::new(MobMcpScheduleHost::new(state)),
        None => Arc::new(NoopScheduleMobHost::new(
            "scheduled mob targets are not supported: no mob runtime",
        )),
    };
    let mob_host = guarded_launch_mob_host_over(
        inner_mob_host,
        mob_handle,
        identity_runtime,
        host_mobs,
        ended_holders,
        &schedule_service,
    );
    // meerkat 0.7.13 (upstream ask 10): thread a host-runnable registry so
    // host-registered runnables (e.g. the memory steward's dream) can be
    // driven as schedule occurrences. `None` keeps mob/session targets only.
    // meerkat 0.7.23: the runtime-backed session host injects the WorkGraph
    // attention projection at apply time when given a WorkGraphService, so
    // scheduled turns on goal-bound sessions carry the scoped tool overlay.
    spawn_runtime_backed_schedule_host_with_mobs(
        service,
        adapter,
        Config::default(),
        schedule_service,
        SessionBuildOptions::default(),
        mob_host,
        runnable_host,
        workgraph_service,
        owner_id,
    )
}

/// Cadence and sensitivity for [`spawn_schedule_claim_watchdog`].
#[derive(Debug, Clone, Copy)]
pub struct ScheduleClaimWatchdogConfig {
    /// Delay between probes.
    pub poll_interval: Duration,
    /// A pending occurrence under an active schedule due longer ago than this
    /// counts as stalled.
    pub overdue_threshold: Duration,
    /// While unhealthy with an unchanged report, re-log every Nth poll.
    pub heartbeat_polls: u32,
}

impl Default for ScheduleClaimWatchdogConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_mins(1),
            overdue_threshold: Duration::from_mins(2),
            heartbeat_polls: 10,
        }
    }
}

/// Verdict from one firing-pipeline probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleFiringProbe {
    Healthy,
    /// Active overdue work is not delivering.
    Stalled {
        report: String,
    },
    /// Reads or parent attribution failed. This is neither a confirmed
    /// active-work stall nor evidence of health.
    Incomplete {
        report: String,
    },
}

impl ScheduleFiringProbe {
    pub(crate) fn log_at_boot(&self, config: ScheduleClaimWatchdogConfig) {
        match self {
            Self::Healthy => tracing::info!("schedule firing pipeline healthy at boot"),
            Self::Stalled { report } => tracing::warn!(
                %report,
                poll_interval_secs = config.poll_interval.as_secs(),
                "schedule firing pipeline is not delivering at boot; the resident claim \
                 watchdog re-probes on its cadence and escalates to ERROR if this persists \
                 (a restart backlog clears on the first host ticks)"
            ),
            Self::Incomplete { report } => tracing::error!(
                %report,
                "schedule firing pipeline observation incomplete at boot"
            ),
        }
    }
}

/// One read-only projection, rebuilt each probe. Only the schedule owner's
/// typed phase attributes work; an absent parent is never a tombstone.
#[derive(Default)]
struct PendingScheduleAttribution<'a> {
    active: Vec<&'a Occurrence>,
    paused: usize,
    deleted: usize,
    unresolved: Vec<&'a Occurrence>,
}

impl<'a> PendingScheduleAttribution<'a> {
    fn observe(
        schedules: &[Schedule],
        occurrences: &'a [Occurrence],
        overdue_before: chrono::DateTime<chrono::Utc>,
    ) -> Self {
        let phases: BTreeMap<_, _> = schedules
            .iter()
            .map(|schedule| (&schedule.schedule_id, schedule.phase))
            .collect();
        let mut attribution = Self::default();
        for occurrence in occurrences {
            // The store's due-before filter is inclusive; the watchdog's
            // threshold promises strictly more than this much lateness.
            if occurrence.phase != OccurrencePhase::Pending
                || occurrence.due_at_utc >= overdue_before
            {
                continue;
            }
            match phases.get(&occurrence.schedule_id) {
                Some(SchedulePhase::Active) => attribution.active.push(occurrence),
                Some(SchedulePhase::Paused) => attribution.paused += 1,
                Some(SchedulePhase::Deleted) => attribution.deleted += 1,
                None => attribution.unresolved.push(occurrence),
            }
        }
        attribution
    }
}

impl std::fmt::Display for PendingScheduleAttribution<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "overdue pending attribution: active={}, paused={}, deleted={}, unresolved={}",
            self.active.len(),
            self.paused,
            self.deleted,
            self.unresolved.len(),
        )?;
        for occurrence in self.unresolved.iter().take(5) {
            write!(
                f,
                "; occurrence {}: parent schedule {} missing from the authoritative \
                 listing; attribution unresolved",
                occurrence.occurrence_id, occurrence.schedule_id,
            )?;
        }
        if self.unresolved.len() > 5 {
            f.write_str("; further unresolved parent rows elided")?;
        }
        Ok(())
    }
}

/// The store's own answer to "does any host currently hold this realm's
/// singular schedule firing authority?"
///
/// meerkat 0.8.22 fences `claim_due_occurrences` behind a store-issued
/// executor lease, and `observe_executor_lease` is its deliberately
/// NON-AUTHORIZING read: the observation carries no bearer token, so taking
/// it can never grant, steal, or disturb the live driver's claim authority.
/// Meta uses it to STATE durable firing-host liveness instead of inferring
/// it from "nothing got claimed, so the driver must be dead".
///
/// This is evidence about the whole realm store, not about this process: the
/// lease is singular per store, so a held lease can belong to another
/// gateway. It is therefore not a substitute for the process-local firing
/// host binding, which answers a different question (does a driver live in
/// THIS process) for a different purpose (the firing-intent write gate).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleFiringAuthority {
    /// A host holds the executor lease at the store's own clock.
    ///
    /// A BOUNDED fact, not proof of liveness: it says the holder renewed
    /// inside its lease window (60s by default), so a host that died within
    /// the last lease period still reads `Held` until that lease expires.
    /// Callers that report this to a human must say so - a crashed
    /// predecessor and a healthy driver are indistinguishable here.
    Held {
        /// Executor incarnation identity, not a stable host name: a
        /// restarted process mints a new one.
        owner_id: String,
        /// Monotonic liveness epoch the store advances on every takeover.
        fencing_token: u64,
        /// Lease remaining, measured entirely on the store's clock (the
        /// observation carries the store's `now`, so this never mixes clocks
        /// with the observing process).
        expires_in_secs: i64,
    },
    /// No host holds the lease at the store's own clock. Instantaneous: a
    /// host that has only just spawned acquires on its FIRST tick, so a
    /// vacancy read at boot is not yet evidence of a dead driver.
    Vacant,
    /// The store cannot answer: a pre-lease schedule store, a custom store
    /// that does not implement the read, or a transient store failure. This
    /// is evidence for neither side and must never be reported as vacancy.
    Unobservable { detail: String },
}

/// Read durable firing-host liveness straight from the store.
///
/// Never fails: an unanswerable store is a typed [`ScheduleFiringAuthority`]
/// variant rather than an error, because every caller here is a diagnostic
/// that must keep reporting the rest of its verdict.
pub async fn observe_schedule_firing_authority(
    schedule_service: &ScheduleService,
) -> ScheduleFiringAuthority {
    match schedule_service.firing_host_status().await {
        Ok(observation) => {
            // The store's clock, captured before the active holder is moved
            // out: expiry is computed store-clock against store-clock, never
            // against this process's wall time.
            let store_now_utc = observation.store_now_utc;
            match observation.active {
                Some(active) => ScheduleFiringAuthority::Held {
                    fencing_token: active.fencing_token,
                    expires_in_secs: (active.expires_at_utc - store_now_utc).num_seconds(),
                    owner_id: active.owner_id,
                },
                None => ScheduleFiringAuthority::Vacant,
            }
        }
        Err(error) => ScheduleFiringAuthority::Unobservable {
            detail: error.to_string(),
        },
    }
}

fn triage_poisoned_rows(
    store_path: &Path,
    table: &str,
    id_column: &str,
    json_column: &str,
    parse: impl Fn(&[u8]) -> Result<(), String>,
) -> Vec<String> {
    // Passive diagnostic read of meerkat-schedule's tables: the `ReadOnly`
    // profile never creates, never converts the journal mode, and cannot
    // write.
    let conn = match meerkat_sqlite::open(store_path, meerkat_sqlite::ConnectionProfile::ReadOnly) {
        Ok(conn) => conn,
        Err(err) => return vec![format!("(row triage unavailable: {err})")],
    };
    let sql = format!("SELECT {id_column}, {json_column} FROM {table}");
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(err) => return vec![format!("(row triage query failed: {err})")],
    };
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
    });
    let mut poisoned = Vec::new();
    if let Ok(rows) = rows {
        for row in rows.flatten() {
            let (id, bytes) = row;
            if let Err(err) = parse(&bytes) {
                poisoned.push(format!("{table}.{id_column}={id}: {err}"));
                if poisoned.len() >= 5 {
                    poisoned.push(format!("(further poisoned {table} rows elided)"));
                    break;
                }
            }
        }
    }
    poisoned
}

/// Probe whether the schedule firing pipeline can actually deliver, and if
/// not, name the reason — down to the poisoned row where possible.
///
/// Born on a downstream app on 0.7.24, where a tick aborted wholesale on the FIRST
/// poisoned row anywhere in the store and the host discarded the error: 31
/// pending occurrences sat with `lease_expires_at_ms=NULL` and nothing in
/// any log. meerkat 0.8.11 fixed the starvation half — the driver's listing
/// (`list_with_row_faults`) and claim scan now skip poisoned rows as typed
/// per-row faults and the host logs the fault fingerprint — but the loss
/// half remains: a poisoned row can never be claimed or listed, so ITS work
/// silently never fires, and the plain all-or-nothing reads every other
/// surface uses (`service.list()`, `store.list_occurrences()`) still fail
/// wholesale on it. This probe stays as the read-only belt-and-suspenders
/// that names the row.
///
/// meerkat 0.8.22 removes the guesswork from the OTHER half of the verdict:
/// when due work is unclaimed, the probe asks the store who holds the
/// singular executor lease ([`observe_schedule_firing_authority`]) instead of
/// inferring a dead driver. Everything here remains a read - the lease
/// observation carries no bearer token, so this probe still cannot claim,
/// transition, or race the real driver.
pub async fn probe_schedule_firing_pipeline(
    schedule_service: &ScheduleService,
    store_path: &Path,
    overdue_threshold: Duration,
) -> ScheduleFiringProbe {
    let now = match schedule_service.store().get_store_time_utc().await {
        Ok(now) => now,
        Err(err) => {
            return ScheduleFiringProbe::Incomplete {
                report: format!("schedule store clock read failed: {err}; observation incomplete"),
            };
        }
    };
    probe_schedule_firing_pipeline_at(schedule_service, store_path, overdue_threshold, now).await
}

async fn probe_schedule_firing_pipeline_at(
    schedule_service: &ScheduleService,
    store_path: &Path,
    overdue_threshold: Duration,
    now: chrono::DateTime<chrono::Utc>,
) -> ScheduleFiringProbe {
    // 1. One poisoned schedule row fails the whole all-or-nothing list. The
    // 0.8.11 driver tolerates it per-row (its own listing skips the row
    // typed), but the poisoned schedule itself can never fire and every
    // list-backed surface (tools, RPC, console) is blind until it is
    // repaired.
    // Include tombstones: list() hides Deleted parents, which would make
    // their leftover pending rows indistinguishable from missing evidence.
    let schedules = match schedule_service
        .list_filtered(ScheduleFilter {
            include_deleted: true,
            ..ScheduleFilter::default()
        })
        .await
    {
        Ok(schedules) => schedules,
        Err(err) => {
            let mut report = format!(
                "schedule list is failing (one poisoned schedule row fails the whole read); \
             the firing driver skips the row as a typed fault, so that schedule will \
             never fire and list-backed surfaces are blind until it is repaired: {err}; \
             parent attribution unresolved; observation incomplete"
            );
            let poisoned = triage_poisoned_rows(
                store_path,
                "schedule_schedules",
                "schedule_id",
                "schedule_json",
                |bytes| {
                    serde_json::from_slice::<Schedule>(bytes)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                },
            );
            if !poisoned.is_empty() {
                report.push_str(&format!("; poisoned rows: {}", poisoned.join("; ")));
            }
            return ScheduleFiringProbe::Incomplete { report };
        }
    };

    // 2. The claim scan's poison surface: it deserializes every occurrence.
    let store = schedule_service.store();
    let overdue_before = now
        - chrono::Duration::from_std(overdue_threshold)
            .unwrap_or_else(|_| chrono::Duration::seconds(120));
    let pending_overdue = match store
        .list_occurrences(OccurrenceFilter {
            phase: Some(OccurrencePhase::Pending),
            include_terminal: false,
            due_before_utc: Some(overdue_before),
            ..OccurrenceFilter::default()
        })
        .await
    {
        Ok(occurrences) => occurrences,
        Err(err) => {
            let mut report = format!(
                "occurrence scan is failing (one poisoned due-window occurrence row fails \
                 the whole read); the firing driver's claim skips the row as a typed \
                 fault, so that occurrence will never fire until it is repaired: {err}; \
                 overdue parent attribution unresolved; observation incomplete"
            );
            let poisoned = triage_poisoned_rows(
                store_path,
                "schedule_occurrences",
                "occurrence_id",
                "occurrence_json",
                |bytes| {
                    serde_json::from_slice::<Occurrence>(bytes)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                },
            );
            if !poisoned.is_empty() {
                report.push_str(&format!("; poisoned rows: {}", poisoned.join("; ")));
            }
            return ScheduleFiringProbe::Incomplete { report };
        }
    };

    let attribution =
        PendingScheduleAttribution::observe(&schedules, &pending_overdue, overdue_before);
    tracing::debug!(
        active = attribution.active.len(),
        paused = attribution.paused,
        deleted = attribution.deleted,
        unresolved = attribution.unresolved.len(),
        "schedule overdue pending parent attribution (paused/deleted work is intentionally non-runnable)"
    );
    let Some(oldest_due) = attribution.active.iter().map(|o| o.due_at_utc).min() else {
        return if attribution.unresolved.is_empty() {
            ScheduleFiringProbe::Healthy
        } else {
            ScheduleFiringProbe::Incomplete {
                report: format!("{attribution}; observation incomplete"),
            }
        };
    };

    // 3. Only active-parent overdue work supports a claim-stall diagnosis.
    // Paused/deleted rows remain untouched, and unresolved evidence remains
    // in the report even when some active work can be attributed.
    let mut classify_errors = Vec::new();
    for occurrence in &attribution.active {
        // This probe only reports occurrences whose due action cannot be
        // classified, and it derives no admission evidence from receipts. So
        // it passes the default, `AdmissionEvidence::None` (no earlier
        // attempt's admission proven), which keeps the classification this
        // call made before Meerkat added the argument.
        if let Err(err) = occurrence.classify_due_action(now, Default::default()) {
            classify_errors.push(format!(
                "occurrence {} (due {}): {err}",
                occurrence.occurrence_id, occurrence.due_at_utc
            ));
            if classify_errors.len() >= 5 {
                break;
            }
        }
    }
    let mut report = format!(
        "{} active-parent pending occurrence(s) overdue by more than {}s and never claimed \
         (oldest due {}); {attribution}",
        attribution.active.len(),
        overdue_threshold.as_secs(),
        oldest_due.to_rfc3339(),
    );
    // Do not reconstruct a fact the store will tell you. Before 0.8.22 this
    // sentence could only INFER "the firing driver's claim loop is failing
    // silently" from unclaimed work. meerkat 0.8.22 fences claiming behind a
    // store-issued executor lease, so the store can now name whether any host
    // holds firing authority at all - which splits the one symptom into two
    // very different diagnoses (nothing is draining vs. a lease-holding host
    // that cannot claim). The read is non-authorizing and cannot race the
    // driver.
    //
    // Deliberately NOT in this string: the remaining lease seconds. The
    // watchdog dedupes by exact report text (ERROR on a new or changed
    // report, WARN heartbeat while unchanged), so a per-poll countdown would
    // make every poll of a persistent stall look like a new incident. Owner
    // and fencing token are stable for as long as one host holds authority;
    // the countdown belongs in a structured log field, not in the identity of
    // the report.
    match observe_schedule_firing_authority(schedule_service).await {
        ScheduleFiringAuthority::Held {
            owner_id,
            fencing_token,
            ..
        } => report.push_str(&format!(
            "; the store's firing authority IS held (executor {owner_id}, fencing token \
             {fencing_token}), so the stall is downstream of the lease, in the claim itself. \
             Held is a bounded fact, not proof of liveness: it says the holder renewed inside \
             its lease window, so a host that died within the last lease period still reads \
             held until that lease expires"
        )),
        ScheduleFiringAuthority::Vacant => report.push_str(
            "; the store's firing authority is vacant AT THIS INSTANT - no host anywhere holds \
             the executor lease. A host that has just spawned acquires it on its first tick, so \
             at boot this clears within one tick; a lease still vacant at watchdog cadence means \
             nothing is draining this store",
        ),
        ScheduleFiringAuthority::Unobservable { detail } => report.push_str(&format!(
            "; the firing driver's claim loop is failing silently (the store's firing authority \
             is not observable here, so vacancy is neither proven nor ruled out: {detail})"
        )),
    }
    if classify_errors.is_empty() {
        report.push_str(
            "; every active-parent overdue occurrence classifies cleanly, so the abort is in the claim/lease transaction or a row outside the active overdue set",
        );
    } else {
        report.push_str(&format!(
            "; rows failing due-classification: {}",
            classify_errors.join("; ")
        ));
    }
    ScheduleFiringProbe::Stalled { report }
}

#[derive(Default)]
struct ScheduleClaimWatchdogState {
    last_probe: Option<ScheduleFiringProbe>,
    unhealthy_polls: u32,
}

impl ScheduleClaimWatchdogState {
    fn observe(&mut self, probe: ScheduleFiringProbe, config: ScheduleClaimWatchdogConfig) {
        if probe == ScheduleFiringProbe::Healthy {
            match self.last_probe.take() {
                Some(ScheduleFiringProbe::Stalled { .. }) => {
                    tracing::info!("schedule firing pipeline recovered");
                }
                Some(ScheduleFiringProbe::Incomplete { .. }) => {
                    tracing::info!("schedule firing pipeline observation recovered");
                }
                _ => {}
            }
            self.unhealthy_polls = 0;
            return;
        }
        self.unhealthy_polls = self.unhealthy_polls.saturating_add(1);
        let changed = self.last_probe.as_ref() != Some(&probe);
        let heartbeat = config.heartbeat_polls > 0
            && self.unhealthy_polls.is_multiple_of(config.heartbeat_polls);
        match &probe {
            ScheduleFiringProbe::Stalled { report } if changed => {
                tracing::error!(%report, "schedule firing pipeline is stalled");
            }
            ScheduleFiringProbe::Stalled { report } if heartbeat => {
                tracing::warn!(%report, "schedule firing pipeline is still stalled");
            }
            ScheduleFiringProbe::Incomplete { report } if changed || heartbeat => {
                tracing::error!(%report, "schedule firing pipeline observation incomplete");
            }
            _ => {}
        }
        self.last_probe = Some(probe);
    }
}

/// Watchdog for the silent-stall failure mode above: probes the firing
/// pipeline and logs LOUDLY when due work is not being claimed, naming the
/// poisoned row when one is identifiable. Purely read-only — it never claims
/// or transitions occurrences, so it cannot race the real driver.
///
/// Logs an ERROR when the stall report first appears or changes, a WARN
/// heartbeat every `heartbeat_polls` while it persists, and an INFO when the
/// pipeline recovers. Incomplete observations retain their own ERROR diagnostic
/// without asserting an active-work stall or recovery.
pub fn spawn_schedule_claim_watchdog(
    schedule_service: ScheduleService,
    store_path: std::path::PathBuf,
    config: ScheduleClaimWatchdogConfig,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut state = ScheduleClaimWatchdogState::default();
        loop {
            tokio::time::sleep(config.poll_interval).await;
            let probe = probe_schedule_firing_pipeline(
                &schedule_service,
                &store_path,
                config.overdue_threshold,
            )
            .await;
            state.observe(probe, config);
        }
    })
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[path = "schedule_wiring_follow_tests.rs"]
mod follow_tests;

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[path = "schedule_wiring_writer_tests.rs"]
mod writer_tests;

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[path = "schedule_create_spec_tests.rs"]
mod create_spec_tests;

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Both schedule wrappers pass the session's mob operator authority to
    /// the tools they wrap.
    #[test]
    fn the_schedule_wrappers_bind_the_session_mob_authority_on_their_inner_tools() {
        use crate::tool_application_test_support::{MobAuthorityBindProbe, session_mob_authority};
        let inner = Arc::new(MobAuthorityBindProbe::default());
        let identity_tools =
            MobIdentityScheduleToolDispatcher::new_for_test(inner.clone(), |_| async { None });
        let gated = FiringHostGatedScheduleTools {
            inner: Arc::new(identity_tools),
            binding: ScheduleFiringHostBinding::external_driver(),
        };
        let authority = session_mob_authority();
        meerkat_core::AgentToolDispatcher::bind_session_mob_tool_authority(
            &gated,
            Some(Arc::clone(&authority)),
        );
        assert!(inner.last_bound_is(Some(&authority)));
        meerkat_core::AgentToolDispatcher::bind_session_mob_tool_authority(&gated, None);
        assert!(inner.last_bound_is(None));
    }

    use meerkat::{
        AgentFactory, MemoryScheduleStore, MobTargetBinding,
        ScheduleToolDispatcher as InnerScheduleToolDispatcher, ScheduledMobAction, TargetBinding,
    };
    use meerkat_core::AgentToolDispatcher;
    use meerkat_core::types::{SessionId, ToolCallView};
    use meerkat_schedule::CurrentSessionScheduleToolDispatcher;
    use serde_json::json;
    use serde_json::value::RawValue;

    #[test]
    fn expiry_lane_reports_accepted_work_without_an_occurrence() {
        use meerkat::surface::{IdentityWakeDelivery, ScheduleAdmissionOutcome};
        let answer = LaneDelivery::delivered(Some("work_ref=example".to_string()));
        assert_eq!(
            answer.into_identity_wake().unwrap(),
            IdentityWakeDelivery::admitted(ScheduleAdmissionOutcome::Accepted),
        );
    }

    #[test]
    fn expiry_lane_does_not_settle_a_missing_or_unresumable_member_as_ended() {
        use meerkat::DeliveryFailureReason::{TargetMaterializationFailed, TargetMissing};
        use meerkat::surface::IdentityWakeDelivery;
        for reason in [TargetMissing, TargetMaterializationFailed] {
            let answer = LaneDelivery::failed("member unavailable".to_string(), reason);
            assert_eq!(
                answer.into_identity_wake().unwrap(),
                IdentityWakeDelivery::never_delivered_here("member unavailable"),
            );
        }
    }

    #[test]
    fn expiry_lane_defers_a_runtime_failure_without_a_terminal_record() {
        let answer = LaneDelivery::failed(
            "submit unavailable".to_string(),
            meerkat::DeliveryFailureReason::RuntimeRejected,
        );
        assert!(matches!(
            answer.into_identity_wake(),
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail })
                if detail == "submit unavailable"
        ));
    }

    #[test]
    fn attach_schedule_tools_populates_the_builder_slot_and_opens_the_store() {
        let dir = tempfile::tempdir().expect("tempdir");
        let factory = AgentFactory::new(dir.path());
        let builder = FactoryAgentBuilder::new(factory, Config::default());

        // The default schedule-tools slot starts empty — this is exactly why
        // `profile.tools.schedule = true` was inert before this wiring.
        assert!(
            builder.default_schedule_tools.read().unwrap().is_none(),
            "slot should start empty"
        );

        let service = attach_schedule_tools(&builder, dir.path());

        assert!(service.is_some(), "a durable schedule service is created");
        assert!(
            builder.default_schedule_tools.read().unwrap().is_some(),
            "the dispatcher is installed so override_schedule=Enable members compose schedule tools",
        );
        assert!(
            dir.path().join(SCHEDULE_STORE_FILE).exists(),
            "the durable store file is created",
        );
    }

    #[tokio::test]
    async fn schedule_wrappers_forward_the_inner_catalog_declarations() {
        struct ExactInner;
        #[async_trait]
        impl meerkat_core::AgentToolDispatcher for ExactInner {
            fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
                vec![Arc::new(meerkat_core::types::ToolDef {
                    audience: Default::default(),
                    name: "meerkat_schedule_list".into(),
                    description: String::new(),
                    input_schema: serde_json::json!({"type": "object"}),
                    provenance: None,
                })]
                .into()
            }
            fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
                meerkat_core::ToolCatalogCapabilities {
                    exact_catalog: true,
                    may_require_catalog_control_plane: true,
                }
            }
            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
                Err(meerkat_core::ToolError::not_found(call.name))
            }
        }

        let inner: Arc<dyn meerkat_core::AgentToolDispatcher> = Arc::new(ExactInner);
        let rewriting = Arc::new(MobIdentityScheduleToolDispatcher::new_for_test(
            Arc::clone(&inner),
            |_session| async { None },
        ));
        let gated = FiringHostGatedScheduleTools {
            inner: Arc::clone(&rewriting) as Arc<dyn meerkat_core::AgentToolDispatcher>,
            binding: ScheduleFiringHostBinding::pending_in_process_host(),
        };
        for dispatcher in [
            Arc::clone(&rewriting) as Arc<dyn meerkat_core::AgentToolDispatcher>,
            Arc::new(gated) as Arc<dyn meerkat_core::AgentToolDispatcher>,
        ] {
            assert_eq!(
                dispatcher.tool_catalog_capabilities(),
                inner.tool_catalog_capabilities(),
                "schedule wrappers must not downgrade the inner exactness"
            );
            assert_eq!(
                dispatcher
                    .tool_catalog()
                    .iter()
                    .map(|entry| entry.tool.name.to_string())
                    .collect::<Vec<_>>(),
                vec!["meerkat_schedule_list".to_string()]
            );
        }
    }

    /// Bug C stopgap: a gateway-owned store with no spawned firing host must
    /// refuse firing-intent writes typed instead of accepting rows nothing
    /// drains (30 occurrences rotted silently in the field). Reads and
    /// rot-reducing verbs always pass; `bind()` opens the gate.
    #[tokio::test]
    async fn firing_intent_writes_refuse_until_a_firing_host_is_bound() {
        struct CountingInner(std::sync::atomic::AtomicUsize);
        #[async_trait]
        impl meerkat_core::AgentToolDispatcher for CountingInner {
            fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
                Vec::new().into()
            }
            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(meerkat_core::ToolError::not_found(call.name))
            }
        }

        let inner = Arc::new(CountingInner(std::sync::atomic::AtomicUsize::new(0)));
        let binding = ScheduleFiringHostBinding::pending_in_process_host();
        let gated = FiringHostGatedScheduleTools {
            inner: Arc::clone(&inner) as Arc<dyn meerkat_core::AgentToolDispatcher>,
            binding: binding.clone(),
        };
        let args = RawValue::from_string("{}".to_string()).expect("raw");
        let call = |name: &'static str| ToolCallView {
            id: "call-1",
            name,
            args: &args,
        };

        // Firing-intent verbs refuse while pending and never reach the inner
        // dispatcher.
        for verb in FIRING_INTENT_SCHEDULE_TOOLS {
            let err = gated
                .dispatch(call(verb))
                .await
                .expect_err("pending binding must refuse firing-intent writes");
            assert!(
                err.to_string().contains("no schedule firing host is bound"),
                "refusal must name the missing firing host: {err}"
            );
        }
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 0);

        // Reads and rot-reducing verbs pass through unbound.
        for verb in [
            "meerkat_schedule_get",
            "meerkat_schedule_list",
            "meerkat_schedule_occurrences",
            "meerkat_schedule_pause",
            "meerkat_schedule_delete",
        ] {
            let _ = gated.dispatch(call(verb)).await;
        }
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 5);

        // Binding the firing host opens the gate for firing-intent verbs.
        binding.bind();
        let _ = gated.dispatch(call("meerkat_schedule_create")).await;
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 6);
    }

    /// A candidate launch takes no firing authority, so its schedule tools
    /// refuse every verb that changes durable schedule state (the
    /// rot-reducing `pause` and `delete` included, which the pending binding
    /// lets through) and never reach the store. Reads still pass, and a late
    /// `bind()` cannot reopen the gate.
    #[tokio::test]
    async fn candidate_binding_refuses_every_mutating_schedule_verb() {
        struct CountingInner(std::sync::atomic::AtomicUsize);
        #[async_trait]
        impl meerkat_core::AgentToolDispatcher for CountingInner {
            fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
                Vec::new().into()
            }
            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(meerkat_core::ToolError::not_found(call.name))
            }
        }

        let inner = Arc::new(CountingInner(std::sync::atomic::AtomicUsize::new(0)));
        let binding = ScheduleFiringHostBinding::pending_in_process_host();
        binding.quiesce_for_candidate();
        let gated = FiringHostGatedScheduleTools {
            inner: Arc::clone(&inner) as Arc<dyn meerkat_core::AgentToolDispatcher>,
            binding: binding.clone(),
        };
        let args = RawValue::from_string("{}".to_string()).expect("raw");
        let call = |name: &'static str| ToolCallView {
            id: "call-1",
            name,
            args: &args,
        };

        assert!(binding.is_quiesced_candidate());
        assert!(!binding.is_bound());
        for verb in MUTATING_SCHEDULE_TOOLS {
            let err = gated
                .dispatch(call(verb))
                .await
                .expect_err("a candidate launch must refuse every schedule change");
            assert!(
                err.to_string().contains("candidate launch"),
                "refusal must name the candidate launch: {err}"
            );
        }
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 0);

        for verb in [
            "meerkat_schedule_get",
            "meerkat_schedule_list",
            "meerkat_schedule_occurrences",
        ] {
            let _ = gated.dispatch(call(verb)).await;
        }
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 3);

        binding.bind();
        assert!(binding.is_quiesced_candidate() && !binding.is_bound());
        for verb in MUTATING_SCHEDULE_TOOLS {
            assert!(gated.dispatch(call(verb)).await.is_err());
        }
        assert_eq!(inner.0.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    /// The caller-injected store seam (library mode, the production shape) never
    /// gates: firing responsibility rides with the injector, and ruling on a
    /// store meta does not own is exactly the seam violation the
    /// dual-authority invariant forbids.
    #[test]
    fn caller_injected_store_attaches_ungated() {
        let dir = tempfile::tempdir().expect("tempdir");
        let factory = AgentFactory::new(dir.path());
        let builder = FactoryAgentBuilder::new(factory, Config::default());
        let attached =
            attach_schedule_tools_with_store(&builder, Arc::new(MemoryScheduleStore::default()));
        assert!(
            attached.firing_host_binding.is_bound(),
            "library mode presumes an external driver; the write gate must not engage"
        );
    }

    /// The gateway state-dir seam starts pending: writes refuse until the
    /// composition binds its in-process host.
    #[test]
    fn gateway_state_dir_store_attaches_with_a_pending_binding() {
        let dir = tempfile::tempdir().expect("tempdir");
        let factory = AgentFactory::new(dir.path());
        let builder = FactoryAgentBuilder::new(factory, Config::default());
        let attached = attach_schedule_tools_with_identity_targets_reporting(&builder, dir.path())
            .expect("store opens");
        assert!(
            !attached.firing_host_binding.is_bound(),
            "gateway-owned store must refuse firing-intent writes until its host spawns"
        );
    }

    #[tokio::test]
    async fn current_session_resumable_prompt_rewrites_to_identity_mob_member_target() {
        let args = json!({
            "name": "daily-digest",
            "trigger": {
                "type": "calendar",
                "timezone": "Europe/Stockholm",
                "hour": { "kind": "values", "values": [7] },
                "minute": { "kind": "values", "values": [0] }
            },
            "target": {
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                "action": {
                    "type": "prompt",
                    "prompt": "Send the morning digest.",
                    "render_metadata": {
                        "source": "daily-digest"
                    }
                }
            }
        });

        let rewritten =
            rewrite_resumable_session_target_to_mob_member(args, |session_id| async move {
                assert_eq!(session_id, "019ee0a7-a594-7670-b530-97e7c9e263b7");
                Some(("example".to_string(), "domain:security".to_string()))
            })
            .await;

        assert_eq!(
            rewritten["target"],
            json!({
                "target_kind": "mob",
                "type": "member",
                "mob_id": "example",
                "member_id": "domain:security",
                "action": {
                    "type": "send",
                    "content": "Send the morning digest.",
                    "render_metadata": {
                        "source": "daily-digest"
                    }
                }
            })
        );
    }

    #[tokio::test]
    async fn resumable_session_target_stays_session_when_not_mob_owned() {
        let args = json!({
            "target": {
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                "action": {
                    "type": "prompt",
                    "prompt": "Keep this pinned."
                }
            }
        });

        let rewritten =
            rewrite_resumable_session_target_to_mob_member(args.clone(), |_session_id| async {
                None
            })
            .await;

        assert_eq!(rewritten, args);
    }

    #[tokio::test]
    async fn resumable_session_target_with_session_only_prompt_options_is_not_rewritten() {
        let args = json!({
            "target": {
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                "action": {
                    "type": "prompt",
                    "prompt": "Run with custom context.",
                    "system_prompt": "Use a one-off persona."
                }
            }
        });

        let rewritten = rewrite_resumable_session_target_to_mob_member(args.clone(), |_| async {
            Some(("example".to_string(), "domain:security".to_string()))
        })
        .await;

        assert_eq!(rewritten, args);
    }

    /// A `reasoning_effort` member written directly on the prompt action of
    /// a mob member's session target is not rewritten away: the target
    /// reaches the schedule reader as it was written, and the reader refuses
    /// the member. A `null` member names no level and is rewritten as before.
    #[tokio::test]
    async fn resumable_session_target_with_a_direct_reasoning_effort_member_is_not_rewritten() {
        let target = |level: Value| {
            json!({
                "target": {
                    "target_kind": "session",
                    "type": "resumable_session",
                    "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                    "action": {
                        "type": "prompt",
                        "prompt": "Run at a level.",
                        "reasoning_effort": level
                    }
                }
            })
        };
        let resolve = |_| async { Some(("example".to_string(), "domain:security".to_string())) };

        let args = target(json!("high"));
        let rewritten = rewrite_resumable_session_target_to_mob_member(args.clone(), resolve).await;
        assert_eq!(rewritten, args, "the member reaches the schedule reader");
        let refused = serde_json::from_value::<meerkat::TargetBinding>(rewritten["target"].clone())
            .expect_err("the schedule reader refuses the member")
            .to_string();
        assert!(
            refused.contains("reasoning_effort")
                && refused.contains("not accepted on a schedule's prompt action"),
            "{refused}"
        );

        let rewritten =
            rewrite_resumable_session_target_to_mob_member(target(Value::Null), resolve).await;
        assert_eq!(rewritten["target"]["target_kind"], "mob");
        assert_eq!(rewritten["target"]["type"], "member");
        assert!(
            rewritten["target"]["action"]
                .get("reasoning_effort")
                .is_none()
        );
    }

    #[tokio::test]
    async fn empty_session_prompt_options_still_rewrite_to_identity_mob_member_target() {
        let args = json!({
            "target": {
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                "action": {
                    "type": "prompt",
                    "prompt": "Run with explicit defaults.",
                    "system_prompt": null,
                    "skill_refs": [],
                    "additional_instructions": []
                }
            }
        });

        let rewritten = rewrite_resumable_session_target_to_mob_member(args, |_| async {
            Some(("example".to_string(), "domain:security".to_string()))
        })
        .await;

        assert_eq!(
            rewritten["target"],
            json!({
                "target_kind": "mob",
                "type": "member",
                "mob_id": "example",
                "member_id": "domain:security",
                "action": {
                    "type": "send",
                    "content": "Run with explicit defaults."
                }
            })
        );
    }

    /// The mob-identity rewrite keeps the turn's dispatch context: a
    /// rewritten create and a pass-through list both reach the inner
    /// dispatcher through `dispatch_with_context` with the caller's context.
    #[tokio::test]
    async fn mob_identity_rewrite_forwards_the_dispatch_context() {
        struct ContextProbe {
            /// Tool name, objective id from the context, and arguments, per call.
            seen: std::sync::Mutex<Vec<(String, Option<String>, String)>>,
        }

        #[async_trait]
        impl meerkat_core::AgentToolDispatcher for ContextProbe {
            fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
                Vec::new().into()
            }

            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
                Err(meerkat_core::ToolError::execution_failed(format!(
                    "plain dispatch dropped the context for {}",
                    call.name
                )))
            }

            async fn dispatch_with_context(
                &self,
                call: ToolCallView<'_>,
                context: &meerkat_core::ToolDispatchContext,
            ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
                self.seen
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((
                        call.name.to_string(),
                        context
                            .turn_metadata(meerkat_core::agent::TOOL_DISPATCH_OBJECTIVE_ID_KEY)
                            .and_then(Value::as_str)
                            .map(ToString::to_string),
                        call.args.get().to_string(),
                    ));
                Ok(meerkat_core::ToolDispatchOutcome::sync_result(
                    meerkat_core::types::ToolResult::new(
                        call.id.to_string(),
                        "{}".to_string(),
                        false,
                    ),
                ))
            }
        }

        let probe = Arc::new(ContextProbe {
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let dispatcher = MobIdentityScheduleToolDispatcher::new_for_test(
            Arc::clone(&probe) as Arc<dyn meerkat_core::AgentToolDispatcher>,
            |session_id| async move {
                assert_eq!(session_id, "019ee0a7-a594-7670-b530-97e7c9e263b7");
                Some(("example".to_string(), "domain:security".to_string()))
            },
        );
        let objective_id = uuid::Uuid::new_v4().to_string();
        let context =
            meerkat_core::ToolDispatchContext::default().with_turn_metadata(BTreeMap::from([(
                meerkat_core::agent::TOOL_DISPATCH_OBJECTIVE_ID_KEY.to_string(),
                Value::String(objective_id.clone()),
            )]));
        let create_args = RawValue::from_string(
            json!({
                "name": "daily-digest",
                "trigger": {
                    "type": "interval",
                    "start_at_utc": "2026-07-01T05:00:00Z",
                    "every_seconds": 86400
                },
                "target": {
                    "target_kind": "session",
                    "type": "resumable_session",
                    "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                    "action": {
                        "type": "prompt",
                        "prompt": "Send the morning digest."
                    }
                }
            })
            .to_string(),
        )
        .expect("create args");
        let list_args = RawValue::from_string("{}".to_string()).expect("list args");
        for (name, args) in [
            ("meerkat_schedule_create", &create_args),
            ("meerkat_schedule_list", &list_args),
        ] {
            dispatcher
                .dispatch_with_context(
                    ToolCallView {
                        id: "call-with-context",
                        name,
                        args,
                    },
                    &context,
                )
                .await
                .expect("the call reaches the context-aware inner dispatcher");
        }

        let seen = probe
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(
            seen.iter()
                .map(|(name, objective, _)| (name.as_str(), objective.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("meerkat_schedule_create", Some(objective_id.as_str())),
                ("meerkat_schedule_list", Some(objective_id.as_str())),
            ]
        );
        let created: Value = serde_json::from_str(&seen[0].2).expect("rewritten create args");
        assert_eq!(
            created["target"],
            json!({
                "target_kind": "mob",
                "type": "member",
                "mob_id": "example",
                "member_id": "domain:security",
                "action": {
                    "type": "send",
                    "content": "Send the morning digest."
                }
            }),
            "the create was rewritten to the member before it reached the inner dispatcher"
        );
    }

    #[tokio::test]
    async fn current_session_dispatch_chain_creates_and_updates_identity_mob_targets() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let schedule_dispatcher = Arc::new(InnerScheduleToolDispatcher::new(service.clone()));
        let mob_dispatcher = Arc::new(MobIdentityScheduleToolDispatcher::new_for_test(
            schedule_dispatcher,
            |session_id| async move {
                assert_eq!(session_id, "019ee0a7-a594-7670-b530-97e7c9e263b7");
                Some(("example".to_string(), "domain:security".to_string()))
            },
        ));
        let session_id =
            SessionId::parse("019ee0a7-a594-7670-b530-97e7c9e263b7").expect("session id");
        let dispatcher = CurrentSessionScheduleToolDispatcher::new(mob_dispatcher, session_id);

        let create_args = RawValue::from_string(
            json!({
                "name": "daily-digest",
                "trigger": {
                    "type": "interval",
                    "start_at_utc": "2026-07-01T05:00:00Z",
                    "every_seconds": 86400
                },
                "target": {
                    "target_kind": "session",
                    "type": "current_session",
                    "action": {
                        "type": "prompt",
                        "prompt": "Send the morning digest.",
                        "render_metadata": {
                            "class": "external_event",
                            "salience": "important"
                        }
                    }
                },
                "planning_horizon_occurrences": 1
            })
            .to_string(),
        )
        .expect("create args");
        let create_call = ToolCallView {
            id: "create-digest",
            name: "meerkat_schedule_create",
            args: &create_args,
        };
        dispatcher
            .dispatch(create_call)
            .await
            .expect("create schedule through dispatch chain");

        let schedules = service.list().await.expect("list schedules");
        assert_eq!(schedules.len(), 1);
        let schedule_id = schedules[0].schedule_id.to_string();
        assert_mob_member_target(
            &schedules[0].target,
            "example",
            "domain:security",
            "Send the morning digest.",
            "external_event",
        );

        let update_args = RawValue::from_string(
            json!({
                "schedule_id": schedule_id,
                "target": {
                    "target_kind": "session",
                    "type": "current_session",
                    "action": {
                        "type": "prompt",
                        "prompt": "Send the updated digest.",
                        "render_metadata": {
                            "class": "peer_request",
                            "salience": "urgent"
                        }
                    }
                }
            })
            .to_string(),
        )
        .expect("update args");
        let update_call = ToolCallView {
            id: "update-digest",
            name: "meerkat_schedule_update",
            args: &update_args,
        };
        dispatcher
            .dispatch(update_call)
            .await
            .expect("update schedule through dispatch chain");

        let updated = service.list().await.expect("list updated schedules");
        assert_eq!(updated.len(), 1);
        assert_mob_member_target(
            &updated[0].target,
            "example",
            "domain:security",
            "Send the updated digest.",
            "peer_request",
        );
    }

    fn assert_mob_member_target(
        target: &TargetBinding,
        expected_mob_id: &str,
        expected_member_id: &str,
        expected_content: &str,
        expected_class: &str,
    ) {
        assert!(
            matches!(target, TargetBinding::Mob(_)),
            "expected mob target, got {target:?}"
        );
        let TargetBinding::Mob(binding) = target else {
            return;
        };
        assert!(
            matches!(binding.as_ref(), MobTargetBinding::Member { .. }),
            "expected member mob target, got {binding:?}"
        );
        let MobTargetBinding::Member {
            mob_id,
            member_id,
            action,
        } = binding.as_ref()
        else {
            return;
        };
        assert_eq!(mob_id, expected_mob_id);
        assert_eq!(member_id, expected_member_id);
        let ScheduledMobAction::Send {
            content,
            render_metadata,
        } = action;
        assert_eq!(content.text_content(), expected_content);
        let metadata = render_metadata.as_ref().expect("render metadata");
        let metadata = serde_json::to_value(metadata).expect("metadata value");
        assert_eq!(metadata["class"], expected_class);
    }

    #[test]
    fn steward_dream_runnable_host_is_none_without_a_steward() {
        assert!(steward_dream_runnable_host(None).is_none());
    }

    /// Records bridge calls and answers each with a scripted result, standing
    /// in for the SDK host on the far side of the stdio callback bridge.
    struct ScriptedCallbackBridge {
        calls: std::sync::Mutex<Vec<(String, Value)>>,
        result: Result<Value, String>,
    }

    impl ScriptedCallbackBridge {
        fn new(result: Result<Value, String>) -> Arc<Self> {
            Arc::new(Self {
                calls: std::sync::Mutex::new(Vec::new()),
                result,
            })
        }
    }

    #[async_trait]
    impl CallbackBridge for ScriptedCallbackBridge {
        async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
            self.calls
                .lock()
                .expect("calls lock")
                .push((method.to_string(), params));
            self.result.clone()
        }
    }

    fn runnable_name(value: &str) -> HostRunnableName {
        HostRunnableName::parse(value).expect("valid runnable name")
    }

    fn callback_invocation(runnable: &str, params_json: Option<&str>) -> HostRunnableInvocation {
        HostRunnableInvocation {
            occurrence_id: meerkat::OccurrenceId::new(),
            schedule_id: meerkat::ScheduleId::new(),
            delivery_idempotency_key: "conformance-callback-key".to_string(),
            runnable: runnable_name(runnable),
            trigger_time: chrono::Utc::now(),
            params: params_json
                .map(|text| RawValue::from_string(text.to_string()).expect("valid raw params")),
        }
    }

    #[tokio::test]
    async fn callback_runnable_fires_over_the_bridge_with_the_occurrence_shape() {
        let bridge = ScriptedCallbackBridge::new(Ok(json!({"digest": "sent"})));
        let host = gateway_runnable_host(
            None,
            Some((
                Arc::clone(&bridge) as Arc<dyn CallbackBridge>,
                vec![runnable_name("digest")],
            )),
        )
        .expect("compose runnable host")
        .expect("callback runnables registered");

        assert_eq!(
            host.probe_runnable(&runnable_name("digest")),
            meerkat::RunnableProbe::Registered
        );
        assert_eq!(
            host.probe_runnable(&runnable_name("unknown")),
            meerkat::RunnableProbe::Unknown
        );

        let invocation = callback_invocation("digest", Some(r#"{"depth":3}"#));
        let outcome = host
            .run_occurrence(invocation.clone())
            .await
            .expect("bridge success completes the occurrence");
        assert_eq!(outcome, HostRunnableOutcome::completed());

        let calls = bridge.calls.lock().expect("calls lock");
        assert_eq!(calls.len(), 1);
        let (method, params) = &calls[0];
        assert_eq!(method, SCHEDULE_FIRE_CALLBACK_METHOD);
        assert_eq!(params["runnable"], json!("digest"));
        let occurrence = params["occurrence"].as_object().expect("occurrence object");
        assert_eq!(
            occurrence["schedule_id"],
            json!(invocation.schedule_id.to_string())
        );
        assert_eq!(
            occurrence["occurrence_id"],
            json!(invocation.occurrence_id.to_string())
        );
        assert_eq!(
            occurrence["due_at"],
            json!(invocation.trigger_time.to_rfc3339())
        );
        assert_eq!(occurrence["payload"], json!({"depth": 3}));
    }

    #[tokio::test]
    async fn callback_runnable_omits_payload_when_the_binding_has_no_params() {
        let bridge = ScriptedCallbackBridge::new(Ok(Value::Null));
        let host = gateway_runnable_host(
            None,
            Some((
                Arc::clone(&bridge) as Arc<dyn CallbackBridge>,
                vec![runnable_name("digest")],
            )),
        )
        .expect("compose runnable host")
        .expect("callback runnables registered");

        host.run_occurrence(callback_invocation("digest", None))
            .await
            .expect("fire without params");
        let calls = bridge.calls.lock().expect("calls lock");
        assert!(
            calls[0].1["occurrence"].get("payload").is_none(),
            "no payload key without binding params: {}",
            calls[0].1
        );
    }

    #[tokio::test]
    async fn callback_runnable_maps_bridge_error_to_runnable_failure() {
        let bridge = ScriptedCallbackBridge::new(Err("callback error: handler raised".to_string()));
        let host = gateway_runnable_host(
            None,
            Some((
                Arc::clone(&bridge) as Arc<dyn CallbackBridge>,
                vec![runnable_name("digest")],
            )),
        )
        .expect("compose runnable host")
        .expect("callback runnables registered");

        let error = host
            .run_occurrence(callback_invocation("digest", None))
            .await
            .expect_err("bridge failure must fail the occurrence");
        assert!(
            matches!(&error, HostRunnableError::Failed { detail } if detail.contains("handler raised")),
            "expected typed Failed with the bridge detail, got {error:?}"
        );
    }

    #[test]
    fn gateway_runnable_host_is_none_with_nothing_to_register() {
        assert!(
            gateway_runnable_host(None, None)
                .expect("empty composition is not an error")
                .is_none()
        );
    }

    #[test]
    fn gateway_runnable_host_rejects_duplicate_callback_names() {
        let bridge = ScriptedCallbackBridge::new(Ok(Value::Null));
        let error = match gateway_runnable_host(
            None,
            Some((
                bridge as Arc<dyn CallbackBridge>,
                vec![runnable_name("digest"), runnable_name("digest")],
            )),
        ) {
            Err(error) => error,
            Ok(_) => panic!("duplicate names must be rejected"),
        };
        assert!(error.contains("digest"), "{error}");
    }

    /// The agent-facing schedule tools and any generic RPC pass-through
    /// deserialize targets through `TargetBinding`'s serde — pin that the
    /// host-runnable wire form is accepted and creation lands in the store.
    #[tokio::test]
    async fn schedule_creation_accepts_the_host_runnable_target_wire_form() {
        let target: TargetBinding = serde_json::from_value(json!({
            "target_kind": "host_runnable",
            "runnable": "digest",
            "params": {"depth": 3}
        }))
        .expect("host_runnable target wire form deserializes");
        assert!(
            matches!(&target, TargetBinding::HostRunnable(binding) if binding.runnable == runnable_name("digest")),
            "expected host-runnable binding, got {target:?}"
        );

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let created = service
            .create(CreateScheduleRequest {
                name: Some("sdk-digest".to_string()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: chrono::Utc::now() + chrono::Duration::seconds(60),
                    every_seconds: 3600,
                    end_at_utc: None,
                }),
                target,
                misfire_policy: meerkat::MisfirePolicy::default(),
                overlap_policy: meerkat::OverlapPolicy::default(),
                missing_target_policy: meerkat::MissingTargetPolicy::default(),
                labels: std::collections::BTreeMap::new(),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await
            .expect("create schedule with host_runnable target");
        assert!(
            matches!(&created.target, TargetBinding::HostRunnable(_)),
            "persisted schedule keeps the host-runnable target"
        );
    }

    fn dream_target_count(schedules: &[meerkat::Schedule]) -> usize {
        let runnable = HostRunnableName::parse(STEWARD_DREAM_RUNNABLE).expect("name");
        schedules
            .iter()
            .filter(|schedule| {
                matches!(
                    &schedule.target,
                    TargetBinding::HostRunnable(binding) if binding.runnable == runnable
                )
            })
            .count()
    }

    fn dream_interval_seconds(schedule: &meerkat::Schedule) -> u64 {
        match &schedule.trigger {
            TriggerSpec::Interval(spec) => spec.every_seconds,
            other => panic!("expected interval trigger, got {other:?}"),
        }
    }

    /// Author an interval schedule (host-runnable target: no session machinery
    /// needed) against a REAL sqlite store and plan its horizon, mirroring what
    /// the firing driver's tick preflight sees.
    async fn seed_sqlite_schedule(
        dir: &std::path::Path,
        start_at_utc: chrono::DateTime<chrono::Utc>,
    ) -> (ScheduleService, std::path::PathBuf) {
        let store_path = dir.join(SCHEDULE_STORE_FILE);
        let store = SqliteScheduleStore::open(&store_path).expect("open sqlite schedule store");
        let service = ScheduleService::new(Arc::new(store));
        let created = service
            .create(CreateScheduleRequest {
                name: Some("watchdog-fixture".to_string()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc,
                    every_seconds: 3600,
                    end_at_utc: None,
                }),
                target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                    runnable: HostRunnableName::parse("watchdog.fixture").expect("runnable name"),
                    params: None,
                }),
                misfire_policy: meerkat::MisfirePolicy::default(),
                overlap_policy: meerkat::OverlapPolicy::default(),
                missing_target_policy: meerkat::MissingTargetPolicy::default(),
                labels: std::collections::BTreeMap::new(),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await
            .expect("create schedule");
        service
            .refill_horizon(&created.schedule_id)
            .await
            .expect("plan occurrences");
        (service, store_path)
    }

    fn corrupt_first_row(store_path: &std::path::Path, table: &str, json_column: &str) {
        let conn = rusqlite::Connection::open(store_path).expect("open store for corruption");
        let changed = conn
            .execute(
                &format!(
                    "UPDATE {table} SET {json_column} = X'7B22706F69736F6E22' \
                     WHERE rowid = (SELECT MIN(rowid) FROM {table})"
                ),
                [],
            )
            .expect("corrupt row");
        assert_eq!(changed, 1, "one {table} row corrupted");
    }

    /// Rewrite the first planned occurrence to be due at `overdue` — both the
    /// projection's `due_at_utc` and the machine state's `due_at_utc_ms`
    /// (they are recovery-checked against each other), plus the indexed
    /// ordering column the SQL prefilters scan. The misfire deadline shifts
    /// by the same amount so due-classification still answers ClaimEligible.
    /// Returns the aged row's rowid so callers can stage neighbors around it.
    fn age_first_occurrence(
        store_path: &std::path::Path,
        overdue: chrono::DateTime<chrono::Utc>,
    ) -> i64 {
        let conn = rusqlite::Connection::open(store_path).expect("open store");
        let (rowid, bytes): (i64, Vec<u8>) = conn
            .query_row(
                "SELECT rowid, occurrence_json FROM schedule_occurrences \
                 ORDER BY rowid LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("read first occurrence");
        let mut json: serde_json::Value = serde_json::from_slice(&bytes).expect("occurrence json");
        let old_due_ms = json["machine_state"]["due_at_utc_ms"]
            .as_i64()
            .expect("machine due ms");
        let shift = old_due_ms - overdue.timestamp_millis();
        json["due_at_utc"] = serde_json::Value::String(overdue.to_rfc3339());
        json["machine_state"]["due_at_utc_ms"] =
            serde_json::Value::from(overdue.timestamp_millis());
        if let Some(deadline) = json["machine_state"]["misfire_deadline_utc_ms"].as_i64() {
            json["machine_state"]["misfire_deadline_utc_ms"] =
                serde_json::Value::from(deadline - shift);
        }
        let updated = serde_json::to_vec(&json).expect("serialize occurrence");
        conn.execute(
            "UPDATE schedule_occurrences SET occurrence_json = ?1, due_at_ms = ?2 \
             WHERE rowid = ?3",
            rusqlite::params![updated, overdue.timestamp_millis(), rowid],
        )
        .expect("age occurrence");
        rowid
    }

    /// 0.8.22 semantics change: claiming due work is fenced behind a
    /// store-issued executor lease. `ScheduleStore::claim_due_occurrences` now
    /// takes the exact witness as argument #1 and there is deliberately no
    /// unfenced compatibility method, so any test that dequeues schedule work
    /// must first acquire the realm's singular firing authority (the driver
    /// does the same for its whole incarnation). Panics on `Busy`: these tests
    /// own a private tempdir store with no firing host, so a busy lease would
    /// be a real defect rather than a race worth tolerating.
    ///
    /// Note the two lease durations are different clocks: this one bounds the
    /// EXECUTOR incarnation, while `ClaimDueRequest::lease_duration` bounds the
    /// per-OCCURRENCE claim.
    async fn acquire_test_executor_lease(
        store: &dyn ScheduleStore,
        owner_id: &str,
    ) -> meerkat_schedule::ScheduleExecutorLease {
        match store
            .acquire_executor_lease(meerkat_schedule::AcquireScheduleExecutorLeaseRequest {
                owner_id: owner_id.to_string(),
                lease_duration: chrono::Duration::minutes(5),
            })
            .await
            .expect("acquire schedule executor lease")
        {
            meerkat_schedule::AcquireScheduleExecutorLeaseOutcome::Acquired(lease) => lease,
            meerkat_schedule::AcquireScheduleExecutorLeaseOutcome::Busy {
                current_owner_id,
                ..
            } => panic!(
                "a private test store must not report a busy executor lease \
                 (held by {current_owner_id})"
            ),
        }
    }

    /// meerkat 0.7.19 carry guard (asks 16-19): a poisoned occurrence row no
    /// longer starves the whole claim — the sqlite claim scan skips it as a
    /// typed row fault and claims healthy due neighbors. This is the exact
    /// Downstream app shape: one stale row, everything else due.
    #[tokio::test]
    async fn schedule_claim_tolerates_poisoned_neighbor_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Schedule A: healthy, due in the past via the aged-occurrence
        // rewrite used by the watchdog tests. Schedule B: poisoned row.
        let (service, store_path) =
            seed_sqlite_schedule(dir.path(), chrono::Utc::now() + chrono::Duration::hours(1)).await;
        // Age schedule A's first occurrence JUST past due (inside any misfire
        // window, so it classifies as claimable rather than misfired).
        let overdue = chrono::Utc::now() - chrono::Duration::seconds(5);
        let rowid = age_first_occurrence(&store_path, overdue);
        {
            let conn = rusqlite::Connection::open(&store_path).expect("open store");
            // Poison a NEIGHBOR row: insert a corrupt occurrence for the same
            // schedule so the claim scan meets it.
            conn.execute(
                "INSERT INTO schedule_occurrences \
                 (occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, \
                  phase, due_at_ms, occurrence_json) \
                 SELECT 'poisoned-row', schedule_id, schedule_revision, \
                        occurrence_ordinal + 999, phase, ?1, X'7B22706F69736F6E22' \
                 FROM schedule_occurrences WHERE rowid = ?2",
                rusqlite::params![overdue.timestamp_millis() - 1000, rowid],
            )
            .expect("insert poisoned row");
        }

        let schedule_store = service.store();
        let executor_lease =
            acquire_test_executor_lease(schedule_store.as_ref(), "carry-test-executor").await;
        let claimed = schedule_store
            .claim_due_occurrences(
                &executor_lease,
                meerkat::ClaimDueRequest {
                    owner_id: "carry-test".to_string(),
                    limit: 8,
                    lease_duration: chrono::Duration::seconds(60),
                },
            )
            .await
            .expect("claim must tolerate the poisoned neighbor (meerkat >= 0.7.19)");
        // Release before asserting so a failing assertion cannot leave the
        // realm's firing authority held for the rest of the lease window.
        schedule_store
            .release_executor_lease(executor_lease)
            .await
            .expect("release schedule executor lease");
        assert_eq!(
            claimed
                .transitions
                .iter()
                .filter(|commit| matches!(
                    commit.successor().phase,
                    meerkat::OccurrencePhase::Claimed
                ))
                .count(),
            1,
            "the healthy due occurrence must be claimed despite the poisoned neighbor"
        );
    }

    struct CountingLlmClient {
        calls: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl meerkat_client::LlmClient for CountingLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }
        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> std::pin::Pin<
            Box<
                dyn futures::Stream<
                        Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>,
                    > + Send
                    + 'a,
            >,
        > {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // meerkat 0.8.22 rejects a turn whose stream carried no normalized
            // provider accounting, so the terminal `Done` never travels alone.
            let [usage, done] = crate::mob_handle_runtime::test_llm_usage::usage_then_done(
                request,
                meerkat_core::Provider::OpenAI,
                meerkat_core::types::StopReason::EndTurn,
            );
            Box::pin(futures::stream::iter(vec![
                Ok(meerkat_client::LlmEvent::TextDelta {
                    delta: "done".to_string(),
                    meta: None,
                }),
                Ok(usage),
                Ok(done),
            ]))
        }
        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }
        fn health_check<'life0, 'async_trait>(
            &'life0 self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), meerkat_client::LlmError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async { Ok(()) })
        }
    }

    /// A [`CountingLlmClient`] that also writes down the messages of every
    /// request it is sent, so a row can say what reached a model and not
    /// only how often one was asked.
    struct AskedLlmClient {
        counting: CountingLlmClient,
        asked: Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl meerkat_client::LlmClient for AskedLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            self.counting.project_replay_messages(messages)
        }
        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> std::pin::Pin<
            Box<
                dyn futures::Stream<
                        Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>,
                    > + Send
                    + 'a,
            >,
        > {
            self.asked
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(format!("{:?}", request.messages));
            self.counting.stream(request)
        }
        fn provider(&self) -> meerkat_core::Provider {
            self.counting.provider()
        }
        fn health_check<'life0, 'async_trait>(
            &'life0 self,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<(), meerkat_client::LlmError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async { Ok(()) })
        }
    }

    /// Task #50 carrier regression, DIRECT-DOOR half: redelivering the SAME
    /// occurrence through two independently-created Meta schedule hosts
    /// (no identity runtime bound, so the host's direct member-plane
    /// fallback submits) must reach Meerkat's deduplicating internal door
    /// with the SAME derived work reference. The identity-runtime door has
    /// its own crash-redelivery regression below
    /// (`internal_schedule_crash_redelivery_through_identity_runtime_executes_once`).
    #[tokio::test]
    async fn internal_schedule_redelivery_preserves_stable_work_receipt() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let llm_calls = Arc::new(AtomicUsize::new(0));
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let factory = AgentFactory::new(temp_dir.path()).comms(true);
        let session_service = Arc::new(meerkat::build_ephemeral_service(
            factory,
            Config::default(),
            4,
        ));
        let definition = meerkat_mob::MobDefinition::from_toml(
            r#"
[mob]
id = "schedule-dedup"

[profiles.general]
model = "gpt-5.5"
external_addressable = true

[profiles.general.tools]
comms = true
"#,
        )
        .expect("schedule dedup mob definition");
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(CountingLlmClient {
                calls: llm_calls.clone(),
            })),
        });
        let runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "schedule-dedup".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap schedule dedup runtime");
        let handle = runtime.mob_handle();
        runtime
            .spawn_many(vec![meerkat_mob::SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("general"),
                meerkat_mob::ids::AgentIdentity::from("digest-owner"),
            )])
            .await
            .expect("spawn member");
        // The member's autonomous kickoff turn also hits the counting client;
        // settle it and baseline the counter so the once-only assertion below
        // counts SCHEDULED executions, not the kickoff (the false-red shape
        // the identity-runtime twin already fixed).
        handle
            .wait_for_members_kickoff_complete(
                std::slice::from_ref(&meerkat_mob::ids::AgentIdentity::from("digest-owner")),
                // A settle bound only: the assertions below check state, not elapsed time.
                Some(Duration::from_secs(30)),
            )
            .await
            .expect("member kickoff should settle");
        let baseline_llm_calls = llm_calls.load(Ordering::SeqCst);
        let member_id = crate::member_comms_id::mob_member_id("digest-owner").to_string();
        let content = meerkat_core::ContentInput::Text("run the digest".to_string());
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("schedule-dedup-carrier".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                mob_id: "schedule-dedup".to_string(),
                member_id: member_id.clone(),
                action: ScheduledMobAction::Send {
                    content: content.clone(),
                    render_metadata: None,
                },
            })),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let delivery_identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);

        let first_host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: handle.clone(),
                identity_runtime: None,
                fires: None,
            },
        };
        let first = first_host
            .deliver_internal_member_prompt(
                &occurrence,
                &delivery_identity,
                "schedule-dedup",
                &member_id,
                &content,
            )
            .await
            .expect("first schedule host must own the local member delivery")
            .expect("the delivery is answered, not deferred");
        let first_terminal = first.completion.await.expect("first terminal");
        let first_work_ref = first.receipt.detail.clone().unwrap_or_else(|| {
            panic!(
                "first receipt carries derived work ref: receipt={:?}, terminal={first_terminal:?}",
                first.receipt
            )
        });
        drop(first_host);

        // Recreate the Meta host boundary and replay the exact occurrence
        // identity, matching a driver reclaim after the previous host dies.
        let replacement_host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle,
                identity_runtime: None,
                fires: None,
            },
        };
        let second = replacement_host
            .deliver_internal_member_prompt(
                &occurrence,
                &delivery_identity,
                "schedule-dedup",
                &member_id,
                &content,
            )
            .await
            .expect("replacement schedule host must own the local member redelivery")
            .expect("the delivery is answered, not deferred");
        let second_work_ref = second
            .receipt
            .detail
            .clone()
            .expect("redelivery receipt carries derived work ref");
        second.completion.await.expect("redelivery terminal");
        assert_eq!(
            first_work_ref, second_work_ref,
            "host replacement must preserve the exact derived work authority"
        );
        assert_eq!(
            second.receipt.correlation_id,
            Some(delivery_identity.correlation_id.clone())
        );

        // The stable authority above is the seam owned here. Keep a direct
        // end-to-end sanity check that the admitted work executes, then let
        // runtime shutdown drain before checking Meerkat's dedup result.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while llm_calls.load(Ordering::SeqCst) <= baseline_llm_calls {
            assert!(
                std::time::Instant::now() < deadline,
                "the deduplicated work must still execute once"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        runtime.shutdown().await;
        assert_eq!(
            llm_calls.load(Ordering::SeqCst),
            baseline_llm_calls + 1,
            "the shared work authority must execute once beyond the kickoff baseline"
        );
    }

    /// Task #50 carrier regression, IDENTITY-RUNTIME half: crash redelivery
    /// of one occurrence through the FULL Meta chain - schedule host
    /// (`deliver_mob_target`) -> `DispatchInput` (both identity halves) ->
    /// identity-runtime admission matrix -> `BridgeDelivery` ->
    /// `SessionBridge::deliver_admitted` (production `MobSessionBridge`) ->
    /// `submit_work_with_mode_and_delivery_identity` - executes the member
    /// turn exactly once. The identity is minted the way the driver mints it
    /// (`ScheduleDeliveryIdentity::for_occurrence`), the first host is
    /// dropped BEFORE the admitted work reaches a terminal (the driver
    /// reclaim shape: delivery lease expires while the work is in flight),
    /// and the replacement host replays the exact identity. If ANY hop drops
    /// the carrier, the replay mints a second unit of work and the count
    /// goes to 2; if a hop half-drops it, the typed admission refusal fails
    /// the delivery; if the identity door is bypassed, the receipt grows the
    /// direct-door work_ref stamp. All three defects turn this red.
    #[tokio::test(flavor = "multi_thread")]
    async fn internal_schedule_crash_redelivery_through_identity_runtime_executes_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let llm_calls = Arc::new(AtomicUsize::new(0));
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let factory = AgentFactory::new(temp_dir.path()).comms(true);
        let session_service = Arc::new(meerkat::build_ephemeral_service(
            factory,
            Config::default(),
            4,
        ));
        let definition = meerkat_mob::MobDefinition::from_toml(
            r#"
[mob]
id = "schedule-dedup-identity"

[profiles.general]
model = "gpt-5.5"
external_addressable = false

[profiles.general.tools]
comms = true
"#,
        )
        .expect("schedule dedup identity mob definition");
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(CountingLlmClient {
                calls: llm_calls.clone(),
            })),
        });
        let runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "schedule-dedup-identity".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap schedule dedup identity runtime");
        let handle = runtime.mob_handle();

        // An identity-first member: the roster id is the mk--encoded
        // generated runtime alias, exactly the shape a downstream app schedules
        // address (the binding stores the roster id).
        let roster_id = crate::member_comms_id::mob_member_id_str("digest:main").into_owned();
        assert!(
            roster_id.starts_with("mk--"),
            "precondition: identity-first roster ids are marker-encoded"
        );
        let roster_identity = meerkat_mob::ids::AgentIdentity::from(roster_id.clone());
        // Seated under the durable-identity continuity marker, as
        // identity-first materialization seats a member, so the declaration
        // of the identity's registration below adopts it.
        let mut member_spec = meerkat_mob::SpawnMemberSpec::new(
            meerkat_mob::ProfileName::from("general"),
            roster_identity.clone(),
        );
        member_spec.continuity_intent = meerkat_mob::SpawnContinuityIntent::DurableIdentity {
            continuity_key: roster_id.clone(),
        };
        handle
            .ensure_member(member_spec)
            .await
            .expect("spawn identity-first member");
        handle
            .wait_for_members_kickoff_complete(
                std::slice::from_ref(&roster_identity),
                // A settle bound only: the assertions below check state, not elapsed time.
                Some(Duration::from_secs(30)),
            )
            .await
            .expect("identity-first member kickoff should settle");
        let baseline_llm_calls = llm_calls.load(Ordering::SeqCst);

        // Durable identity authority over that member, bridged to the mob by
        // the PRODUCTION MobSessionBridge (the gateway wiring). The decoded
        // roster id IS the durable identity, and Core's journal binds the
        // member spawned above: the identity runtime reads it from there.
        let public_member_alias =
            crate::member_comms_id::runtime_alias_str(&roster_id).into_owned();
        let identity = crate::identity_first::AgentIdentity::parse(&public_member_alias)
            .expect("roster id must decode to a durable identity");
        let continuity_store = Arc::new(
            crate::identity_first::LocalContinuityStore::in_memory().expect("identity store"),
        );
        let lease_provider = Arc::new(crate::identity_first::LocalLeaseProvider::new());
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store,
                lease_provider,
                runtime_instance_id: "schedule-dedup-identity".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                    handle.clone(),
                ))),
                default_timeout: None,
            },
        ));
        identity_runtime
            .register(crate::identity_first::DurableAgentSpec {
                identity,
                profile: meerkat_mob::ProfileName::from("general"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");

        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("schedule-dedup-identity-carrier".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                mob_id: "schedule-dedup-identity".to_string(),
                member_id: roster_id,
                action: ScheduledMobAction::Send {
                    content: meerkat_core::ContentInput::Text("run the digest".to_string()),
                    render_metadata: None,
                },
            })),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let TargetBinding::Mob(binding) = &schedule.target else {
            unreachable!("test schedule is mob-targeted")
        };
        // Minted exactly the way the driver mints it at delivery time.
        let delivery_identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);

        let first_host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: handle.clone(),
                identity_runtime: Some(identity_runtime.clone()),
                fires: None,
            },
        };
        let first = first_host
            .deliver_mob_target(&occurrence, &delivery_identity, binding)
            .await
            .expect("first host delivery");
        assert!(
            first.receipt.detail.is_none(),
            "the identity-runtime door must handle this member (the direct \
             fallback door stamps a work_ref detail): {:?}",
            first.receipt.detail
        );
        assert_eq!(
            first.receipt.correlation_id,
            Some(delivery_identity.correlation_id.clone())
        );
        let first_terminal = first.completion.await.expect("first delivery terminal");
        assert_eq!(
            first_terminal.phase,
            OccurrencePhase::Completed,
            "identity-door delivery must be admitted: {:?}",
            first_terminal.detail
        );

        // Kill the host boundary BEFORE the admitted work reaches a
        // terminal (no settle wait), then replay the exact occurrence
        // identity through a replacement host - the driver's lease-expiry
        // reclaim shape.
        drop(first_host);
        let replacement_host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle,
                identity_runtime: Some(identity_runtime),
                fires: None,
            },
        };
        let second = replacement_host
            .deliver_mob_target(&occurrence, &delivery_identity, binding)
            .await
            .expect("replacement host redelivery");
        assert!(
            second.receipt.detail.is_none(),
            "redelivery must also take the identity-runtime door: {:?}",
            second.receipt.detail
        );
        assert_eq!(
            second.receipt.correlation_id,
            Some(delivery_identity.correlation_id.clone())
        );
        let second_terminal = second.completion.await.expect("redelivery terminal");
        assert_eq!(
            second_terminal.phase,
            OccurrencePhase::Completed,
            "redelivery of the same identity must dedup, not refuse: {:?}",
            second_terminal.detail
        );

        // Exactly one member-turn execution across both deliveries.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while llm_calls.load(Ordering::SeqCst) <= baseline_llm_calls {
            assert!(
                std::time::Instant::now() < deadline,
                "the admitted work must still execute once"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        runtime.shutdown().await;
        assert_eq!(
            llm_calls.load(Ordering::SeqCst),
            baseline_llm_calls + 1,
            "crash redelivery of one occurrence identity must execute the \
             member turn exactly once end to end"
        );
    }

    #[tokio::test]
    async fn identity_dispatch_without_session_bridge_is_terminal_runtime_rejected() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let factory = AgentFactory::new(temp_dir.path()).comms(true);
        let session_service = Arc::new(meerkat::build_ephemeral_service(
            factory,
            Config::default(),
            4,
        ));
        let definition = meerkat_mob::MobDefinition::from_toml(
            r#"
[mob]
id = "schedule-none"

[profiles.general]
model = "gpt-5.5"
external_addressable = true
"#,
        )
        .expect("schedule test mob definition");
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            // `TestClient::default()` DOES synthesize accounting under 0.8.22,
            // but under `Provider::Other` - and every profile here is
            // `gpt-5.5`, whose canonical owner is `Provider::OpenAI`, so the
            // turn would fail closed with
            // `normalized_provider_accounting_identity_mismatch`. See the rule
            // in `tests/support/llm_usage.rs`.
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            ))),
        });
        let runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "schedule-none".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap schedule test runtime");

        let identity =
            crate::identity_first::AgentIdentity::parse("domain:scheduled").expect("identity");
        let alias = "rt:domain:scheduled:0";
        let lease_provider = Arc::new(crate::identity_first::LocalLeaseProvider::new());
        // No session bridge: the registered identity has no Core to read, so
        // it is Dormant and its scheduled delivery has nothing to wake.
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("identity store"),
                ),
                lease_provider,
                runtime_instance_id: "schedule-none".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: None,
                default_timeout: None,
            },
        ));
        identity_runtime
            .register(crate::identity_first::DurableAgentSpec {
                identity,
                profile: meerkat_mob::ProfileName::from("general"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");

        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("identity-no-bridge".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: ScheduledSessionAction::Prompt {
                    prompt: meerkat_core::ContentInput::Text("deliver".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: runtime.mob_handle(),
                identity_runtime: Some(identity_runtime),
                fires: None,
            },
        };

        let dispatch = host
            .deliver_internal_member_prompt(
                &occurrence,
                &meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence),
                "schedule-none",
                alias,
                &meerkat_core::ContentInput::Text("deliver".to_string()),
            )
            .await
            .expect("identity dispatch must be handled terminally")
            .expect("the delivery is answered, not deferred");
        let terminal = dispatch.completion.await.expect("delivery terminal");
        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(meerkat::DeliveryFailureReason::RuntimeRejected)
        );
        // Without a session bridge Core holds no member for the identity, so
        // the generated alias the delivery names is not current: the identity
        // runtime refuses it as a stale alias, typed, before anything is
        // delivered, and the occurrence records that refusal as its detail.
        assert!(
            terminal.detail.as_deref().is_some_and(|detail| {
                detail.contains("identity schedule delivery failed (member rt:domain:scheduled:0)")
                    && detail.contains("stale runtime alias for domain:scheduled")
            }),
            "{:?}",
            terminal.detail
        );

        // The internal lane is this mob's: the same fire naming a member of
        // another mob is not delivered through it, whatever identity runtime
        // the host carries, and falls to the wrapped host.
        assert!(
            host.deliver_internal_member_prompt(
                &occurrence,
                &meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence),
                "another-mob",
                alias,
                &meerkat_core::ContentInput::Text("deliver".to_string()),
            )
            .await
            .is_none(),
            "a fire addressed to another mob's member took this mob's internal lane"
        );

        runtime.shutdown().await;
    }

    /// A schedule fire addressed to a name this runtime has not registered,
    /// which Core holds for an identity, is answered at the internal door by
    /// the identity's refusal, never by a member door: a removed identity
    /// (whose name no roster pass registers again) ends the fire
    /// `TargetMissing`, and an entry a host declared, before this process's
    /// roster pass registered it, leaves the fire reclaimable
    /// (`DeliveryRepairDeferred`). Nothing reaches a member. (An identity
    /// created at runtime is no such name: its door registers it from its
    /// row, and the fire reaches its member.) The identity door answers the
    /// two alike for the binding the wake of a wait on a work item carries
    /// for a member, so such a wake ends only for a removed identity.
    ///
    /// RED: read `identity_for_member_mutation`'s refusal as "no identity"
    /// (the fire is then not the internal door's, and falls back to the
    /// surface's member door), or keep a final refusal reclaimable (the fire
    /// of a removed identity is then retried for good).
    #[tokio::test]
    async fn a_schedule_fire_to_an_unregistered_identity_name_ends_typed_or_stays_reclaimable() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let factory = AgentFactory::new(temp_dir.path()).comms(true);
        let session_service = Arc::new(meerkat::build_ephemeral_service(
            factory,
            Config::default(),
            4,
        ));
        let definition = meerkat_mob::MobDefinition::from_toml(
            r#"
[mob]
id = "schedule-unregistered"

[profiles.general]
model = "gpt-5.5"
external_addressable = true
"#,
        )
        .expect("schedule test mob definition");
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            ))),
        });
        let runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "schedule-unregistered".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap schedule test runtime");

        let bridge = Arc::new(crate::identity_first::core_test_bridge::CoreReadsBridge::default());
        let removed =
            crate::identity_first::AgentIdentity::parse("sched-removed").expect("identity");
        let declared =
            crate::identity_first::AgentIdentity::parse("sched-declared").expect("identity");
        // Core holds a member of the declared entry; its read names no
        // member of the removed identity.
        crate::identity_first::core_test_bridge::bind_live(
            &bridge.core,
            &declared,
            &meerkat_mob::ProfileName::from("general"),
            1,
            Some(SessionId::new()),
        )
        .expect("Core's member");
        bridge.hold_removed(&removed);
        bridge.hold_declared(&declared);
        // This process has run no roster pass: it registered nothing.
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("identity store"),
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: "schedule-unregistered".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(bridge.clone()),
                default_timeout: None,
            },
        ));

        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("identity-unregistered".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: ScheduledSessionAction::Prompt {
                    prompt: meerkat_core::ContentInput::Text("deliver".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: runtime.mob_handle(),
                identity_runtime: Some(identity_runtime),
                fires: None,
            },
        };
        let delivery = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let content = meerkat_core::ContentInput::Text("deliver".to_string());

        // A removed identity: the fire ends typed, its target missing.
        let dispatch = host
            .deliver_internal_member_prompt(
                &occurrence,
                &delivery,
                "schedule-unregistered",
                "sched-removed",
                &content,
            )
            .await
            .expect("the identity's refusal answers the fire, never a member door")
            .expect("a final refusal ends the fire, it is not deferred");
        let terminal = dispatch.completion.await.expect("delivery terminal");
        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(meerkat::DeliveryFailureReason::TargetMissing),
            "{:?}",
            terminal.detail
        );

        // A declared entry before its roster pass: the fire stays reclaimable.
        match host
            .deliver_internal_member_prompt(
                &occurrence,
                &delivery,
                "schedule-unregistered",
                "sched-declared",
                &content,
            )
            .await
        {
            Some(Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail, .. })) => {
                assert!(detail.contains("sched-declared"), "{detail}");
            }
            Some(Err(other)) => panic!("the fire stays reclaimable, not {other:?}"),
            Some(Ok(_)) => panic!("the fire of an entry before its roster pass is deferred"),
            None => panic!("the identity's refusal answers the fire, never a member door"),
        }

        // The same two names through the identity door, with the binding the
        // wake of a wait on a work item carries for a member: the member's
        // schedule identity with no role named, and a plain prompt. The
        // lane answers them alike, so such a wake ends for a removed identity
        // and stays owed for an entry before its roster pass.
        let wake_for = |member: &str| {
            meerkat::IdentityTargetBinding::resumable(
                meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                    mob_id: "schedule-unregistered".to_string(),
                    role: String::new(),
                    member: member.to_string(),
                }),
                ScheduledSessionAction::Prompt {
                    prompt: content.clone(),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            )
        };
        let dispatch = host
            .deliver_identity_target(&occurrence, &delivery, &wake_for("sched-removed"))
            .await
            .expect("a final refusal ends the fire, it is not deferred")
            .expect("the identity's refusal answers the fire, never the wrapped host");
        let terminal = dispatch.completion.await.expect("delivery terminal");
        assert_eq!(
            (terminal.phase, terminal.delivery_failure_reason),
            (
                OccurrencePhase::DeliveryFailed,
                Some(meerkat::DeliveryFailureReason::TargetMissing)
            ),
            "{:?}",
            terminal.detail
        );
        match host
            .deliver_identity_target(&occurrence, &delivery, &wake_for("sched-declared"))
            .await
        {
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail, .. }) => {
                assert!(detail.contains("sched-declared"), "{detail}");
            }
            Err(other) => panic!("the fire stays reclaimable, not {other:?}"),
            Ok(Some(_)) => panic!("the fire of an entry before its roster pass is deferred"),
            Ok(None) => panic!("the identity's refusal answers the fire, never the wrapped host"),
        }
        assert!(bridge.delivered().is_empty(), "nothing reaches a member");
        runtime.shutdown().await;
    }

    struct CreatedMemberHost {
        runtime: crate::UnifiedRuntime,
        host: InternalDeliveryScheduleMobHost,
        llm_calls: Arc<std::sync::atomic::AtomicUsize>,
        /// The messages of every request the mob's model was sent, in order.
        asked: Arc<std::sync::Mutex<Vec<String>>>,
        _temp_dir: tempfile::TempDir,
    }

    /// An activated mob with a store-created member and a production session bridge.
    /// A caller may deliver to the member without planning any occurrence.
    async fn created_member_host(mob_id: &str) -> CreatedMemberHost {
        use std::sync::atomic::AtomicUsize;

        let llm_calls = Arc::new(AtomicUsize::new(0));
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let factory = AgentFactory::new(temp_dir.path()).comms(true);
        let session_service = Arc::new(meerkat::build_ephemeral_service(
            factory,
            Config::default(),
            4,
        ));
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.general]
model = "gpt-5.5"
external_addressable = true

[profiles.general.tools]
comms = true
"#
        ))
        .expect("schedule test mob definition");
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(AskedLlmClient {
                counting: CountingLlmClient {
                    calls: llm_calls.clone(),
                },
                asked: asked.clone(),
            })),
        });
        let mut runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: mob_id.to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap schedule test runtime");
        // The host completes the runtime's bootstrap: an agent created at
        // run time is built only after that.
        runtime
            .activate_without_identity_context()
            .await
            .expect("complete the runtime's bootstrap");
        let handle = runtime.mob_handle();

        // An identity created at runtime: Core seats it Dormant, and its row
        // in the mob's identity store holds its spec.
        let operation = meerkat_mob::IdentityOperation::new(
            "create-sched-keeper",
            meerkat_core::approval::decision::Sha256Digest::of(b"create-sched-keeper").as_str(),
        );
        let created = handle
            .create_store_owned_identities(
                meerkat_mob::StoreOwnedIdentityCreate::new(
                    operation,
                    meerkat_mob::IdentityChangeRequesterInput::host("console"),
                    vec![meerkat_mob::CreatedIdentityRequest::new(
                        meerkat_mob::CreatedIdentitySpec::new("sched-keeper", "general"),
                    )],
                ),
                meerkat_mob::IdentityChangeConsentInput::Policy(
                    meerkat_mob::IdentityPolicyOutcome::Allow,
                ),
            )
            .await
            .map(|created| created.change);
        assert!(
            matches!(
                created,
                Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
            ),
            "{created:?}"
        );
        assert!(
            matches!(
                handle.identity_entry(&meerkat_mob::AgentIdentity::from("sched-keeper")),
                Ok(meerkat_mob::IdentityEntryRead::Entry(entry))
                    if matches!(entry.standing, meerkat_mob::EntryStanding::Seated(_))
            ),
            "Core seats the created identity's member"
        );

        // This runtime has run no roster pass and registered nothing.
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("identity store"),
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: mob_id.to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                    handle.clone(),
                ))),
                default_timeout: None,
            },
        ));

        let host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: runtime.mob_handle(),
                identity_runtime: Some(identity_runtime),
                fires: None,
            },
        };
        CreatedMemberHost {
            runtime,
            host,
            llm_calls,
            asked,
            _temp_dir: temp_dir,
        }
    }

    /// A schedule fire addressed to an identity created at runtime (a created
    /// entry of Core's mob, its record its row in the mob's identity store)
    /// that this runtime has not registered goes through the identity's
    /// door, over the production `MobSessionBridge`: the door registers the
    /// identity from its row, and the fire reaches its member.
    ///
    /// RED before Meta served created identities: the fire ended
    /// `TargetMissing` at the internal door, and nothing reached the member.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_schedule_fire_to_an_identity_created_at_runtime_is_delivered_through_its_door() {
        let CreatedMemberHost {
            runtime,
            host,
            llm_calls,
            _temp_dir,
            ..
        } = created_member_host("schedule-created").await;
        let baseline_llm_calls = llm_calls.load(Ordering::SeqCst);
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("identity-created".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: ScheduledSessionAction::Prompt {
                    prompt: meerkat_core::ContentInput::Text("deliver".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let delivery = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        let content = meerkat_core::ContentInput::Text("deliver".to_string());

        let dispatch = host
            .deliver_internal_member_prompt(
                &occurrence,
                &delivery,
                "schedule-created",
                "sched-keeper",
                &content,
            )
            .await
            .expect("the identity's door answers the fire, never a member door")
            .expect("the fire is not deferred");
        let terminal = dispatch.completion.await.expect("delivery terminal");
        assert_eq!(
            terminal.phase,
            OccurrencePhase::Completed,
            "the fire goes through the created identity's door: {:?}",
            terminal.detail
        );
        assert!(
            host.lane
                .identity_runtime
                .as_ref()
                .expect("identity runtime")
                .contains(
                    &crate::identity_first::AgentIdentity::parse("sched-keeper").expect("identity")
                )
                .await,
            "the door registered the created identity"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while llm_calls.load(Ordering::SeqCst) <= baseline_llm_calls {
            assert!(
                std::time::Instant::now() < deadline,
                "the fire reaches the created identity's member"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        runtime.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn expiry_lane_replays_one_native_input_for_a_created_member() {
        use meerkat::surface::{IdentityWakeDelivery, ScheduleAdmissionOutcome};
        use meerkat_mob::{BoundedResultSpec, DeliveryTerminalResolution, DeliveryTerminalWait};

        let mob_id = "schedule-created-expiry";
        let CreatedMemberHost {
            runtime,
            host,
            llm_calls,
            _temp_dir,
            ..
        } = created_member_host(mob_id).await;
        let member = meerkat_mob::AgentIdentity::from("sched-keeper");
        let binding = meerkat::IdentityTargetBinding::resumable(
            meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                mob_id: mob_id.to_string(),
                role: String::new(),
                member: member.to_string(),
            }),
            ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text("the schedule expired".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        );
        let schedule_id = meerkat::ScheduleId::new();
        let key = format!("schedule-expired:{schedule_id}:2");
        let identity = meerkat::ScheduleDeliveryIdentity {
            correlation_id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, key.as_bytes())
                .to_string(),
            idempotency_key: key,
        };
        let native_identity = meerkat_mob::MobDeliveryIdentity::new(
            identity.idempotency_key.clone(),
            identity.correlation_id.clone(),
        )
        .expect("valid expiry delivery identity");
        let result_spec = BoundedResultSpec::new("turn_output", 1024).expect("bounded result");
        let deliver_and_observe = || async {
            assert_eq!(
                host.deliver_identity_wake(&schedule_id, &identity, &binding)
                    .await
                    .expect("expiry wake is not deferred"),
                Some(IdentityWakeDelivery::admitted(
                    ScheduleAdmissionOutcome::Accepted
                )),
                "the member's own host admits the wake, without a fallback",
            );
            let report = host
                .lane
                .handle
                .wait_bounded_work_for_identity_with_delivery_identity(
                    &member,
                    &native_identity,
                    &result_spec,
                    meerkat_core::time_compat::Instant::now() + Duration::from_secs(30),
                )
                .await
                .expect("read the member's input by the supplied expiry key");
            let DeliveryTerminalWait::Terminal(record) = report.work() else {
                panic!("the keyed expiry input did not complete: {report:?}");
            };
            assert!(
                matches!(
                    record.resolution(),
                    DeliveryTerminalResolution::Receipt {
                        runtime_run_id: Some(_),
                        result: Ok(_),
                        ..
                    }
                ),
                "the member ran the expiry input: {record:?}"
            );
            record.input_id().clone()
        };
        let first = deliver_and_observe().await;
        let calls_after_first = llm_calls.load(Ordering::SeqCst);
        assert_eq!(
            deliver_and_observe().await,
            first,
            "a replay finds the original input"
        );
        runtime.shutdown().await;
        assert_eq!(
            llm_calls.load(Ordering::SeqCst),
            calls_after_first,
            "replaying the completed expiry wake must not start another turn"
        );
    }

    /// One planned occurrence of a schedule made now, and its delivery
    /// identity: what a lane is handed with a fire.
    fn a_fire_made_now() -> (Occurrence, meerkat::ScheduleDeliveryIdentity) {
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("identity-read".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: ScheduledSessionAction::Prompt {
                    prompt: meerkat_core::ContentInput::Text("deliver".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let delivery = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        (occurrence, delivery)
    }

    /// What a lane of the mob `mob_id` has its fires read by, over the
    /// record `owners` of who held each name.
    fn fires_read_over(owners: &crate::private_owners::PrivateOwners, mob_id: &str) -> LaneFires {
        LaneFires::new(
            EndedHolderFires::new(
                owners,
                crate::member_key::DefaultMob::new(meerkat_mob::MobId::from(mob_id)),
            ),
            ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new())),
        )
    }

    /// The text of the fire a lane row hands its lane, and of the wake that
    /// tells of a schedule's expiry: what a row looks for in the requests
    /// the model was sent.
    const FIRE_TEXT: &str = "FIRE-TEXT-OF-A-LANE-ROW";
    const EXPIRY_WAKE_TEXT: &str = "EXPIRY-WAKE-TEXT-OF-A-LANE-ROW";

    /// Whether a request the model was sent holds `text`.
    fn reached_a_model(asked: &Arc<std::sync::Mutex<Vec<String>>>, text: &str) -> bool {
        asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|request| request.contains(text))
    }

    /// Wait until the kickoff turn of `member` has settled. A member the mob
    /// spawns runs one, and so does an identity created at run time under
    /// the mob's default runtime mode, which Core embodies at its create.
    /// That turn asks the member's model, so a row that counts the model's
    /// calls settles it first.
    async fn kickoff_settled(host: &InternalDeliveryScheduleMobHost, member: &str) {
        host.lane
            .handle
            .wait_for_members_kickoff_complete(
                std::slice::from_ref(&meerkat_mob::ids::AgentIdentity::from(member)),
                Some(Duration::from_secs(30)),
            )
            .await
            .expect("the member's kickoff should settle");
    }

    /// What both lanes are held to with a read that cannot decide: `host`'s
    /// lane defers a fire for `member` of the mob `mob_id` with what the
    /// read said, and the wake that tells of a schedule's expiry likewise,
    /// and neither asks the member's model: the model's calls do not move,
    /// and neither text is in a request it was sent (`asked`). The member's
    /// kickoff turn is settled before the model's calls are counted
    /// ([`kickoff_settled`]).
    async fn a_lane_defers_what_its_read_cannot_decide(
        host: &InternalDeliveryScheduleMobHost,
        mob_id: &str,
        member: &str,
        llm_calls: &Arc<std::sync::atomic::AtomicUsize>,
        asked: &Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        kickoff_settled(host, member).await;
        let baseline_llm_calls = llm_calls.load(Ordering::SeqCst);
        let (occurrence, delivery) = a_fire_made_now();
        let content = meerkat_core::ContentInput::Text(FIRE_TEXT.to_string());

        let answer = host
            .deliver_internal_member_prompt(&occurrence, &delivery, mob_id, member, &content)
            .await
            .expect("the member's lane answers the fire");
        match answer {
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail }) => assert!(
                detail.contains("has not read the mob's journal yet"),
                "the fire is deferred with what its read said: {detail}"
            ),
            Err(other) => panic!("the fire is deferred by its read: {other:?}"),
            Ok(_) => panic!("a fire its read cannot decide is not delivered"),
        }

        // The wake that tells of a schedule's expiry takes the same lane.
        let binding = meerkat::IdentityTargetBinding::resumable(
            meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                mob_id: mob_id.to_string(),
                role: String::new(),
                member: member.to_string(),
            }),
            ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text(EXPIRY_WAKE_TEXT.to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        );
        let schedule_id = meerkat::ScheduleId::new();
        let key = format!("schedule-expired:{schedule_id}:2");
        let identity = meerkat::ScheduleDeliveryIdentity {
            correlation_id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, key.as_bytes())
                .to_string(),
            idempotency_key: key,
        };
        match host
            .deliver_identity_wake(&schedule_id, &identity, &binding)
            .await
        {
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail }) => assert!(
                detail.contains("has not read the mob's journal yet"),
                "the wake is deferred with what its read said: {detail}"
            ),
            other => panic!("a wake its read cannot decide is deferred: {other:?}"),
        }

        tokio::time::sleep(Duration::from_millis(300)).await;
        let asked_since = llm_calls.load(Ordering::SeqCst) - baseline_llm_calls;
        let fire_reached = reached_a_model(asked, FIRE_TEXT);
        let wake_reached = reached_a_model(asked, EXPIRY_WAKE_TEXT);
        println!(
            "ROW: the fire and the expiry wake for {member}, which the read could not decide, \
             were deferred; the model was asked {asked_since} times since; the fire's text \
             reached a model request: {fire_reached}; the wake's text reached one: {wake_reached}"
        );
        assert_eq!(asked_since, 0, "nothing asked the member's model");
        assert!(!fire_reached, "the fire's text reached no model request");
        assert!(!wake_reached, "the wake's text reached no model request");
    }

    /// The identity runtime's lane has a fire read before anything is
    /// prepared or admitted for it, against the member Core holds for the
    /// identity. A fire the read cannot decide (the record owes a first
    /// read) is deferred with what the read said, the member's model is not
    /// asked, and so is the wake that tells of a schedule's expiry.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_identity_lane_defers_a_fire_its_read_cannot_decide() {
        let mob_id = "schedule-created-read-kept";
        let CreatedMemberHost {
            runtime,
            mut host,
            llm_calls,
            asked,
            _temp_dir,
        } = created_member_host(mob_id).await;
        // A record that owes a first read cannot say who held a name, so
        // every read of a fire keeps it.
        let cannot_say = crate::private_owners::PrivateOwners::default();
        let _owed = cannot_say.owe_a_first_read_in_tests();
        host.lane.fires = Some(fires_read_over(&cannot_say, mob_id));
        a_lane_defers_what_its_read_cannot_decide(
            &host,
            mob_id,
            "sched-keeper",
            &llm_calls,
            &asked,
        )
        .await;
        runtime.shutdown().await;
    }

    /// The member lane has a fire read against the roster entry it is about
    /// to submit to, before it submits anything: a fire the read cannot
    /// decide is deferred with what the read said, the member's model is
    /// not asked, and so is the wake that tells of a schedule's expiry. The
    /// member is one no identity of the runtime holds, so the lane submits
    /// to it itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_member_lane_defers_a_fire_its_read_cannot_decide() {
        let mob_id = "schedule-member-read-kept";
        let CreatedMemberHost {
            runtime,
            mut host,
            llm_calls,
            asked,
            _temp_dir,
        } = created_member_host(mob_id).await;
        runtime
            .spawn_many(vec![meerkat_mob::SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("general"),
                meerkat_mob::ids::AgentIdentity::from("digest-owner"),
            )])
            .await
            .expect("spawn member");
        // The fixture's own identity runs a kickoff turn in the same mob; it
        // is settled too, so no call of its model falls into the row's count.
        kickoff_settled(&host, "sched-keeper").await;
        let cannot_say = crate::private_owners::PrivateOwners::default();
        let _owed = cannot_say.owe_a_first_read_in_tests();
        host.lane.fires = Some(fires_read_over(&cannot_say, mob_id));
        a_lane_defers_what_its_read_cannot_decide(
            &host,
            mob_id,
            "digest-owner",
            &llm_calls,
            &asked,
        )
        .await;
        runtime.shutdown().await;
    }

    /// The identity runtime's lane delivers a fire its read lets through:
    /// read against the launch's own record of who held each name, which
    /// follows the mob's journal, the fire reaches the member Core holds
    /// for the identity: its delivery ends completed, and its text is in a
    /// request the member's model was sent.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_identity_lane_delivers_a_fire_its_read_lets_through() {
        let mob_id = "schedule-created-read-through";
        let CreatedMemberHost {
            runtime,
            mut host,
            asked,
            _temp_dir,
            ..
        } = created_member_host(mob_id).await;
        let owners = runtime.mob_runtime().private_owners().clone();
        // The launch's record reads its mob's journal in the background.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !owners.reads_who_held_names_in(mob_id) {
            assert!(
                std::time::Instant::now() < deadline,
                "the launch's record reads who held the names of its mob"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        host.lane.fires = Some(fires_read_over(&owners, mob_id));
        let (occurrence, delivery) = a_fire_made_now();
        let content = meerkat_core::ContentInput::Text(FIRE_TEXT.to_string());

        let dispatch = host
            .deliver_internal_member_prompt(
                &occurrence,
                &delivery,
                mob_id,
                "sched-keeper",
                &content,
            )
            .await
            .expect("the identity's lane answers the fire")
            .expect("a fire its read lets through is not deferred");
        let terminal = dispatch.completion.await.expect("delivery terminal");
        assert_eq!(
            terminal.phase,
            OccurrencePhase::Completed,
            "the fire goes through the identity's door: {:?}",
            terminal.detail
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while !reached_a_model(&asked, FIRE_TEXT) {
            assert!(
                std::time::Instant::now() < deadline,
                "the fire's text reaches a request of the member's model"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        println!(
            "ROW: the fire its read let through ended {:?}; its text reached a model request: {}",
            terminal.phase,
            reached_a_model(&asked, FIRE_TEXT)
        );
        runtime.shutdown().await;
    }

    /// A schedule fire's internal door over a real Core mob `mob_id`: the
    /// runtime, an identity runtime over the production `MobSessionBridge`
    /// that has run no roster pass (it registered nothing), the internal
    /// door, and one planned occurrence. Core creates `sched-keeper` at
    /// runtime from `request`, and archives it when `archive` is set.
    struct CreatedIdentityFire {
        runtime: crate::UnifiedRuntime,
        host: InternalDeliveryScheduleMobHost,
        occurrence: Occurrence,
        delivery: meerkat::ScheduleDeliveryIdentity,
        _temp_dir: tempfile::TempDir,
    }

    async fn created_identity_fire(
        mob_id: &str,
        request: meerkat_mob::CreatedIdentityRequest,
        archive: bool,
    ) -> CreatedIdentityFire {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let factory = AgentFactory::new(temp_dir.path()).comms(true);
        let session_service = Arc::new(meerkat::build_ephemeral_service(
            factory,
            Config::default(),
            4,
        ));
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.general]
model = "gpt-5.5"
external_addressable = true

[profiles.general.tools]
comms = true
"#
        ))
        .expect("schedule test mob definition");
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(CountingLlmClient {
                calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            })),
        });
        let runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: mob_id.to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap schedule test runtime");
        let handle = runtime.mob_handle();
        let operation = |name: &str| {
            meerkat_mob::IdentityOperation::new(
                name,
                meerkat_core::approval::decision::Sha256Digest::of(name.as_bytes()).as_str(),
            )
        };
        let allow = || {
            meerkat_mob::IdentityChangeConsentInput::Policy(
                meerkat_mob::IdentityPolicyOutcome::Allow,
            )
        };
        let created = handle
            .create_store_owned_identities(
                meerkat_mob::StoreOwnedIdentityCreate::new(
                    operation("create-sched-keeper"),
                    meerkat_mob::IdentityChangeRequesterInput::host("console"),
                    vec![request],
                ),
                allow(),
            )
            .await
            .map(|created| created.change);
        assert!(
            matches!(
                created,
                Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
            ),
            "{created:?}"
        );
        if archive {
            let archived = handle
                .archive_identity(
                    meerkat_mob::IdentityArchiveChange::new(
                        operation("archive-sched-keeper"),
                        meerkat_mob::IdentityChangeRequesterInput::host("console"),
                        "sched-keeper",
                    ),
                    allow(),
                )
                .await;
            assert!(
                matches!(
                    archived,
                    Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
                ),
                "{archived:?}"
            );
        }
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("identity store"),
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: mob_id.to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                    handle.clone(),
                ))),
                default_timeout: None,
            },
        ));
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("identity-created".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::session(SessionTargetBinding::ExactSession {
                session_id: SessionId::new(),
                action: ScheduledSessionAction::Prompt {
                    prompt: meerkat_core::ContentInput::Text("deliver".to_string()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: runtime.mob_handle(),
                identity_runtime: Some(identity_runtime),
                fires: None,
            },
        };
        let delivery = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
        CreatedIdentityFire {
            runtime,
            host,
            occurrence,
            delivery,
            _temp_dir: temp_dir,
        }
    }

    /// A schedule fire addressed to an identity created at runtime that Core
    /// archived is answered at the internal door from Core's entry: the fire
    /// ends for good, typed, its detail naming the archive and Core's
    /// `unarchive_identity`, which seats it again. Nothing reaches a member.
    ///
    /// RED before the refusal read Core's entry: the fire ended with "in
    /// state Dormant", naming neither the archive nor its way back.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_schedule_fire_to_an_archived_identity_created_at_runtime_ends_typed_naming_its_unarchive()
     {
        let fire = created_identity_fire(
            "schedule-created-archived",
            meerkat_mob::CreatedIdentityRequest::new(meerkat_mob::CreatedIdentitySpec::new(
                "sched-keeper",
                "general",
            )),
            true,
        )
        .await;
        let dispatch = fire
            .host
            .deliver_internal_member_prompt(
                &fire.occurrence,
                &fire.delivery,
                "schedule-created-archived",
                "sched-keeper",
                &meerkat_core::ContentInput::Text("deliver".to_string()),
            )
            .await
            .expect("the identity's door answers the fire, never a member door")
            .expect("a final refusal ends the fire, it is not deferred");
        let terminal = dispatch.completion.await.expect("delivery terminal");
        assert_eq!(terminal.phase, OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(meerkat::DeliveryFailureReason::RuntimeRejected),
            "{:?}",
            terminal.detail
        );
        let detail = terminal.detail.clone().unwrap_or_default();
        assert!(
            detail.contains("is archived") && detail.contains("unarchive_identity"),
            "the fire's refusal names the archive and its unarchive: {detail}"
        );
        fire.runtime.shutdown().await;
    }

    /// A schedule fire addressed to an identity created at runtime that
    /// awaits its host's preparation (Core seats no member of it until the
    /// host settles it) is answered at the internal door from Core's entry,
    /// retryable: the occurrence stays reclaimable
    /// (`DeliveryRepairDeferred`), and the fire is delivered once Core seats
    /// the identity. Nothing reaches a member now.
    ///
    /// RED before the refusal read Core's entry: the fire ended for good,
    /// "in state Dormant".
    #[tokio::test(flavor = "multi_thread")]
    async fn a_schedule_fire_to_an_identity_created_at_runtime_awaiting_its_preparation_stays_reclaimable()
     {
        let fire = created_identity_fire(
            "schedule-created-preparing",
            meerkat_mob::CreatedIdentityRequest::new(meerkat_mob::CreatedIdentitySpec::new(
                "sched-keeper",
                "general",
            ))
            .with_preparation(meerkat_mob::IdentityPreparationMode::Required),
            false,
        )
        .await;
        match fire
            .host
            .deliver_internal_member_prompt(
                &fire.occurrence,
                &fire.delivery,
                "schedule-created-preparing",
                "sched-keeper",
                &meerkat_core::ContentInput::Text("deliver".to_string()),
            )
            .await
        {
            Some(Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail, .. })) => {
                assert!(
                    detail.contains("sched-keeper") && detail.contains("preparation"),
                    "{detail}"
                );
            }
            Some(Err(other)) => panic!("the fire stays reclaimable, not {other:?}"),
            Some(Ok(dispatch)) => panic!(
                "the fire of an identity awaiting its preparation is deferred, not ended: {:?}",
                dispatch.completion.await.map(|terminal| terminal.detail)
            ),
            None => panic!("the identity's refusal answers the fire, never a member door"),
        }
        fire.runtime.shutdown().await;
    }

    /// A downstream app on 0.7.26 "last link" e2e: an agent-authored one-shot must
    /// DELIVER through the real schedule host — the full rpc_gateway chain
    /// (attach_schedule_tools_with_identity_targets → agent tool dispatch →
    /// planning → claim → delivery). `register_mob_state` toggles whether
    /// the mob-target registry can resolve the authoring session at create
    /// time (the field failure fired on the unresolved path).
    async fn one_shot_delivery_e2e(register_mob_state: bool) -> (String, String) {
        one_shot_delivery_e2e_with_addressability(register_mob_state, true).await
    }

    async fn one_shot_delivery_e2e_with_addressability(
        register_mob_state: bool,
        external_addressable: bool,
    ) -> (String, String) {
        one_shot_delivery_e2e_with_member(register_mob_state, external_addressable, "digest-owner")
            .await
    }

    async fn one_shot_delivery_e2e_with_member(
        register_mob_state: bool,
        external_addressable: bool,
        member_identity: &str,
    ) -> (String, String) {
        use meerkat_core::AgentToolDispatcher;
        use serde_json::value::RawValue;

        let temp_dir = tempfile::tempdir().expect("temp dir");
        let state = temp_dir.path().join("state");
        std::fs::create_dir_all(&state).expect("state dir");
        let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
            meerkat_store::SqliteSessionStore::open(state.join("sessions.db"))
                .expect("session store"),
        );
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(state.join("runtime.sqlite"))
                .expect("runtime store"),
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let factory = meerkat::AgentFactory::new(&state).comms(true);
        let mut inner_builder = FactoryAgentBuilder::new(factory, Config::default());
        inner_builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        inner_builder.default_blob_store = Some(blob_store.clone());
        let jobs: Arc<dyn meerkat::DetachedJobStore> =
            Arc::new(meerkat::MemoryDetachedJobStore::new());
        inner_builder.default_detached_job_store = Some(Arc::clone(&jobs));
        let delivery =
            crate::mob_handle_runtime::MobRuntimeDelivery::new(Arc::clone(&runtime_store), jobs);
        let attached = attach_schedule_tools_with_identity_targets(&inner_builder, &state)
            .expect("schedule tools attach");
        let inner_builder_mob_tools_slot = Arc::clone(&inner_builder.default_mob_tools);
        let adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent(
                Arc::clone(&runtime_store),
                Arc::clone(&blob_store),
            )
            .expect("acquire the schedule delivery fixture runtime machine"),
        );
        let concrete = Arc::new(PersistentSessionService::new(
            inner_builder,
            16,
            session_store,
            runtime_store,
            blob_store,
        ));
        static NEXT_DELIVERY_MOB: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        // Per-call mob id: 0.8.23's fail-closed in-proc registration means
        // concurrently running tests must not share a supervisor route.
        let delivery_mob_id = format!(
            "delivery-e2e-{}",
            NEXT_DELIVERY_MOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{delivery_mob_id}"

[profiles.general]
model = "gpt-5.5"
external_addressable = {external_addressable}

[profiles.general.tools]
comms = true
schedule = true
"#
        ))
        .expect("definition");
        let agent_mob_tools_slot = Arc::clone(&inner_builder_mob_tools_slot);
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            concrete.clone(),
        )
        .with_session_runtime_adapter(adapter.clone())
        .expect("acquire the fixture session runtime owner")
        .with_runtime_delivery(delivery)
        .with_agent_mob_tools(agent_mob_tools_slot)
        .expect("install the schedule delivery fixture's agent mob tools")
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            // `TestClient::default()` DOES synthesize accounting under 0.8.22,
            // but under `Provider::Other` - and every profile here is
            // `gpt-5.5`, whose canonical owner is `Provider::OpenAI`, so the
            // turn would fail closed with
            // `normalized_provider_accounting_identity_mismatch`. See the rule
            // in `tests/support/llm_usage.rs`.
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            ))),
        });
        let runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "delivery-e2e".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            std::time::Duration::from_secs(2),
        )
        .await
        .expect("bootstrap");

        let handle = runtime.mob_handle();
        handle
            .ensure_member(meerkat_mob::SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("general"),
                meerkat_mob::ids::AgentIdentity::from(member_identity),
            ))
            .await
            .expect("ensure schedule author member");
        let owner_session = handle
            .resolve_bridge_session_id_observation(&meerkat_mob::ids::AgentIdentity::from(
                member_identity,
            ))
            .await
            .expect("owner session id");

        // A generated runtime alias is not merely a funny-looking raw member
        // id: give the schedule host the same durable authority the gateway
        // carries in production. This keeps the encoded-roster regression
        // realistic while ensuring an authority-less host remains fail-closed.
        let public_member_alias =
            crate::member_comms_id::runtime_alias_str(member_identity).into_owned();
        let identity_runtime =
            if crate::member_comms_id::is_reserved_generated_alias(&public_member_alias) {
                let identity =
                    crate::identity_first::IdentityRuntime::identity_for_generated_member_alias(
                        &public_member_alias,
                    )
                    .expect("generated alias identity");
                let continuity_store = Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("identity continuity store"),
                );
                let lease_provider = Arc::new(crate::identity_first::LocalLeaseProvider::new());
                let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
                    crate::identity_first::IdentityRuntimeConfig {
                        continuity_store,
                        lease_provider,
                        runtime_instance_id: "delivery-e2e".to_string(),
                        has_runtime_store: true,
                        durability_policy:
                            crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                        bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                            handle.clone(),
                        ))),
                        default_timeout: None,
                    },
                ));
                identity_runtime
                    .register(crate::identity_first::DurableAgentSpec {
                        identity,
                        profile: meerkat_mob::ProfileName::from("general"),
                        addressability: crate::identity_first::AgentAddressability::Addressable,
                        display_name: None,
                        labels: std::collections::BTreeMap::new(),
                        context: None,
                        additional_instructions: Vec::new(),
                        initial_message: None,
                        runtime_mode_override: None,
                        backend: None,
                        binding: None,
                        placement: None,
                    })
                    .await
                    .expect("the identity registers");
                Some(identity_runtime)
            } else {
                None
            };

        let mob_state = runtime.mob_runtime().agent_mob_mcp_state();
        assert!(
            mob_state.is_some(),
            "with_agent_mob_tools must install the mob authority"
        );
        if register_mob_state {
            attached
                .mob_target_registry
                .set_mob_state(mob_state.clone());
        }

        // Author AS THE AGENT: through the installed dispatcher chain, bound
        // to the member's session, current-session target, due just-past.
        let mob_dispatcher = MobIdentityScheduleToolDispatcher::new(
            Arc::new(ScheduleToolDispatcher::new(attached.service.clone())),
            attached.mob_target_registry.clone(),
            attached.service.clone(),
        );
        let dispatcher = meerkat_schedule::CurrentSessionScheduleToolDispatcher::new(
            Arc::new(mob_dispatcher),
            owner_session.clone(),
        );
        let due = chrono::Utc::now() + chrono::Duration::seconds(2);
        let create_args = RawValue::from_string(
            serde_json::json!({
                "name": "delivery-e2e-oneshot",
                "trigger": { "type": "once", "due_at_utc": due.to_rfc3339() },
                "target": {
                    "target_kind": "session",
                    "type": "current_session",
                    "action": {
                        "type": "prompt",
                        "prompt": "Fire the e2e one-shot.",
                        "render_metadata": { "class": "external_event", "salience": "important", "source": "delivery-e2e" }
                    }
                }
            })
            .to_string(),
        )
        .expect("create args");
        dispatcher
            .dispatch(meerkat_core::types::ToolCallView {
                id: "create-e2e",
                name: "meerkat_schedule_create",
                args: &create_args,
            })
            .await
            .expect("author one-shot through the agent dispatcher");
        let authored_target = attached
            .service
            .list()
            .await
            .expect("list")
            .first()
            .map(|s| s.target.clone());
        if register_mob_state {
            assert!(
                matches!(
                    &authored_target,
                    Some(TargetBinding::Mob(binding))
                        if matches!(binding.as_ref(), MobTargetBinding::Member { .. })
                ),
                "with the mob authority registered, agent-authored current-session \
                 schedules must rewrite to mob-member targets: {authored_target:?}"
            );
        }

        // Ensure mob state is registered for DELIVERY either way (rpc_gateway
        // always sets it before spawning the host).
        attached
            .mob_target_registry
            .set_mob_state(mob_state.clone());
        // A workgraph service on the host exercises upstream arg-8
        // pass-through on every delivery e2e (overlay injection is inert
        // without attention bindings).
        let _host = spawn_schedule_host_with_identity_runtime(
            concrete,
            adapter,
            attached.service.clone(),
            mob_state,
            handle.clone(),
            identity_runtime,
            None,
            Some(crate::workgraph_wiring::ephemeral_workgraph_service(
                "delivery-e2e",
            )),
            "delivery-e2e",
        )
        .expect("spawn schedule host");

        // Poll receipts until one lands (or timeout) — receipts are keyed by
        // occurrence, so read raw rows from the store file.
        let receipts_path = state.join(SCHEDULE_STORE_FILE);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let row: Option<Vec<u8>> = {
                let conn = rusqlite::Connection::open(&receipts_path).expect("open receipts store");
                conn.query_row(
                    "SELECT receipt_json FROM schedule_receipts ORDER BY rowid DESC LIMIT 1",
                    [],
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .ok()
            };
            if let Some(receipt_bytes) = row {
                let receipt_json = String::from_utf8_lossy(&receipt_bytes).to_string();
                let receipt: serde_json::Value =
                    serde_json::from_str(&receipt_json).unwrap_or_default();
                let stage = receipt["stage"].as_str().unwrap_or_default().to_string();
                // Only a TERMINAL delivery verdict counts — planner
                // bookkeeping (superseded) and in-flight stages
                // (dispatch_started/accepted) keep the poll waiting.
                if matches!(
                    stage.as_str(),
                    "completed" | "delivery_failed" | "misfired" | "skipped"
                ) {
                    runtime.shutdown().await;
                    return (stage, receipt_json);
                }
            }
            if std::time::Instant::now() >= deadline {
                let conn = rusqlite::Connection::open(&receipts_path).expect("open store for dump");
                let mut stmt = conn
                    .prepare(
                        "SELECT phase, due_at_ms, lease_expires_at_ms FROM schedule_occurrences",
                    )
                    .expect("prep");
                let rows: Vec<(String, i64, Option<i64>)> = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .expect("q")
                    .filter_map(Result::ok)
                    .collect();
                panic!("no delivery receipt within 20s; occurrences: {rows:?}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }

    /// Registry-resolved authoring (rpc_gateway steady state): the one-shot
    /// rewrites to a mob-member target at authoring and DELIVERS.
    #[tokio::test(flavor = "multi_thread")]
    async fn agent_authored_one_shot_delivers_to_mob_member() {
        let (stage, detail) = one_shot_delivery_e2e(true).await;
        assert_eq!(
            stage, "completed",
            "one-shot must deliver to the member: {detail}"
        );
    }

    /// Downstream app field case: domain agents are internal_only by design (only
    /// person identities are externally addressable). A schedule firing back
    /// into ITS OWN AUTHOR's session is internal addressing — the external
    /// addressability posture must not block self-delivery.
    #[tokio::test(flavor = "multi_thread")]
    async fn agent_authored_one_shot_delivers_to_internal_only_author() {
        let (stage, detail) = one_shot_delivery_e2e_with_addressability(true, false).await;
        assert_eq!(
            stage, "completed",
            "self-delivery to an internal_only author must succeed: {detail}"
        );
    }

    /// A downstream app on 0.7.28 field case: identity-first bridge members' ROSTER ids
    /// are comms-ENCODED (`mk--domain_cops` for the durable identity
    /// `domain:ops` - bridge.rs member_id_for_spawn_spec), and the
    /// authoring rewrite stores that roster id in the binding. The internal
    /// lane must resolve it WITHOUT re-encoding (the codec re-encodes
    /// marker-prefixed input by design); before the canonicalization fix the
    /// lookup missed and delivery fell through to the external door:
    /// "mob member is not externally addressable: mk--rt_cdomain_cops_c0".
    #[tokio::test(flavor = "multi_thread")]
    async fn agent_authored_one_shot_delivers_to_internal_only_identity_bridge_member() {
        let roster_id = crate::member_comms_id::mob_member_id_str("domain:ops").into_owned();
        assert!(
            roster_id.starts_with("mk--"),
            "repro precondition: the roster id must be marker-encoded"
        );
        let (stage, detail) = one_shot_delivery_e2e_with_member(true, false, &roster_id).await;
        assert_eq!(
            stage, "completed",
            "self-delivery to an internal_only identity-bridge member (roster-space \
             binding id) must take the internal lane: {detail}"
        );
    }

    /// Unresolved-at-authoring shape (the downstream app's 0.7.26 field path): the
    /// target stays a resumable session, and DELIVERY-TIME recovery resolves
    /// the mob-member identity through the (now installed) mob authority.
    /// Before the with_agent_mob_tools fix this failed with
    /// "scheduled identity targets are not supported by this session host".
    #[tokio::test(flavor = "multi_thread")]
    async fn agent_authored_one_shot_delivers_via_identity_recovery() {
        let (stage, detail) = one_shot_delivery_e2e(false).await;
        assert_eq!(
            stage, "completed",
            "delivery-time identity recovery must deliver: {detail}"
        );
    }

    /// Ask-22 upgrade-carry guard: a just-past ONE-SHOT must converge —
    /// bounded occurrences over repeated refill+claim rounds.
    ///
    /// Root cause (found by Luka, fix targeted at meerkat 0.7.20):
    /// sub-millisecond precision loss in the planning-cursor round-trip —
    /// the cursor is machine-owned at ms precision (truncate_ms(due)) while
    /// `next_due_after(Once, cursor)` compares at ns precision, so
    /// `due > cursor` stays true forever and the planner re-yields the same
    /// due each tick (one spawn per tick ≈ the field's ~1/sec, unbounded).
    /// Reproduces with PURE meerkat service APIs (refill_horizon +
    /// claim_due_occurrences) — no meta code in the loop; the claim
    /// watchdog is read-only and ticks at 60s, exonerated twice over.
    /// Fixed in meerkat 0.7.20: trigger yields/compares ms-truncated dues,
    /// and the ScheduleLifecycleMachine owns a planning-monotonicity
    /// invariant so future representation bugs converge as refill faults.
    #[tokio::test]
    async fn one_shot_misfire_must_not_regenerate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store_path = dir.path().join(SCHEDULE_STORE_FILE);
        let store = SqliteScheduleStore::open(&store_path).expect("open store");
        let service = ScheduleService::new(Arc::new(store));
        // One-shot due WELL past (beyond any catch-up window → misfires).
        let created = service
            .create(CreateScheduleRequest {
                name: Some("oneshot-runaway-probe".to_string()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(30),
                },
                target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                    runnable: HostRunnableName::parse("runaway.probe").expect("name"),
                    params: None,
                }),
                misfire_policy: meerkat::MisfirePolicy::default(),
                overlap_policy: meerkat::OverlapPolicy::default(),
                missing_target_policy: meerkat::MissingTargetPolicy::default(),
                labels: std::collections::BTreeMap::new(),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await
            .expect("create one-shot");

        let count_occurrences = |path: std::path::PathBuf| -> i64 {
            let conn = rusqlite::Connection::open(path).expect("open");
            conn.query_row("SELECT COUNT(*) FROM schedule_occurrences", [], |r| {
                r.get(0)
            })
            .expect("count")
        };

        // DEBUG: dump schedule + occurrence bookkeeping after create.
        {
            let conn = rusqlite::Connection::open(&store_path).expect("open");
            let (rev, cursor): (i64, Option<i64>) = conn
                .query_row(
                    "SELECT revision, planning_cursor_at_ms FROM schedule_schedules LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .expect("schedule row");
            eprintln!("after create: schedule revision={rev} planning_cursor_ms={cursor:?}");
            let mut stmt = conn
                .prepare(
                    "SELECT occurrence_ordinal, schedule_revision, phase FROM schedule_occurrences",
                )
                .expect("prep");
            let rows: Vec<(i64, i64, String)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .expect("q")
                .filter_map(Result::ok)
                .collect();
            eprintln!("occurrences after create: {rows:?}");
        }
        // Simulate driver ticks: refill + claim, several rounds.
        // 0.8.22: claiming is fenced behind a store-issued executor lease, so
        // the simulated driver holds ONE executor incarnation across all ticks
        // (a real driver does the same); 5 minutes covers six fast rounds, so
        // no renewal is needed.
        let schedule_store = service.store();
        let executor_owner = "runaway-probe-executor";
        let executor_lease =
            acquire_test_executor_lease(schedule_store.as_ref(), executor_owner).await;
        for round in 0..6 {
            let _ = service.refill_horizon(&created.schedule_id).await;
            let _ = schedule_store
                .claim_due_occurrences(
                    &executor_lease,
                    meerkat::ClaimDueRequest {
                        owner_id: "runaway-probe".to_string(),
                        limit: 8,
                        lease_duration: chrono::Duration::seconds(60),
                    },
                )
                .await;
            {
                let conn = rusqlite::Connection::open(&store_path).expect("open");
                let (rev, cursor): (i64, Option<i64>) = conn
                    .query_row(
                        "SELECT revision, planning_cursor_at_ms FROM schedule_schedules LIMIT 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .expect("schedule row");
                eprintln!(
                    "round {round}: occurrences = {} schedule_rev={rev} cursor_ms={cursor:?}",
                    count_occurrences(store_path.clone())
                );
            }
        }
        // The per-round claim is deliberately `let _ =` (a benign claim error
        // must not fail this planner-convergence guard). Under 0.8.22 that
        // swallow also hides `ExecutorLeaseStale`, so the simulated driver
        // could silently degrade to "refill only" and still go green. Observe
        // the store's firing authority to prove every round claimed under a
        // live lease. Test 1 needs no such guard: its claim is `.expect`-
        // checked, so a stale lease already fails it loudly.
        let observation = schedule_store
            .observe_executor_lease()
            .await
            .expect("observe schedule executor lease");
        // Release before asserting so a failing assertion cannot leave the
        // realm's firing authority held for the rest of the lease window.
        schedule_store
            .release_executor_lease(executor_lease)
            .await
            .expect("release schedule executor lease");
        let active = observation
            .active
            .expect("the simulated driver's executor lease must still be live after six rounds");
        assert_eq!(
            active.owner_id.as_str(),
            executor_owner,
            "every round's claim must have run under this test's own firing authority"
        );
        let total = count_occurrences(store_path.clone());
        assert!(
            total <= 1,
            "a one-shot must never regenerate after misfire; got {total} occurrences"
        );
    }

    fn watchdog_time(value: &str) -> chrono::DateTime<chrono::Utc> {
        value.parse().expect("fixed watchdog fixture time")
    }

    fn watchdog_calendar(hours: Vec<u32>, minute: u32) -> TriggerSpec {
        use meerkat_schedule::{CalendarFieldSpec, CalendarTriggerSpec};
        TriggerSpec::Calendar(CalendarTriggerSpec {
            timezone: "UTC".to_string(),
            minute: CalendarFieldSpec::Values(vec![minute]),
            hour: CalendarFieldSpec::Values(hours),
            day_of_month: CalendarFieldSpec::Any,
            month: CalendarFieldSpec::Any,
            day_of_week: CalendarFieldSpec::Any,
            year: None,
        })
    }

    /// Persist only owner-issued schedule/occurrence writes. Delaying the
    /// planned occurrence writes until after a parent transition stages
    /// historical leftover Pending rows, not scheduling execution policy.
    async fn seed_watchdog_parent(
        store: &dyn ScheduleStore,
        trigger: TriggerSpec,
        revision: u64,
        phase: SchedulePhase,
        at_utc: chrono::DateTime<chrono::Utc>,
        dues: &[chrono::DateTime<chrono::Utc>],
    ) -> Schedule {
        use meerkat_schedule::{OccurrenceOrdinal, ScheduleLifecycleInput};
        let write = Schedule::apply(
            None,
            ScheduleLifecycleInput::Create(CreateScheduleRequest {
                name: Some("watchdog-parent-fixture".to_string()),
                description: None,
                trigger,
                target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                    runnable: HostRunnableName::parse("watchdog.fixture").expect("runnable"),
                    params: None,
                }),
                misfire_policy: meerkat::MisfirePolicy::default(),
                overlap_policy: meerkat::OverlapPolicy::default(),
                missing_target_policy: meerkat::MissingTargetPolicy::default(),
                labels: BTreeMap::new(),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            }),
        )
        .expect("owner-issued schedule")
        .into_authorized_write();
        let mut schedule = store
            .commit_schedule_write(write)
            .await
            .expect("persist schedule")
            .into_parts()
            .1;
        while schedule.revision.0 < revision {
            let request = UpdateScheduleRequest {
                misfire_policy: Some(meerkat::MisfirePolicy::CatchUpWithin {
                    window_seconds: 86400 + schedule.revision.0,
                }),
                ..UpdateScheduleRequest::default()
            };
            let write = Schedule::apply(
                Some(schedule),
                ScheduleLifecycleInput::Update { request, at_utc },
            )
            .expect("owner-issued revision")
            .into_authorized_write();
            schedule = store
                .commit_schedule_mutation(write, Vec::new())
                .await
                .expect("persist revision")
                .into_parts()
                .0
                .into_parts()
                .1;
        }
        let pending: Vec<_> = dues
            .iter()
            .enumerate()
            .map(|(ordinal, due)| {
                Occurrence::planned_write_from_schedule(
                    &schedule,
                    OccurrenceOrdinal(ordinal as u64),
                    *due,
                )
                .expect("owner-issued pending occurrence")
            })
            .collect();
        let transition = match phase {
            SchedulePhase::Active => None,
            SchedulePhase::Paused => Some(ScheduleLifecycleInput::Pause { at_utc }),
            SchedulePhase::Deleted => Some(ScheduleLifecycleInput::Delete { at_utc }),
        };
        if let Some(transition) = transition {
            schedule = store
                .commit_schedule_mutation(
                    Schedule::apply(Some(schedule), transition)
                        .expect("owner-issued parent phase")
                        .into_authorized_write(),
                    Vec::new(),
                )
                .await
                .expect("persist parent phase")
                .into_parts()
                .0
                .into_parts()
                .1;
        }
        store
            .commit_occurrence_writes(pending)
            .await
            .expect("persist historical pending rows");
        assert_eq!(schedule.phase, phase);
        schedule
    }

    #[derive(Clone, Default)]
    struct WatchdogLogCapture(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for WatchdogLogCapture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log capture").extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for WatchdogLogCapture {
        type Writer = Self;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    async fn capture_watchdog_probe_at(
        service: &ScheduleService,
        path: &Path,
        now: chrono::DateTime<chrono::Utc>,
    ) -> (ScheduleFiringProbe, String) {
        use tracing::instrument::WithSubscriber;
        let capture = WatchdogLogCapture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .without_time()
            .finish();
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let probe = async {
            let config = ScheduleClaimWatchdogConfig::default();
            let probe =
                probe_schedule_firing_pipeline_at(service, path, config.overdue_threshold, now)
                    .await;
            probe.log_at_boot(config);
            ScheduleClaimWatchdogState::default().observe(probe.clone(), config);
            probe
        }
        .with_subscriber(subscriber)
        .await;
        let log =
            String::from_utf8(capture.0.lock().expect("log capture").clone()).expect("UTF-8 logs");
        (probe, log)
    }

    #[tokio::test]
    async fn schedule_claim_watchdog_nine_paused_rows_are_not_a_stall() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(SCHEDULE_STORE_FILE);
        let store = Arc::new(SqliteScheduleStore::open(&path).expect("store"));
        let now = watchdog_time("2026-09-04T20:00:00Z");
        let paused_at = watchdog_time("2026-08-30T22:06:00Z");
        let a = seed_watchdog_parent(
            store.as_ref(),
            watchdog_calendar(vec![6, 18], 45),
            4,
            SchedulePhase::Paused,
            paused_at,
            &[
                watchdog_time("2026-08-31T06:45:00Z"),
                watchdog_time("2026-08-31T18:45:00Z"),
            ],
        )
        .await;
        let b = seed_watchdog_parent(
            store.as_ref(),
            watchdog_calendar(vec![4], 0),
            5,
            SchedulePhase::Paused,
            paused_at,
            &[watchdog_time("2026-09-01T04:00:00Z")],
        )
        .await;
        let c = seed_watchdog_parent(
            store.as_ref(),
            TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: watchdog_time("2026-08-20T06:00:00Z"),
                every_seconds: 43200,
                end_at_utc: Some(watchdog_time("2026-09-03T18:00:00Z")),
            }),
            2,
            SchedulePhase::Paused,
            watchdog_time("2026-09-01T05:21:00Z"),
            &[
                watchdog_time("2026-09-01T06:00:00Z"),
                watchdog_time("2026-09-01T18:00:00Z"),
                watchdog_time("2026-09-02T06:00:00Z"),
                watchdog_time("2026-09-02T18:00:00Z"),
                watchdog_time("2026-09-03T06:00:00Z"),
                watchdog_time("2026-09-03T18:00:00Z"),
            ],
        )
        .await;
        assert_eq!((a.revision.0, b.revision.0, c.revision.0), (4, 5, 2));
        assert_eq!(a.config.updated_at_utc, paused_at);
        assert_eq!(b.config.updated_at_utc, paused_at);
        assert_eq!(
            c.config.updated_at_utc,
            watchdog_time("2026-09-01T05:21:00Z")
        );
        let service = ScheduleService::new(store.clone());
        let before = store
            .list_occurrences(OccurrenceFilter::default())
            .await
            .expect("rows before probe");
        assert_eq!(before.len(), 9);
        assert!(before.iter().all(|row| {
            row.phase == OccurrencePhase::Pending
                && row.lease_expires_at_utc.is_none()
                && row.due_at_utc < now - chrono::Duration::seconds(120)
        }));
        let parents_before = service.list().await.expect("parents before probe");

        let (probe, log) = capture_watchdog_probe_at(&service, &path, now).await;
        assert_eq!(probe, ScheduleFiringProbe::Healthy);
        assert!(
            log.contains("active=0 paused=9 deleted=0 unresolved=0"),
            "{log}"
        );
        assert!(!log.contains("WARN") && !log.contains("ERROR"), "{log}");
        assert_eq!(
            store
                .list_occurrences(OccurrenceFilter::default())
                .await
                .expect("rows after probe"),
            before
        );
        assert_eq!(
            service.list().await.expect("parents after probe"),
            parents_before
        );
    }

    #[tokio::test]
    async fn schedule_claim_watchdog_deleted_leftover_is_not_missing_or_stalled() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(SCHEDULE_STORE_FILE);
        let store = Arc::new(SqliteScheduleStore::open(&path).expect("store"));
        let now = watchdog_time("2026-09-04T20:00:00Z");
        let due = now - chrono::Duration::hours(1);
        seed_watchdog_parent(
            store.as_ref(),
            TriggerSpec::Once { due_at_utc: due },
            1,
            SchedulePhase::Deleted,
            now,
            &[due],
        )
        .await;
        let service = ScheduleService::new(store.clone());
        assert!(
            service
                .list()
                .await
                .expect("ordinary list hides deleted")
                .is_empty()
        );
        let before = store
            .list_occurrences(OccurrenceFilter::default())
            .await
            .expect("rows");
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].phase, OccurrencePhase::Pending);
        let (probe, log) = capture_watchdog_probe_at(&service, &path, now).await;
        assert_eq!(probe, ScheduleFiringProbe::Healthy);
        assert!(
            log.contains("active=0 paused=0 deleted=1 unresolved=0"),
            "{log}"
        );
        assert!(!log.contains("WARN") && !log.contains("ERROR"), "{log}");
        assert_eq!(
            store
                .list_occurrences(OccurrenceFilter::default())
                .await
                .expect("rows"),
            before
        );
    }

    #[tokio::test]
    async fn schedule_claim_watchdog_mixed_parents_count_and_oldest_only_active() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(SCHEDULE_STORE_FILE);
        let store = Arc::new(SqliteScheduleStore::open(&path).expect("store"));
        let now = watchdog_time("2026-09-04T20:00:00Z");
        for phase in [SchedulePhase::Paused, SchedulePhase::Deleted] {
            let due = now - chrono::Duration::days(2);
            seed_watchdog_parent(
                store.as_ref(),
                TriggerSpec::Once { due_at_utc: due },
                1,
                phase,
                now,
                &[due],
            )
            .await;
        }
        let oldest_active = now - chrono::Duration::hours(1);
        seed_watchdog_parent(
            store.as_ref(),
            TriggerSpec::Once {
                due_at_utc: oldest_active,
            },
            1,
            SchedulePhase::Active,
            now,
            &[
                now - chrono::Duration::minutes(5),
                oldest_active,
                now - chrono::Duration::seconds(120),
                now + chrono::Duration::hours(1),
            ],
        )
        .await;
        let service = ScheduleService::new(store.clone());
        // Both the held and vacant observations must leave attribution unchanged.
        let lease = acquire_test_executor_lease(store.as_ref(), "watchdog-active-control").await;
        let (probe, log) = capture_watchdog_probe_at(&service, &path, now).await;
        store
            .release_executor_lease(lease)
            .await
            .expect("release test lease");
        let ScheduleFiringProbe::Stalled { report } = probe else {
            panic!("active overdue work must stall");
        };
        assert!(
            report.starts_with("2 active-parent pending occurrence(s)"),
            "{report}"
        );
        assert!(
            report.contains(&format!("oldest due {}", oldest_active.to_rfc3339())),
            "{report}"
        );
        assert!(
            report.contains("active=2, paused=1, deleted=1, unresolved=0"),
            "{report}"
        );
        assert!(report.contains("firing authority IS held"), "{report}");
        assert!(
            log.lines()
                .any(|line| line.contains("WARN") && line.contains("not delivering at boot")),
            "{log}"
        );
        assert!(
            log.lines()
                .any(|line| line.contains("ERROR") && line.contains("pipeline is stalled")),
            "{log}"
        );
        let (vacant_probe, _) = capture_watchdog_probe_at(&service, &path, now).await;
        assert!(
            matches!(vacant_probe, ScheduleFiringProbe::Stalled { report }
            if report.contains("firing authority is vacant")
                && report.starts_with("2 active-parent pending occurrence(s)"))
        );
    }

    #[tokio::test]
    async fn schedule_claim_watchdog_missing_parent_is_unresolved_even_without_active_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(SCHEDULE_STORE_FILE);
        let store = Arc::new(SqliteScheduleStore::open(&path).expect("store"));
        let now = watchdog_time("2026-09-04T20:00:00Z");
        let due = now - chrono::Duration::hours(2);
        let parent = seed_watchdog_parent(
            store.as_ref(),
            TriggerSpec::Once { due_at_utc: due },
            1,
            SchedulePhase::Active,
            now,
            &[due],
        )
        .await;
        // Simulate corrupt/orphaned evidence that normal foreign-key-enforced
        // writes cannot create. Disable constraints only on this fault injector.
        {
            let conn = rusqlite::Connection::open(&path).expect("fault connection");
            conn.pragma_update(None, "foreign_keys", false)
                .expect("allow orphan fixture");
            assert_eq!(
                conn.execute(
                    "DELETE FROM schedule_schedules WHERE schedule_id = ?1",
                    [parent.schedule_id.to_string()],
                )
                .expect("remove parent"),
                1
            );
        }
        let service = ScheduleService::new(store.clone());
        let (probe, log) = capture_watchdog_probe_at(&service, &path, now).await;
        let ScheduleFiringProbe::Incomplete { report } = probe else {
            panic!("absent parent cannot prove health or a stall");
        };
        assert!(
            report.contains("active=0, paused=0, deleted=0, unresolved=1"),
            "{report}"
        );
        assert!(report.contains(&parent.schedule_id.to_string()), "{report}");
        assert!(!report.contains("firing authority"), "{report}");
        assert!(
            log.contains("ERROR") && log.contains("observation incomplete at boot"),
            "{log}"
        );
        assert!(
            !log.contains("WARN")
                && !log.contains("pipeline is stalled")
                && !log.contains("healthy at boot"),
            "{log}"
        );

        let active_due = now - chrono::Duration::minutes(10);
        seed_watchdog_parent(
            store.as_ref(),
            TriggerSpec::Once {
                due_at_utc: active_due,
            },
            1,
            SchedulePhase::Active,
            now,
            &[active_due],
        )
        .await;
        let (mixed, _) = capture_watchdog_probe_at(&service, &path, now).await;
        let ScheduleFiringProbe::Stalled { report } = mixed else {
            panic!("unresolved evidence must not hide known active overdue work");
        };
        assert!(
            report.contains("active=1, paused=0, deleted=0, unresolved=1"),
            "{report}"
        );
        assert!(
            report.contains(&format!("oldest due {}", active_due.to_rfc3339())),
            "{report}"
        );
        assert!(report.contains(&parent.schedule_id.to_string()), "{report}");
    }

    #[tokio::test]
    async fn schedule_claim_watchdog_poison_remains_incomplete_with_no_active_rows() {
        for (phase, corrupt_parent) in [
            (SchedulePhase::Paused, true),
            (SchedulePhase::Deleted, true),
            (SchedulePhase::Paused, false),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join(SCHEDULE_STORE_FILE);
            let store = Arc::new(SqliteScheduleStore::open(&path).expect("store"));
            let now = watchdog_time("2026-09-04T20:00:00Z");
            let due = now - chrono::Duration::hours(1);
            seed_watchdog_parent(
                store.as_ref(),
                TriggerSpec::Once { due_at_utc: due },
                1,
                phase,
                now,
                &[due],
            )
            .await;
            let (table, column) = if corrupt_parent {
                ("schedule_schedules", "schedule_json")
            } else {
                ("schedule_occurrences", "occurrence_json")
            };
            corrupt_first_row(&path, table, column);
            let service = ScheduleService::new(store);
            let (probe, log) = capture_watchdog_probe_at(&service, &path, now).await;
            let ScheduleFiringProbe::Incomplete { report } = probe else {
                panic!("poison must remain visible with no active rows");
            };
            assert!(
                report.contains(table) && report.contains("attribution unresolved"),
                "{report}"
            );
            assert!(
                log.contains("ERROR") && log.contains("observation incomplete"),
                "{log}"
            );
            assert!(
                !log.contains("WARN")
                    && !log.contains("pipeline is stalled")
                    && !log.contains("healthy at boot"),
                "{log}"
            );
        }
    }

    #[tokio::test]
    async fn schedule_claim_watchdog_unreadable_parent_list_is_not_healthy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(SCHEDULE_STORE_FILE);
        let store = Arc::new(SqliteScheduleStore::open(&path).expect("store"));
        // A query failure is not a successful empty parent list.
        rusqlite::Connection::open(&path)
            .expect("fault connection")
            .execute("DROP TABLE schedule_schedules", [])
            .expect("make schedule listing unreadable");
        let (probe, log) = capture_watchdog_probe_at(
            &ScheduleService::new(store),
            &path,
            watchdog_time("2026-09-04T20:00:00Z"),
        )
        .await;
        let ScheduleFiringProbe::Incomplete { report } = probe else {
            panic!("unreadable parents cannot prove health");
        };
        assert!(report.contains("schedule list is failing"), "{report}");
        assert!(report.contains("no such table"), "{report}");
        assert!(report.contains("attribution unresolved"), "{report}");
        assert!(log.contains("observation incomplete at boot"), "{log}");
        assert!(!log.contains("healthy at boot"), "{log}");
    }

    #[tokio::test]
    async fn schedule_claim_watchdog_unreadable_clock_is_incomplete() {
        let service = ScheduleService::new(Arc::new(meerkat_schedule::DisabledScheduleStore));
        let probe = probe_schedule_firing_pipeline(
            &service,
            Path::new("unused-diagnostic-path"),
            Duration::from_mins(2),
        )
        .await;
        assert!(matches!(probe, ScheduleFiringProbe::Incomplete { report }
            if report.contains("schedule store clock read failed")));
    }

    #[test]
    fn schedule_claim_watchdog_dedup_heartbeat_and_incomplete_recovery() {
        let capture = WatchdogLogCapture::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(capture.clone())
            .with_ansi(false)
            .without_time()
            .finish();
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        tracing::subscriber::with_default(subscriber, || {
            let config = ScheduleClaimWatchdogConfig::default();
            let mut state = ScheduleClaimWatchdogState::default();
            let stalled = ScheduleFiringProbe::Stalled {
                report: "active overdue control".to_string(),
            };
            for _ in 0..10 {
                state.observe(stalled.clone(), config);
            }
            let incomplete = ScheduleFiringProbe::Incomplete {
                report: "parent evidence unavailable".to_string(),
            };
            state.observe(incomplete.clone(), config);
            state.observe(incomplete, config);
            state.observe(ScheduleFiringProbe::Healthy, config);
        });
        let log =
            String::from_utf8(capture.0.lock().expect("log capture").clone()).expect("UTF-8 logs");
        assert_eq!(log.matches("pipeline is stalled").count(), 1, "{log}");
        assert_eq!(log.matches("pipeline is still stalled").count(), 1, "{log}");
        assert_eq!(
            log.matches("pipeline observation incomplete").count(),
            1,
            "{log}"
        );
        assert_eq!(
            log.matches("pipeline observation recovered").count(),
            1,
            "{log}"
        );
        assert!(!log.contains("pipeline recovered"), "{log}");
    }

    /// Healthy pipeline: future work only, nothing overdue → the watchdog has
    /// nothing to say.
    #[tokio::test]
    async fn schedule_claim_watchdog_probe_is_healthy_on_future_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let start = chrono::Utc::now() + chrono::Duration::hours(1);
        let (service, store_path) = seed_sqlite_schedule(dir.path(), start).await;

        let probe =
            probe_schedule_firing_pipeline(&service, &store_path, Duration::from_secs(0)).await;
        assert_eq!(probe, ScheduleFiringProbe::Healthy);
    }

    /// Downstream app Observation A: due occurrences sit pending with no lease and
    /// the driver says nothing. The probe must call that out loudly.
    ///
    /// 0.8.22: the WHY half of that report is no longer inferred. This store
    /// has no firing host, so nothing ever acquires the store-issued executor
    /// lease and the probe's direct `observe_executor_lease` read is
    /// deterministically vacant. Pinned here because the vacancy clause is the
    /// difference between "nothing is draining this store" and "a live host
    /// cannot claim" - two diagnoses the old single sentence conflated.
    #[tokio::test]
    async fn schedule_claim_watchdog_probe_flags_overdue_unclaimed_occurrences() {
        let dir = tempfile::tempdir().expect("tempdir");
        let start = chrono::Utc::now() + chrono::Duration::hours(1);
        let (service, store_path) = seed_sqlite_schedule(dir.path(), start).await;

        // Age the first planned occurrence 10 minutes into the past.
        let overdue = chrono::Utc::now() - chrono::Duration::minutes(10);
        age_first_occurrence(&store_path, overdue);

        // The store's own answer, read directly rather than inferred.
        assert_eq!(
            observe_schedule_firing_authority(&service).await,
            ScheduleFiringAuthority::Vacant,
            "a store with no firing host must report vacant firing authority"
        );

        let probe =
            probe_schedule_firing_pipeline(&service, &store_path, Duration::from_mins(1)).await;
        let ScheduleFiringProbe::Stalled { report } = probe else {
            panic!("an overdue unclaimed occurrence must probe as Stalled");
        };
        assert!(
            report.contains("never claimed"),
            "report must state the claim stall: {report}"
        );
        assert!(
            report.contains("firing authority is vacant"),
            "report must name the store's own firing-authority verdict, not infer one: {report}"
        );
    }

    /// Downstream app Observation B: one poisoned schedule row (e.g. a Deleted
    /// tombstone the recovery invariant rejects) fails the whole
    /// all-or-nothing list. The 0.8.11 driver skips it per-row, but that
    /// schedule never fires and list-backed surfaces are blind. The probe
    /// must surface the list failure and name the poisoned row.
    #[tokio::test]
    async fn schedule_claim_watchdog_probe_names_poisoned_schedule_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        let start = chrono::Utc::now() + chrono::Duration::hours(1);
        let (service, store_path) = seed_sqlite_schedule(dir.path(), start).await;
        corrupt_first_row(&store_path, "schedule_schedules", "schedule_json");

        let probe =
            probe_schedule_firing_pipeline(&service, &store_path, Duration::from_mins(1)).await;
        let ScheduleFiringProbe::Incomplete { report } = probe else {
            panic!("a poisoned schedule row must probe as Incomplete");
        };
        assert!(
            report.contains("schedule list is failing"),
            "report must name the failing surface: {report}"
        );
        assert!(
            report.contains("schedule_schedules.schedule_id="),
            "report must name the poisoned row: {report}"
        );
    }

    /// A poisoned DUE occurrence row no longer starves its neighbors — the
    /// meerkat 0.8.11 claim scan skips it as a typed per-row fault
    /// (`schedule_claim_tolerates_poisoned_neighbor_row` proves that) — but
    /// the row ITSELF can never be claimed and will never fire. The probe's
    /// own read of the overdue window still fails wholesale on it, and the
    /// report must surface that failure and name the row.
    ///
    /// The row must be inside the probe's overdue window: the store's SQL
    /// prefilter (indexed `phase` + `due_at_ms`) never deserializes future
    /// rows, so a poisoned future occurrence is invisible until it comes due.
    #[tokio::test]
    async fn schedule_claim_watchdog_probe_names_poisoned_occurrence_row() {
        let dir = tempfile::tempdir().expect("tempdir");
        let start = chrono::Utc::now() + chrono::Duration::hours(1);
        let (service, store_path) = seed_sqlite_schedule(dir.path(), start).await;
        let overdue = chrono::Utc::now() - chrono::Duration::minutes(10);
        age_first_occurrence(&store_path, overdue);
        corrupt_first_row(&store_path, "schedule_occurrences", "occurrence_json");

        let probe =
            probe_schedule_firing_pipeline(&service, &store_path, Duration::from_mins(1)).await;
        let ScheduleFiringProbe::Incomplete { report } = probe else {
            panic!("a poisoned occurrence row must probe as Incomplete");
        };
        assert!(
            report.contains("occurrence scan is failing"),
            "report must name the failing surface: {report}"
        );
        assert!(
            report.contains("schedule_occurrences.occurrence_id="),
            "report must name the poisoned row: {report}"
        );
    }

    #[tokio::test]
    async fn ensure_steward_dream_schedule_is_idempotent_and_updates_cadence() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let now: chrono::DateTime<chrono::Utc> = "2026-07-01T00:00:00Z".parse().expect("fixed now");

        // First call creates exactly one host-runnable schedule.
        ensure_steward_dream_schedule(&service, Duration::from_hours(6), now)
            .await
            .expect("create dream schedule");
        let schedules = service.list().await.expect("list");
        assert_eq!(
            dream_target_count(&schedules),
            1,
            "one dream schedule created"
        );
        assert_eq!(dream_interval_seconds(&schedules[0]), 6 * 3600);

        // Re-running with the same cadence is a no-op — no duplicate stacking
        // across boots.
        ensure_steward_dream_schedule(&service, Duration::from_hours(6), now)
            .await
            .expect("idempotent re-ensure");
        let schedules = service.list().await.expect("list");
        assert_eq!(
            dream_target_count(&schedules),
            1,
            "still one dream schedule"
        );

        // A changed cadence updates the existing schedule in place, not a new
        // one.
        ensure_steward_dream_schedule(&service, Duration::from_mins(30), now)
            .await
            .expect("update cadence");
        let schedules = service.list().await.expect("list");
        assert_eq!(
            dream_target_count(&schedules),
            1,
            "cadence change reuses schedule"
        );
        assert_eq!(dream_interval_seconds(&schedules[0]), 30 * 60);
    }

    fn fixed_start() -> chrono::DateTime<chrono::Utc> {
        "2026-07-01T00:00:00Z".parse().expect("fixed now")
    }

    /// Store a schedule naming the steward's runnable every `every_seconds`,
    /// carrying the host's label when `labelled`.
    async fn seed_dream_schedule(
        service: &ScheduleService,
        every_seconds: u64,
        labelled: bool,
    ) -> meerkat::Schedule {
        let labels = if labelled {
            BTreeMap::from([(STEWARD_DREAM_LABEL.to_string(), "1".to_string())])
        } else {
            BTreeMap::new()
        };
        service
            .create(CreateScheduleRequest {
                name: None,
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: fixed_start(),
                    every_seconds,
                    end_at_utc: None,
                }),
                target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                    runnable: HostRunnableName::parse(STEWARD_DREAM_RUNNABLE).expect("name"),
                    params: None,
                }),
                misfire_policy: meerkat::MisfirePolicy::default(),
                overlap_policy: meerkat::OverlapPolicy::default(),
                missing_target_policy: meerkat::MissingTargetPolicy::default(),
                labels,
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await
            .expect("store a schedule naming the steward's runnable")
    }

    /// The stored schedules that name the steward's runnable.
    async fn dream_schedules(service: &ScheduleService) -> Vec<meerkat::Schedule> {
        let schedules = service.list().await.expect("list");
        let named = dream_target_count(&schedules);
        let dreams = schedules
            .into_iter()
            .filter(|schedule| matches!(&schedule.target, TargetBinding::HostRunnable(_)))
            .collect::<Vec<_>>();
        assert_eq!(dreams.len(), named, "these stores hold no other runnable");
        dreams
    }

    fn carries_the_hosts_label(schedule: &meerkat::Schedule) -> bool {
        schedule.config.labels.contains_key(STEWARD_DREAM_LABEL)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn disabled_steward_stops_due_work_across_boots_and_reuses_the_timer() {
        use crate::mob_composition_manifest::CompositionAuthority::{
            Authoritative, NonAuthoritative,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(SCHEDULE_STORE_FILE);
        let open =
            || ScheduleService::new(Arc::new(SqliteScheduleStore::open(&path).expect("open")));
        let now = chrono::Utc::now();
        let service = open();
        ensure_steward_dream_schedule(&service, Duration::from_hours(6), now)
            .await
            .expect("enable");
        let [active]: [Schedule; 1] = dream_schedules(&service)
            .await
            .try_into()
            .expect("one dream");
        drop(service);
        age_first_occurrence(&path, chrono::Utc::now() - chrono::Duration::seconds(5));

        let candidate = ScheduleLaunch::boot(dir.path(), NonAuthoritative, None).await;
        assert_eq!(
            candidate
                .attached
                .service
                .get(&active.schedule_id)
                .await
                .expect("read"),
            active
        );
        candidate.shutdown().await;

        let executor = ScheduleLaunch::boot(dir.path(), Authoritative, None).await;
        assert!(executor.host.is_some());
        let paused = executor
            .attached
            .service
            .get(&active.schedule_id)
            .await
            .expect("retained");
        assert_eq!(paused.phase, SchedulePhase::Paused);
        assert!(paused.paused_for_target());
        executor.shutdown().await;

        let service = open();
        pause_absent_steward(&service, Some(&HostRunnableRegistry::new()))
            .await
            .expect("disable again");
        assert_eq!(dream_schedules(&service).await, [paused]);
        let store = service.store();
        let lease = acquire_test_executor_lease(store.as_ref(), "dream-test").await;
        let claims = store
            .claim_due_occurrences(
                &lease,
                meerkat::ClaimDueRequest {
                    owner_id: "dream-test".to_string(),
                    limit: 8,
                    lease_duration: chrono::Duration::seconds(60),
                },
            )
            .await
            .expect("claim scan");
        store.release_executor_lease(lease).await.expect("release");
        assert!(
            claims.transitions.is_empty(),
            "the due dream must stay paused"
        );
        let occurrences = service
            .list_occurrences(&active.schedule_id)
            .await
            .expect("occurrences");
        assert!(occurrences.iter().any(
            |row| row.due_at_utc <= chrono::Utc::now() && row.phase == OccurrencePhase::Pending
        ));

        ensure_steward_dream_schedule(&service, Duration::from_mins(30), now)
            .await
            .expect("re-enable");
        let mut registered = HostRunnableRegistry::new();
        registered
            .register(
                runnable_name(STEWARD_DREAM_RUNNABLE),
                Arc::new(RecordingRunnable::default()),
            )
            .expect("steward");
        pause_absent_steward(&service, Some(&registered))
            .await
            .expect("registered");
        let [resumed]: [Schedule; 1] = dream_schedules(&service)
            .await
            .try_into()
            .expect("one dream");
        assert_eq!(resumed.schedule_id, active.schedule_id);
        assert_eq!(resumed.phase, SchedulePhase::Active);
        assert!(!resumed.paused_for_target());
        assert_eq!(dream_interval_seconds(&resumed), 1800);
    }

    #[tokio::test]
    async fn disabled_steward_pauses_only_the_reserved_target_including_legacy_and_duplicates() {
        let dir = tempfile::tempdir().expect("tempdir");
        let now = chrono::Utc::now();
        let (service, _) = seed_sqlite_schedule(dir.path(), now + chrono::Duration::hours(1)).await;
        let [other]: [Schedule; 1] = service
            .list()
            .await
            .expect("list")
            .try_into()
            .expect("one other");
        let other = service
            .update(
                &other.schedule_id,
                UpdateScheduleRequest {
                    labels: Some(BTreeMap::from([(
                        STEWARD_DREAM_LABEL.to_string(),
                        "1".to_string(),
                    )])),
                    ..Default::default()
                },
            )
            .await
            .expect("unrelated target with the same label");
        for labelled in [true, true, false] {
            seed_dream_schedule(&service, 3600, labelled).await;
        }
        let mut registry = HostRunnableRegistry::new();
        registry
            .register(
                runnable_name("watchdog.fixture"),
                Arc::new(RecordingRunnable::default()),
            )
            .expect("another runnable");
        pause_absent_steward(&service, Some(&registry))
            .await
            .expect("disable");
        let schedules = service.list().await.expect("list");
        assert_eq!(dream_target_count(&schedules), 3);
        assert!(
            schedules
                .iter()
                .all(|row| row == &other || row.phase == SchedulePhase::Paused)
        );
        ensure_steward_dream_schedule(&service, Duration::from_hours(1), now)
            .await
            .expect("enable");
        let schedules = service.list().await.expect("list");
        assert_eq!(dream_target_count(&schedules), 1);
        assert!(schedules.contains(&other));
    }

    /// The schedule a start creates on a fresh store carries the host's
    /// label.
    #[tokio::test]
    async fn a_start_labels_the_steward_schedule_it_creates() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        ensure_steward_dream_schedule(&service, Duration::from_hours(6), fixed_start())
            .await
            .expect("start");
        let dreams = dream_schedules(&service).await;
        assert_eq!(dreams.len(), 1);
        assert!(
            carries_the_hosts_label(&dreams[0]),
            "the host's steward schedule carries the host's label: {:?}",
            dreams[0].config.labels
        );
    }

    /// A start brings the host's own steward schedule back to work: paused,
    /// it is active again afterwards and runs at the configured interval,
    /// and it is the same schedule. A paused one already at the configured
    /// interval is resumed as well.
    #[tokio::test]
    async fn a_runner_changed_after_listing_cannot_be_retimed_or_resumed_from_that_list() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let hosts = seed_dream_schedule(&service, 6 * 3600, true).await;
        let old = service.pause(&hosts.schedule_id).await.expect("pause");
        let concurrent = service
            .update(
                &hosts.schedule_id,
                UpdateScheduleRequest {
                    labels: Some(BTreeMap::new()),
                    ..UpdateScheduleRequest::default()
                },
            )
            .await
            .expect("no longer the host's");
        let trigger = TriggerSpec::Interval(IntervalTriggerSpec {
            start_at_utc: fixed_start(),
            every_seconds: 900,
            end_at_utc: None,
        });
        for change in [Some(trigger), None] {
            let result = restore_runner_schedule(&service, &old, change).await;
            assert!(matches!(
                result,
                Err(meerkat::ScheduleDomainError::Store(
                    meerkat::ScheduleStoreError::Concurrency(_)
                ))
            ));
            assert_eq!(
                service.get(&hosts.schedule_id).await.expect("read"),
                concurrent
            );
        }
    }

    #[tokio::test]
    async fn a_start_resumes_and_retimes_the_hosts_steward_schedule() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let hosts = seed_dream_schedule(&service, 6 * 3600, true).await;
        service.pause(&hosts.schedule_id).await.expect("pause");

        ensure_steward_dream_schedule(&service, Duration::from_mins(30), fixed_start())
            .await
            .expect("start");
        let dreams = dream_schedules(&service).await;
        assert_eq!(dreams.len(), 1);
        assert_eq!(dreams[0].schedule_id, hosts.schedule_id);
        assert_eq!(dream_interval_seconds(&dreams[0]), 30 * 60);
        assert_eq!(
            dreams[0].phase,
            SchedulePhase::Active,
            "a start resumes the host's steward schedule"
        );

        service.pause(&hosts.schedule_id).await.expect("pause");
        ensure_steward_dream_schedule(&service, Duration::from_mins(30), fixed_start())
            .await
            .expect("start at the same interval");
        let dreams = dream_schedules(&service).await;
        assert_eq!(dreams.len(), 1);
        assert_eq!(dreams[0].schedule_id, hosts.schedule_id);
        assert_eq!(
            dreams[0].phase,
            SchedulePhase::Active,
            "a start resumes the host's steward schedule at an unchanged interval"
        );
    }

    /// One schedule runs the steward: a start keeps the host's own and
    /// removes any other schedule naming the steward's runnable, whichever
    /// of the two was stored first.
    #[tokio::test]
    async fn a_start_keeps_the_hosts_steward_schedule_and_removes_any_other() {
        for hosts_first in [true, false] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            let (hosts, other) = if hosts_first {
                let hosts = seed_dream_schedule(&service, 6 * 3600, true).await;
                (hosts, seed_dream_schedule(&service, 60, false).await)
            } else {
                let other = seed_dream_schedule(&service, 60, false).await;
                (seed_dream_schedule(&service, 6 * 3600, true).await, other)
            };

            ensure_steward_dream_schedule(&service, Duration::from_hours(6), fixed_start())
                .await
                .expect("start");
            let dreams = dream_schedules(&service).await;
            assert_eq!(
                dreams
                    .iter()
                    .map(|schedule| &schedule.schedule_id)
                    .collect::<Vec<_>>(),
                vec![&hosts.schedule_id],
                "hosts_first={hosts_first}: only the host's schedule is left, not {}",
                other.schedule_id
            );
            assert_eq!(dream_interval_seconds(&dreams[0]), 6 * 3600);
        }
    }

    /// A store whose schedules of the steward's runnable all lack the
    /// host's label ends with one new schedule of the host's: labelled,
    /// active, at the configured interval, first due one interval after the
    /// start, and none of the earlier ones, whatever their state.
    #[tokio::test]
    async fn a_start_replaces_unlabelled_steward_schedules_with_the_hosts_own() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let earlier = [
            seed_dream_schedule(&service, 60, false).await,
            seed_dream_schedule(&service, 6 * 3600, false).await,
        ];
        service
            .pause(&earlier[1].schedule_id)
            .await
            .expect("pause one of the earlier schedules");

        ensure_steward_dream_schedule(&service, Duration::from_hours(6), fixed_start())
            .await
            .expect("start");
        let dreams = dream_schedules(&service).await;
        assert_eq!(dreams.len(), 1, "one schedule runs the steward");
        assert!(
            earlier
                .iter()
                .all(|schedule| schedule.schedule_id != dreams[0].schedule_id),
            "no earlier schedule is taken over"
        );
        assert!(carries_the_hosts_label(&dreams[0]));
        assert_eq!(dreams[0].phase, SchedulePhase::Active);
        match &dreams[0].trigger {
            TriggerSpec::Interval(spec) => {
                assert_eq!(spec.every_seconds, 6 * 3600);
                assert_eq!(
                    spec.start_at_utc,
                    fixed_start() + chrono::Duration::hours(6),
                    "the first run is one interval after the start"
                );
            }
            other => panic!("expected interval trigger, got {other:?}"),
        }
    }

    /// Two schedules carrying the host's label end as one, active and at
    /// the configured interval.
    #[tokio::test]
    async fn a_start_keeps_one_of_two_labelled_steward_schedules() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let labelled = [
            seed_dream_schedule(&service, 60, true).await,
            seed_dream_schedule(&service, 120, true).await,
        ];
        service
            .pause(&labelled[0].schedule_id)
            .await
            .expect("pause the first");

        ensure_steward_dream_schedule(&service, Duration::from_hours(6), fixed_start())
            .await
            .expect("start");
        let dreams = dream_schedules(&service).await;
        assert_eq!(dreams.len(), 1, "one schedule runs the steward");
        assert_eq!(
            dreams[0].schedule_id, labelled[0].schedule_id,
            "the one stored first is kept"
        );
        assert!(carries_the_hosts_label(&dreams[0]));
        assert_eq!(dreams[0].phase, SchedulePhase::Active);
        assert_eq!(dream_interval_seconds(&dreams[0]), 6 * 3600);
    }

    /// A labelled schedule that would not run the steward as configured (it
    /// has an end time, or a first run later than one interval from the
    /// start) is retimed by a start: the configured interval, no end, first
    /// due one interval after the start. The host's own schedule has
    /// neither, and a later start at an unchanged interval leaves it as it
    /// is.
    #[tokio::test]
    async fn a_start_retimes_a_labelled_steward_schedule_that_would_not_run() {
        let every: u64 = 6 * 3600;
        let one_interval_out = fixed_start() + chrono::Duration::seconds(every as i64);
        for (case, start_at_utc, end_at_utc) in [
            (
                "an end time",
                fixed_start(),
                Some(fixed_start() + chrono::Duration::days(36_500)),
            ),
            (
                "a first run far ahead",
                fixed_start() + chrono::Duration::days(36_500),
                None,
            ),
        ] {
            let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
            let seeded = seed_dream_schedule(&service, every, true).await;
            service
                .update(
                    &seeded.schedule_id,
                    UpdateScheduleRequest {
                        trigger: Some(TriggerSpec::Interval(IntervalTriggerSpec {
                            start_at_utc,
                            every_seconds: every,
                            end_at_utc,
                        })),
                        ..Default::default()
                    },
                )
                .await
                .expect("give the seeded schedule the trigger of the case");

            ensure_steward_dream_schedule(&service, Duration::from_hours(6), fixed_start())
                .await
                .expect("start");
            let dreams = dream_schedules(&service).await;
            assert_eq!(dreams.len(), 1, "{case}");
            assert_eq!(dreams[0].schedule_id, seeded.schedule_id, "{case}");
            match &dreams[0].trigger {
                TriggerSpec::Interval(spec) => {
                    assert_eq!(spec.every_seconds, every, "{case}");
                    assert_eq!(spec.end_at_utc, None, "{case}: no end");
                    assert_eq!(
                        spec.start_at_utc, one_interval_out,
                        "{case}: first due one interval after the start"
                    );
                }
                other => panic!("{case}: expected interval trigger, got {other:?}"),
            }
        }

        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        ensure_steward_dream_schedule(&service, Duration::from_hours(6), fixed_start())
            .await
            .expect("first start");
        let hosts = dream_schedules(&service).await;
        ensure_steward_dream_schedule(
            &service,
            Duration::from_hours(6),
            fixed_start() + chrono::Duration::days(1),
        )
        .await
        .expect("a later start");
        assert_eq!(
            dream_schedules(&service).await,
            hosts,
            "the host's own schedule is left as it is at an unchanged interval"
        );
    }

    #[tokio::test]
    async fn repair_rewrites_persisted_resumable_session_prompt_targets() {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::default()));
        let request = serde_json::from_value(json!({
            "name": "legacy-digest",
            "trigger": {
                "type": "interval",
                "start_at_utc": "2026-07-01T05:00:00Z",
                "every_seconds": 86400
            },
            "target": {
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                "action": {
                    "type": "prompt",
                    "prompt": "Send the morning digest.",
                    "render_metadata": {
                        "class": "external_event",
                        "salience": "important"
                    }
                }
            },
            "planning_horizon_occurrences": 1
        }))
        .expect("create request");
        service
            .create(request)
            .await
            .expect("create legacy schedule");

        let repaired =
            repair_resumable_session_targets_with_resolver(&service, |session_id| async move {
                assert_eq!(session_id, "019ee0a7-a594-7670-b530-97e7c9e263b7");
                Some(("example".to_string(), "domain:security".to_string()))
            })
            .await
            .expect("repair");

        assert_eq!(repaired, 1);
        let schedules = service.list().await.expect("list schedules");
        assert_eq!(schedules.len(), 1);
        assert_mob_member_target(
            &schedules[0].target,
            "example",
            "domain:security",
            "Send the morning digest.",
            "external_event",
        );
    }

    /// A mob state with no mobs, over an ephemeral session service, and the
    /// directory its agent factory uses.
    fn mob_state_without_mobs() -> (tempfile::TempDir, Arc<MobMcpState>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let factory = AgentFactory::new(dir.path());
        let builder = FactoryAgentBuilder::new(factory, Config::default());
        let service = Arc::new(meerkat_session::EphemeralSessionService::new(builder, 4));
        let state =
            MobMcpState::new(service, meerkat_mob::MobControlPrincipal::Owner).expect("mob state");
        (dir, Arc::new(state))
    }

    /// Schedule tools attached over an in-memory store, and the dispatcher
    /// they install in the builder's schedule-tools slot.
    fn schedule_tools_over_a_memory_store() -> (
        tempfile::TempDir,
        AttachedScheduleTools,
        Arc<dyn meerkat_core::AgentToolDispatcher>,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let builder = FactoryAgentBuilder::new(AgentFactory::new(dir.path()), Config::default());
        let attached =
            attach_schedule_tools_with_store(&builder, Arc::new(MemoryScheduleStore::default()));
        let installed = builder
            .default_schedule_tools
            .read()
            .expect("schedule tools slot")
            .clone()
            .expect("installed schedule tools");
        (dir, attached, installed)
    }

    /// Waits up to five seconds for `state` to be dropped.
    async fn dropped_within_bound(state: &std::sync::Weak<MobMcpState>) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while state.upgrade().is_some() && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        state.upgrade().is_none()
    }

    /// Runs one schedule tool call through `tools`.
    async fn schedule_call(
        tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
        name: &str,
        args: serde_json::Value,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let args = RawValue::from_string(args.to_string()).expect("tool arguments");
        tools
            .dispatch(ToolCallView {
                id: "registry-call",
                name,
                args: &args,
            })
            .await
    }

    /// Create arguments with a resumable-session prompt target: a candidate
    /// for the rewrite to a mob member.
    fn resumable_session_create_args(name: &str) -> serde_json::Value {
        json!({
            "name": name,
            "trigger": {
                "type": "interval",
                "start_at_utc": "2026-07-01T05:00:00Z",
                "every_seconds": 3600
            },
            "target": {
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                "action": { "type": "prompt", "prompt": "Check in." }
            }
        })
    }

    /// The installed schedule tools keep no mob state alive: once its owner
    /// drops the adopted state, it is gone. The registry held it, so a
    /// stopped host's mob state lived on in every session service's schedule
    /// tools.
    #[tokio::test]
    async fn installed_schedule_tools_keep_no_mob_state_alive() {
        let (_state_dir, state) = mob_state_without_mobs();
        let (_dir, attached, _installed) = schedule_tools_over_a_memory_store();
        attached
            .mob_target_registry
            .set_mob_state(Some(Arc::clone(&state)));
        let adopted = Arc::downgrade(&state);
        drop(state);
        assert!(
            dropped_within_bound(&adopted).await,
            "the schedule tools kept the dropped mob state alive"
        );
    }

    /// A create whose resumable-session target the registry would rewrite to
    /// a mob member is refused as temporarily unavailable once the adopted
    /// mob state is gone, as Core refuses a stopped driver; schedule calls
    /// that are no rewrite candidates still run.
    #[tokio::test]
    async fn a_rewrite_candidate_after_the_mob_state_is_gone_is_unavailable() {
        let (_state_dir, state) = mob_state_without_mobs();
        let (_dir, attached, installed) = schedule_tools_over_a_memory_store();
        attached
            .mob_target_registry
            .set_mob_state(Some(Arc::clone(&state)));
        let adopted = Arc::downgrade(&state);
        drop(state);
        let gone = dropped_within_bound(&adopted).await;

        let refused = schedule_call(
            &installed,
            "meerkat_schedule_create",
            resumable_session_create_args("after-the-host-stopped"),
        )
        .await
        .err();
        assert!(
            matches!(
                &refused,
                Some(meerkat_core::ToolError::Unavailable {
                    reason: meerkat_core::ToolUnavailableReason::TemporarilyUnavailable,
                    ..
                })
            ),
            "{refused:?}"
        );
        assert!(gone, "the mob state is gone");
        assert!(attached.service.list().await.expect("list").is_empty());

        let current_session = json!({
            "name": "a-session-target",
            "trigger": {
                "type": "interval",
                "start_at_utc": "2026-07-01T05:00:00Z",
                "every_seconds": 3600
            },
            "target": {
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": "019ee0a7-a594-7670-b530-97e7c9e263b7",
                "action": {
                    "type": "prompt",
                    "prompt": "Pinned to the session.",
                    "system_prompt": "Not a member prompt."
                }
            }
        });
        schedule_call(&installed, "meerkat_schedule_create", current_session)
            .await
            .expect("a target that is no rewrite candidate is created");
        let schedules = attached.service.list().await.expect("list");
        assert_eq!(schedules.len(), 1);
        let schedule_id = schedules[0].schedule_id.to_string();
        for (name, args) in [
            ("meerkat_schedule_list", json!({})),
            (
                "meerkat_schedule_get",
                json!({ "schedule_id": schedule_id }),
            ),
            (
                "meerkat_schedule_pause",
                json!({ "schedule_id": schedule_id }),
            ),
        ] {
            schedule_call(&installed, name, args)
                .await
                .unwrap_or_else(|error| panic!("{name} still answers: {error:?}"));
        }
    }

    /// A schedule that names a member of a mob and one that names a session,
    /// on a store of their own: what an agent's schedule tools are asked to
    /// show or hide.
    async fn audience_schedules() -> Vec<Schedule> {
        let service = ScheduleService::new(Arc::new(MemoryScheduleStore::new()));
        let targets = [
            (
                "names-a-member",
                TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                    mob_id: "some-mob".to_owned(),
                    member_id: "worker".to_owned(),
                    action: ScheduledMobAction::Send {
                        content: meerkat_core::ContentInput::Text("Check in.".into()),
                        render_metadata: None,
                    },
                })),
            ),
            (
                "names-a-session",
                TargetBinding::session(SessionTargetBinding::ExactSession {
                    session_id: SessionId::new(),
                    action: meerkat::ScheduledSessionAction::Prompt {
                        prompt: meerkat_core::ContentInput::Text("Check in.".into()),
                        system_prompt: None,
                        render_metadata: None,
                        skill_refs: Vec::new(),
                        additional_instructions: Vec::new(),
                    },
                }),
            ),
        ];
        let mut schedules = Vec::new();
        for (name, target) in targets {
            let created = service
                .create(meerkat::CreateScheduleRequest {
                    name: Some(name.to_owned()),
                    description: None,
                    trigger: meerkat::TriggerSpec::Once {
                        due_at_utc: chrono::Utc::now() + chrono::Duration::days(1),
                    },
                    target,
                    misfire_policy: meerkat::MisfirePolicy::default(),
                    overlap_policy: meerkat::OverlapPolicy::default(),
                    missing_target_policy: meerkat::MissingTargetPolicy::default(),
                    labels: BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await
                .expect("the schedule is created");
            schedules.push(
                service
                    .get(&created.schedule_id)
                    .await
                    .expect("the schedule is read"),
            );
        }
        schedules
    }

    /// The context of a schedule tool call made in a turn of the session
    /// `caller`.
    fn turn_of(caller: &SessionId) -> meerkat_core::ToolDispatchContext {
        meerkat_core::ToolDispatchContext::default().with_runtime_identity(caller.clone(), None)
    }

    /// Once the adopted mob state is gone, an agent's schedule tools show a
    /// caller no schedule: which mob's member makes the turn cannot be read
    /// any more, so the caller is not taken for a host's own session, which
    /// sees every schedule. While the state stands and no member holds the
    /// caller's session, the caller sees them.
    #[tokio::test]
    async fn the_audience_hides_every_schedule_once_the_mob_state_is_gone() {
        use crate::console_schedules::AgentScheduleAudience as _;
        let (_state_dir, state) = mob_state_without_mobs();
        let registry = ScheduleMobTargetRegistry::default();
        registry.set_mob_state(Some(Arc::clone(&state)));
        let schedules = audience_schedules().await;
        let caller = turn_of(&SessionId::new());
        for schedule in &schedules {
            assert!(
                !registry.hides(schedule, &caller).await,
                "while the mobs can be read, a caller whose turn no member's session makes \
                 sees the schedule {}",
                schedule.schedule_id
            );
        }
        let adopted = Arc::downgrade(&state);
        drop(state);
        assert!(
            dropped_within_bound(&adopted).await,
            "the mob state is gone"
        );
        for schedule in &schedules {
            assert!(
                registry.hides(schedule, &caller).await,
                "once the mob state is gone, the schedule {} is hidden from a caller that \
                 cannot be placed in a mob",
                schedule.schedule_id
            );
        }
    }

    /// The same while the registry's record of the mob state it adopted
    /// cannot be read at all, because a writer of it failed while it held
    /// it: no schedule is shown to a caller.
    #[tokio::test]
    async fn the_audience_hides_every_schedule_while_the_adopted_mob_state_cannot_be_read() {
        use crate::console_schedules::AgentScheduleAudience as _;
        let (_state_dir, state) = mob_state_without_mobs();
        let registry = ScheduleMobTargetRegistry::default();
        registry.set_mob_state(Some(Arc::clone(&state)));
        let schedules = audience_schedules().await;
        let caller = turn_of(&SessionId::new());
        let writer = registry.clone();
        let failed = std::thread::spawn(move || {
            let _held = writer.state.write();
            panic!("a writer of the adopted mob state fails while it holds it");
        })
        .join();
        assert!(
            failed.is_err() && registry.state.read().is_err(),
            "the adopted mob state cannot be read"
        );
        for schedule in &schedules {
            assert!(
                registry.hides(schedule, &caller).await,
                "while the adopted mob state cannot be read, the schedule {} is hidden from \
                 a caller that cannot be placed in a mob",
                schedule.schedule_id
            );
        }
        drop(state);
    }

    /// A mob state that knows a mob it has not loaded: it declared its
    /// default mob, and no launch has served it yet. It lists the mob as
    /// known and not loaded and hands out no handle for it.
    fn mob_state_with_a_mob_that_is_not_loaded() -> (tempfile::TempDir, Arc<MobMcpState>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let factory = AgentFactory::new(dir.path());
        let builder = FactoryAgentBuilder::new(factory, Config::default());
        let service = Arc::new(meerkat_session::EphemeralSessionService::new(builder, 4));
        let state = MobMcpState::new(service, meerkat_mob::MobControlPrincipal::Owner)
            .expect("mob state")
            .with_default_mob(meerkat_mob_mcp::DefaultMobDeclaration::in_memory(
                meerkat_mob::MobId::from("not-loaded"),
            ))
            .expect("the default mob is declared");
        (dir, Arc::new(state))
    }

    /// While the mob state knows a mob whose roster was not read, a session
    /// that no roster holds is not placed: a member of the mob that was not
    /// read may hold it, so the judge of an agent's schedule tools does not
    /// take it for a session no member holds.
    #[tokio::test]
    async fn the_audience_places_no_session_while_the_mob_state_knows_a_mob_it_did_not_read() {
        let (_state_dir, state) = mob_state_with_a_mob_that_is_not_loaded();
        let inventory = state.mob_inventory().await.expect("the set's inventory");
        let handles = state
            .mob_handles_snapshot()
            .await
            .expect("the set's handles");
        assert!(
            inventory
                .dormant
                .contains(&meerkat_mob::MobId::from("not-loaded"))
                && handles.is_empty(),
            "the mob state knows a mob it has not loaded and hands out no handle for it"
        );
        let registry = ScheduleMobTargetRegistry::default();
        registry.set_mob_state(Some(Arc::clone(&state)));
        let placed = registry
            .audience_session(&SessionId::new().to_string())
            .await;
        assert!(
            !matches!(placed, AudienceSession::NoMember),
            "a session that no roster holds is not taken for a session no member holds \
             while the mob state knows a mob whose roster was not read"
        );
    }

    /// A mob that is not loaded takes no schedule off a caller's tools: a
    /// caller whose turn no member's session makes still sees a schedule
    /// that names a member and one that names a session. A mob that is not
    /// loaded has no member in a turn, so such a caller is a host's own
    /// session, as it is while every mob was read.
    #[tokio::test]
    async fn a_mob_that_is_not_loaded_takes_no_schedule_off_a_callers_tools() {
        use crate::console_schedules::AgentScheduleAudience as _;
        let (_state_dir, state) = mob_state_with_a_mob_that_is_not_loaded();
        let registry = ScheduleMobTargetRegistry::default();
        registry.set_mob_state(Some(Arc::clone(&state)));
        let caller = turn_of(&SessionId::new());
        for schedule in &audience_schedules().await {
            assert!(
                !registry.hides(schedule, &caller).await,
                "while a mob is not loaded, a caller whose turn no member's session makes \
                 still sees the schedule {}",
                schedule.schedule_id
            );
        }
    }

    /// A mob whose roster cannot be read is not counted as read. The
    /// lookups' step over the mobs' roster reads leaves such a mob out of
    /// the mobs that were read, so the placing step answers a session found
    /// in no roster as not placed, a handle withheld: the closed side, as
    /// while a mob is asked whether it is idle. A roster that holds the
    /// session names its member whatever the reads before it were.
    #[test]
    fn a_mob_whose_roster_cannot_be_read_is_not_counted_as_read() {
        let mob = |id: &str| meerkat_mob::MobId::from(id);
        let (holder, read) = session_among_rosters(vec![
            (mob("read"), RosterRead::NoHolder),
            (mob("unreadable"), RosterRead::Unreadable),
        ]);
        assert!(holder.is_none(), "no roster holds the session: {holder:?}");
        assert_eq!(
            read,
            vec![mob("read")],
            "a mob whose roster cannot be read is not counted as read"
        );
        let running = meerkat_mob::MobState::Running;
        assert!(
            matches!(
                session_in_no_roster(
                    &[(mob("read"), running), (mob("unreadable"), running)],
                    &[],
                    &read
                ),
                AudienceSession::NotPlaced {
                    handle_withheld: true
                }
            ),
            "a session found in no roster is not placed while a mob's roster cannot be read"
        );

        let (holder, read) = session_among_rosters(vec![
            (mob("unreadable"), RosterRead::Unreadable),
            (mob("holds-it"), RosterRead::Holder("desk".to_string())),
        ]);
        assert_eq!(
            holder,
            Some(("holds-it".to_string(), "desk".to_string())),
            "a roster that holds the session names its member"
        );
        assert!(
            read.is_empty(),
            "the mob whose roster could not be read is not among the read ones: {read:?}"
        );
    }

    /// The placing step, over what a mob state lists: a session in no
    /// roster is a session no member holds only when every mob the state
    /// knows was read. A managed mob whose handle was not handed out, and
    /// a mob that has no actor, leave it not placed; only the first says
    /// that a handle was withheld. A managed mob whose destroy was
    /// admitted counts for neither, and a mob that was read counts as read
    /// whatever the state lists it as since.
    #[test]
    fn a_session_in_no_roster_is_placed_by_the_mobs_that_were_not_read() {
        let mob = |id: &str| meerkat_mob::MobId::from(id);
        let running = meerkat_mob::MobState::Running;
        assert!(matches!(
            session_in_no_roster(&[(mob("read"), running)], &[], &[mob("read")]),
            AudienceSession::NoMember
        ));
        assert!(matches!(
            session_in_no_roster(
                &[(mob("read"), running), (mob("withheld"), running)],
                &[],
                &[mob("read")]
            ),
            AudienceSession::NotPlaced {
                handle_withheld: true
            }
        ));
        assert!(matches!(
            session_in_no_roster(
                &[(mob("read"), running)],
                &[mob("not-loaded")],
                &[mob("read")]
            ),
            AudienceSession::NotPlaced {
                handle_withheld: false
            }
        ));
        assert!(matches!(
            session_in_no_roster(
                &[
                    (mob("read"), running),
                    (mob("destroyed"), meerkat_mob::MobState::Destroyed)
                ],
                &[],
                &[mob("read")]
            ),
            AudienceSession::NoMember
        ));
        assert!(matches!(
            session_in_no_roster(&[], &[mob("read")], &[mob("read")]),
            AudienceSession::NoMember
        ));
    }

    /// A mob state that restores its mobs on demand, with one stored mob
    /// whose idle unload is admitted and not answered: the state lists the
    /// mob as managed and hands out no handle for it. An earlier state over
    /// the same root creates the mob and gives it up; this state loads it,
    /// and its unload pass is polled once and dropped while the mob is asked
    /// whether it is idle. The state is shared without a reference to
    /// itself, so the pass runs in its caller's own future, and a dropped
    /// pass leaves the unload admitted until the next pass or lookup takes
    /// it up.
    async fn mob_state_with_a_withheld_handle()
    -> (tempfile::TempDir, Arc<MobMcpState>, meerkat_mob::MobId) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("mobs");
        let state_over = |policy: meerkat_mob_mcp::MobRestorePolicy| {
            let builder =
                FactoryAgentBuilder::new(AgentFactory::new(dir.path()), Config::default());
            let service = Arc::new(meerkat_session::EphemeralSessionService::new(builder, 4));
            Arc::new(
                MobMcpState::new(service, meerkat_mob::MobControlPrincipal::Owner)
                    .expect("mob state")
                    .with_persistent_storage_root(Some(root.clone()))
                    .with_mob_restore_policy(policy),
            )
        };
        let earlier = state_over(meerkat_mob_mcp::MobRestorePolicy::Eager);
        let definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"asked-whether-idle\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
        )
        .expect("a definition with one profile");
        let mob_id = earlier
            .mob_create_definition(definition)
            .await
            .expect("the mob is created");
        earlier
            .handle_for(&mob_id)
            .await
            .expect("the mob's handle")
            .shutdown()
            .await
            .expect("the earlier state gives the mob up");
        drop(earlier);
        let state = state_over(meerkat_mob_mcp::MobRestorePolicy::OnDemand);
        state.handle_for(&mob_id).await.expect("the mob is loaded");
        // The pass is polled exactly once and dropped. It runs in this
        // future, and on this test's single-threaded runtime the mob's actor
        // cannot answer the idle question inside that one poll, so the pass
        // is still waiting for the answer when it is dropped. A timeout of
        // zero is not one poll: it polls the pass again each time the pass
        // is woken, until a turn of the timer finds its deadline (rounded
        // up to a millisecond) passed, and a pass that ran to its end before
        // that unloaded the mob.
        assert!(
            futures::FutureExt::now_or_never(state.unload_idle_mobs_for_tests()).is_none(),
            "the unload pass is dropped while the mob is asked whether it is idle"
        );
        let inventory = state.mob_inventory().await.expect("the set's inventory");
        let handles = state
            .mob_handles_snapshot()
            .await
            .expect("the set's handles");
        assert!(
            inventory.managed.iter().any(|(id, _)| id == &mob_id)
                && handles.iter().all(|(id, _)| id != &mob_id),
            "the mob state lists the mob as managed and hands out no handle for it"
        );
        (dir, state, mob_id)
    }

    /// While a mob's handle is withheld (the mob is asked whether it is
    /// idle) a member of that mob can make a turn, and its session is in no
    /// roster that was read. The judge of an agent's schedule write does not
    /// take such a writer for a session no member holds, whose write would
    /// be a host's own and asked no reach: it answers that it cannot judge
    /// now, and the tools then store nothing.
    #[tokio::test]
    async fn a_schedule_write_is_not_a_hosts_own_while_a_mobs_handle_is_withheld() {
        let (_dir, state, mob_id) = mob_state_with_a_withheld_handle().await;
        let registry = ScheduleMobTargetRegistry::default();
        registry.set_mob_state(Some(Arc::clone(&state)));
        let writer = SessionId::new();
        let target = TargetBinding::Mob(Box::new(MobTargetBinding::Member {
            mob_id: mob_id.to_string(),
            member_id: "worker".to_owned(),
            action: ScheduledMobAction::Send {
                content: meerkat_core::ContentInput::Text("Check in.".into()),
                render_metadata: None,
            },
        }));
        assert!(
            matches!(
                registry.judge_schedule_write(&writer, &target).await,
                meerkat::ScheduleWriteVerdict::Unavailable
            ),
            "while a mob's handle is withheld, a writer found in no roster is not judged as a \
             session no member holds"
        );
    }

    /// The same state through the judge of what an agent's schedule tools
    /// show: while a mob's handle is withheld, a caller found in no roster
    /// is shown no schedule: a member of that mob can make the turn, so the
    /// caller is not taken for a session no member holds.
    #[tokio::test]
    async fn a_caller_in_no_roster_is_shown_no_schedule_while_a_mobs_handle_is_withheld() {
        use crate::console_schedules::AgentScheduleAudience as _;
        let (_dir, state, _mob_id) = mob_state_with_a_withheld_handle().await;
        let registry = ScheduleMobTargetRegistry::default();
        registry.set_mob_state(Some(Arc::clone(&state)));
        let caller = turn_of(&SessionId::new());
        for schedule in &audience_schedules().await {
            assert!(
                registry.hides(schedule, &caller).await,
                "while a mob's handle is withheld, the schedule {} is hidden from a caller \
                 found in no roster",
                schedule.schedule_id
            );
        }
    }

    /// A registry whose lock a writer poisoned by panicking no longer knows
    /// which mob state it adopted, so a rewrite candidate is refused as
    /// temporarily unavailable, as for a stopped host, not let through
    /// unrewritten.
    #[tokio::test]
    async fn a_poisoned_registry_refuses_a_rewrite_candidate() {
        let (_dir, attached, installed) = schedule_tools_over_a_memory_store();
        let lock = Arc::clone(&attached.mob_target_registry.state);
        let poisoner = std::thread::spawn(move || {
            let _held = lock.write().expect("the registry lock");
            panic!("a writer panics while it holds the registry lock");
        });
        assert!(poisoner.join().is_err(), "the writer panicked");
        assert!(attached.mob_target_registry.state.is_poisoned());

        let refused = schedule_call(
            &installed,
            "meerkat_schedule_create",
            resumable_session_create_args("after-a-writer-panicked"),
        )
        .await
        .err();
        assert!(
            matches!(
                &refused,
                Some(meerkat_core::ToolError::Unavailable {
                    reason: meerkat_core::ToolUnavailableReason::TemporarilyUnavailable,
                    ..
                })
            ),
            "{refused:?}"
        );
        assert!(attached.service.list().await.expect("list").is_empty());
    }

    /// A registry that never adopted a mob state passes a rewrite candidate
    /// through unchanged.
    #[tokio::test]
    async fn a_registry_without_a_mob_state_passes_the_target_through() {
        let (_dir, attached, installed) = schedule_tools_over_a_memory_store();
        schedule_call(
            &installed,
            "meerkat_schedule_create",
            resumable_session_create_args("no-mob-runtime"),
        )
        .await
        .expect("created");
        let schedules = attached.service.list().await.expect("list");
        assert!(
            matches!(
                schedules.first().map(|schedule| &schedule.target),
                Some(TargetBinding::Session(_))
            ),
            "{schedules:?}"
        );
    }

    /// A torn-down runtime leaves its mob state to no schedule tools: once
    /// the runtime that owns it shuts down and is dropped, the mob state its
    /// schedule tools' registry adopted is gone. The registry kept it alive
    /// for as long as anything held the registry.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_torn_down_runtime_leaves_its_mob_state_to_no_schedule_tools() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let state = temp_dir.path().join("state");
        std::fs::create_dir_all(&state).expect("state dir");
        let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
            meerkat_store::SqliteSessionStore::open(state.join("sessions.db"))
                .expect("session store"),
        );
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(state.join("runtime.sqlite"))
                .expect("runtime store"),
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let factory = AgentFactory::new(&state).comms(true);
        let mut builder = FactoryAgentBuilder::new(factory, Config::default());
        builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        builder.default_blob_store = Some(blob_store.clone());
        let jobs: Arc<dyn meerkat::DetachedJobStore> =
            Arc::new(meerkat::MemoryDetachedJobStore::new());
        builder.default_detached_job_store = Some(Arc::clone(&jobs));
        let delivery =
            crate::mob_handle_runtime::MobRuntimeDelivery::new(Arc::clone(&runtime_store), jobs);
        let attached =
            attach_schedule_tools_with_store(&builder, Arc::new(MemoryScheduleStore::default()));
        let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
        let adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent(
                Arc::clone(&runtime_store),
                Arc::clone(&blob_store),
            )
            .expect("runtime machine"),
        );
        let session_service = Arc::new(PersistentSessionService::new(
            builder,
            16,
            session_store,
            runtime_store,
            blob_store,
        ));
        let definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"registry-teardown\"\n\n[profiles.general]\nmodel = \"gpt-5.5\"\n",
        )
        .expect("definition");
        let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_session_runtime_adapter(adapter)
        .expect("the session runtime owner")
        .with_runtime_delivery(delivery)
        .with_agent_mob_tools(mob_tools_slot)
        .expect("install the agent mob tools")
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            ))),
        });
        let runtime = crate::UnifiedRuntime::bootstrap(
            mob_spec,
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: "registry-teardown".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap");
        let adopted = crate::gateway_composition::adopt_schedule_mob_targets(
            &runtime,
            &attached.service,
            &attached.mob_target_registry,
        )
        .await
        .expect("the runtime has a mob state");
        let adopted_state = Arc::downgrade(&adopted);
        drop(adopted);
        runtime.shutdown().await;
        drop(runtime);
        assert!(
            dropped_within_bound(&adopted_state).await,
            "the schedule tools kept the torn-down runtime's mob state alive"
        );
    }

    /// What one scheduled fire to a mob member did, observed from the
    /// schedule host, the member's event stream and the provider.
    #[derive(Debug)]
    struct ScheduledFireOutcome {
        /// The receipt detail of a dispatch, or the schedule domain error.
        dispatch: Result<Option<String>, String>,
        terminal_phase: Option<OccurrencePhase>,
        terminal_reason: Option<meerkat::DeliveryFailureReason>,
        terminal_detail: Option<String>,
        /// The member's agent events after the fire, by type.
        member_events: Vec<String>,
        /// The typed failure of a run the fire started, if one failed.
        run_failure: Option<meerkat_core::event::AgentErrorReport>,
        /// Provider calls the fire caused.
        llm_calls: usize,
        /// Native ingress checks the governed composition was asked.
        ingress_checks: usize,
        member_session_before: Option<SessionId>,
        member_session_after: Option<SessionId>,
    }

    /// A mob with one `worker` profile, the member every scheduled fire
    /// below targets.
    fn scheduled_worker_definition(mob_id: &str) -> meerkat_mob::MobDefinition {
        meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
             runtime_mode = \"turn_driven\"\n\n[profiles.worker.tools]\ncomms = true\n"
        ))
        .expect("mob definition")
    }

    /// Agent config whose global realm binds OpenAI to the fixture key, so
    /// sessions resolve their provider identity without the environment.
    fn scheduled_fire_config() -> Config {
        let mut config = Config::default();
        config.realm.insert(
            meerkat_core::connection::GLOBAL_REALM_SLUG.to_string(),
            meerkat_core::RealmConfigSection::from_inline_api_keys(&[(
                "openai",
                "sk-regression-test",
            )]),
        );
        config
    }

    /// The held-identity fixture's native grant owner with a native ingress
    /// check that admits and counts, so a refusal is not that check's.
    fn counting_governed_configuration(
        checks: Arc<std::sync::atomic::AtomicUsize>,
    ) -> meerkat_runtime::meerkat_machine::NativeGrantWorkConfiguration {
        let mut configuration =
            crate::unified_runtime::held_identity_test_support::host_configuration();
        configuration.ingress = Arc::new(
            move |_, _, _, _| -> Result<(), meerkat_runtime::input_authority::NativeAdmissionError> {
                checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        );
        configuration
    }

    /// The held-identity fixture's host tool policy.
    fn host_policy_registry() -> Arc<meerkat_core::ToolConsequencePolicyRegistry> {
        Arc::new(
            meerkat_core::ToolConsequencePolicyRegistry::new(
                vec![Arc::new(
                    crate::unified_runtime::held_identity_test_support::HostPolicy(
                        meerkat_core::PolicyProviderId::new("host").expect("provider id"),
                    ),
                )],
                meerkat_core::PolicyEvaluationSupervisorConfig::default(),
                None,
            )
            .expect("host policy registry"),
        )
    }

    /// Fire one due schedule whose target is a mob member through
    /// [`InternalDeliveryScheduleMobHost`], on a runtime built with or
    /// without `native_grant_work_configuration`. The governed composition
    /// is the held-identity fixture's (its grant owner, a destination hook,
    /// a host tool policy), with a native ingress check that admits and
    /// counts, so a refusal is not that check's.
    async fn scheduled_member_fire(governed: bool) -> ScheduledFireOutcome {
        use futures::StreamExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let temp_dir = tempfile::tempdir().expect("temp dir");
        let llm_calls = Arc::new(AtomicUsize::new(0));
        let ingress_checks = Arc::new(AtomicUsize::new(0));
        let mob_id = format!(
            "schedule-governed-{}-{}",
            if governed { "on" } else { "off" },
            uuid::Uuid::new_v4().simple()
        );
        let mut builder = crate::UnifiedRuntime::builder()
            .definition(scheduled_worker_definition(&mob_id))
            .meerkat_config(scheduled_fire_config())
            .persistent_state(temp_dir.path().join("state"))
            .default_llm_client(Arc::new(CountingLlmClient {
                calls: llm_calls.clone(),
            }));
        if governed {
            builder = builder
                .native_grant_work_configuration(counting_governed_configuration(
                    ingress_checks.clone(),
                ))
                .member_runtime_registration_hook(Arc::new(
                    crate::unified_runtime::held_identity_test_support::SelectingHook,
                ))
                .tool_consequence_policy_registry(host_policy_registry());
        }
        let runtime = builder.build().await.expect("build runtime");
        let handle = runtime.mob_handle();
        let member = meerkat_mob::ids::AgentIdentity::from("scheduled-worker");
        runtime
            .spawn_many(vec![meerkat_mob::SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("worker"),
                member.clone(),
            )])
            .await
            .expect("spawn the member");
        let member_session_before = handle.resolve_bridge_session_id(&member).await;
        let mut probe = handle
            .subscribe_agent_events(&member)
            .await
            .expect("probe the member's events");
        let llm_baseline = llm_calls.load(Ordering::SeqCst);
        let ingress_baseline = ingress_checks.load(Ordering::SeqCst);

        let member_id = crate::member_comms_id::mob_member_id("scheduled-worker").to_string();
        let content = meerkat_core::ContentInput::Text("run the scheduled check".to_string());
        let binding = MobTargetBinding::Member {
            mob_id: mob_id.clone(),
            member_id,
            action: ScheduledMobAction::Send {
                content,
                render_metadata: None,
            },
        };
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("governed-member-fire".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::Mob(Box::new(binding.clone())),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: handle.clone(),
                identity_runtime: None,
                fires: None,
            },
        };

        let mut outcome = ScheduledFireOutcome {
            dispatch: Ok(None),
            terminal_phase: None,
            terminal_reason: None,
            terminal_detail: None,
            member_events: Vec::new(),
            run_failure: None,
            llm_calls: 0,
            ingress_checks: 0,
            member_session_before,
            member_session_after: None,
        };
        match host
            .deliver_mob_target(
                &occurrence,
                &meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence),
                &binding,
            )
            .await
        {
            Ok(dispatch) => {
                outcome.dispatch = Ok(dispatch.receipt.detail.clone());
                let terminal = dispatch.completion.await.expect("delivery terminal");
                outcome.terminal_phase = Some(terminal.phase);
                outcome.terminal_reason = terminal.delivery_failure_reason;
                outcome.terminal_detail = terminal.detail;
            }
            Err(error) => outcome.dispatch = Err(error.to_string()),
        }
        // Whatever the schedule recorded, follow the member until a run it
        // started ends, or a bounded window shows none started.
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = probe.next().await {
                outcome
                    .member_events
                    .push(meerkat_core::event::agent_event_type(&event.payload).to_string());
                match event.payload {
                    meerkat_core::event::AgentEvent::RunCompleted { .. } => break,
                    meerkat_core::event::AgentEvent::RunFailed { error_report, .. } => {
                        outcome.run_failure = Some(error_report);
                        break;
                    }
                    _ => {}
                }
            }
        })
        .await;
        outcome.llm_calls = llm_calls.load(Ordering::SeqCst) - llm_baseline;
        outcome.ingress_checks = ingress_checks.load(Ordering::SeqCst) - ingress_baseline;
        outcome.member_session_after = handle.resolve_bridge_session_id(&member).await;
        drop(probe);
        runtime.shutdown().await;
        outcome
    }

    /// A runtime built with `native_grant_work_configuration` does not run a
    /// scheduled fire to a mob member. The schedule host submits the fire as
    /// plain internal work, which carries no input authority association,
    /// and the member's session refuses it at native admission before the
    /// host's ingress check is asked: the occurrence ends `DeliveryFailed`
    /// (`RuntimeRejected`) at the fire, no run starts, no provider call is
    /// made and the member's session is unchanged. The same fire on a
    /// runtime without that configuration runs the member's turn and
    /// completes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_governed_members_scheduled_fire_does_not_run_and_an_ungoverned_one_does() {
        let ungoverned = scheduled_member_fire(false).await;
        assert!(
            matches!(&ungoverned.dispatch, Ok(Some(detail)) if detail.starts_with("work_ref=")),
            "{ungoverned:#?}"
        );
        assert_eq!(ungoverned.terminal_phase, Some(OccurrencePhase::Completed));
        assert_eq!(ungoverned.terminal_reason, None);
        assert_eq!(ungoverned.terminal_detail, None);
        assert_eq!(
            ungoverned.member_events.first().map(String::as_str),
            Some("run_started"),
            "{ungoverned:#?}"
        );
        assert_eq!(
            ungoverned.member_events.last().map(String::as_str),
            Some("run_completed"),
            "{ungoverned:#?}"
        );
        assert!(ungoverned.run_failure.is_none(), "{ungoverned:#?}");
        assert_eq!(ungoverned.llm_calls, 1, "the ungoverned fire runs one turn");
        assert_eq!(ungoverned.ingress_checks, 0);
        assert!(ungoverned.member_session_before.is_some());
        assert_eq!(
            ungoverned.member_session_after, ungoverned.member_session_before,
            "the fire runs in the member's own session"
        );

        let governed = scheduled_member_fire(true).await;
        let session = governed
            .member_session_before
            .clone()
            .expect("the governed member has a session");
        assert!(
            matches!(governed.dispatch, Ok(None)),
            "no work receipt: {governed:#?}"
        );
        assert_eq!(
            governed.terminal_phase,
            Some(OccurrencePhase::DeliveryFailed)
        );
        assert_eq!(
            governed.terminal_reason,
            Some(meerkat::DeliveryFailureReason::RuntimeRejected)
        );
        assert_eq!(
            governed.terminal_detail.as_deref(),
            Some(
                format!(
                    "internal schedule delivery failed (member scheduled-worker): member \
                     session {session} did not admit the input: Input validation failed: \
                     native work authority association is unavailable or mismatched"
                )
                .as_str()
            )
        );
        assert!(
            governed.member_events.is_empty(),
            "no run starts: {governed:#?}"
        );
        assert!(governed.run_failure.is_none());
        assert_eq!(governed.llm_calls, 0, "the governed fire runs no turn");
        assert_eq!(
            governed.ingress_checks, 0,
            "refused before the host's ingress check is asked"
        );
        assert_eq!(
            governed.member_session_after,
            Some(session),
            "the member's session is unchanged"
        );
    }

    /// The kinds of schedule target through which a fire reaches a mob
    /// member, or a session beside it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ScheduledTargetKind {
        /// A mob target naming the member.
        MobMember,
        /// The member's `mob_member:` identity, the target a member's own
        /// current-session schedule carries.
        MemberIdentity,
        /// A session target naming the member's session.
        MemberSession,
        /// A session target that materializes a session at the fire.
        MaterializedSession,
    }

    /// How long a fire's occurrence is followed to a terminal phase: well
    /// under the schedule host's 60 second claim lease, so an occurrence
    /// still in flight at the end was never reclaimed.
    const HOSTED_FIRE_TERMINAL_WAIT: Duration = Duration::from_secs(15);

    /// How long the member is watched for a run a fire to it started.
    const HOSTED_FIRE_RUN_WINDOW: Duration = Duration::from_secs(5);

    /// What one fire through the schedule host did, observed from the
    /// schedule store, the session service, the member's event stream and
    /// the provider.
    #[derive(Debug)]
    struct HostedFireOutcome {
        schedule_id: meerkat::ScheduleId,
        occurrence_id: Option<meerkat::OccurrenceId>,
        /// The session id a materialize-on-demand fire of the occurrence
        /// uses.
        occurrence_session: Option<SessionId>,
        /// The occurrence's phase once terminal, or when the wait ran out.
        phase: Option<OccurrencePhase>,
        failure_class: Option<meerkat::OccurrenceFailureClass>,
        failure_detail: Option<String>,
        /// The session the schedule's target is bound to after the fire.
        bound_session: Option<SessionId>,
        /// Sessions that exist after the fire and did not before, each with
        /// the kinds of its transcript's messages and its last assistant
        /// text.
        new_sessions: Vec<(SessionId, Vec<&'static str>, Option<String>)>,
        /// The member's agent events after a fire to the member, by type.
        member_events: Vec<String>,
        /// The typed failure of a member run the fire started, if one failed.
        run_failure: Option<meerkat_core::event::AgentErrorReport>,
        /// The member's session after the fire, and its message count before
        /// and after.
        member_session_after: Option<SessionId>,
        member_messages: (usize, usize),
        /// Provider calls the fire caused.
        llm_calls: usize,
        /// Native ingress checks the governed composition was asked.
        ingress_checks: usize,
    }

    fn message_kind(message: &meerkat_core::Message) -> &'static str {
        match message {
            meerkat_core::Message::System(_) => "system",
            meerkat_core::Message::SystemNotice(_) => "system_notice",
            meerkat_core::Message::User(_) => "user",
            meerkat_core::Message::BlockAssistant(_) => "assistant",
            meerkat_core::Message::ToolResults { .. } => "tool_results",
        }
    }

    /// A Meta runtime and its schedule host, composed the way the gateway
    /// composes a persistent runtime: the mob's members and the schedule
    /// host's session host share one runtime machine, built with or without
    /// the governed composition [`scheduled_member_fire`] uses.
    struct HostedScheduleFixture {
        runtime: crate::UnifiedRuntime,
        sessions: Arc<PersistentSessionService<FactoryAgentBuilder>>,
        schedules: ScheduleService,
        host: ScheduleHostHandle,
        mob_id: String,
        member: meerkat_mob::ids::AgentIdentity,
        member_session: SessionId,
        llm_calls: Arc<std::sync::atomic::AtomicUsize>,
        ingress_checks: Arc<std::sync::atomic::AtomicUsize>,
        _temp_dir: tempfile::TempDir,
    }

    impl HostedScheduleFixture {
        async fn new(governed: bool) -> Self {
            Self::with_runnables(governed, None).await
        }

        /// [`HostedScheduleFixture::new`], its schedule host serving
        /// `runnables` too.
        async fn with_runnables(
            governed: bool,
            runnables: Option<Arc<dyn meerkat::ScheduleRunnableHost>>,
        ) -> Self {
            use std::sync::atomic::AtomicUsize;

            let temp_dir = tempfile::tempdir().expect("temp dir");
            let state = temp_dir.path().join("state");
            std::fs::create_dir_all(&state).expect("state dir");
            let llm_calls = Arc::new(AtomicUsize::new(0));
            let ingress_checks = Arc::new(AtomicUsize::new(0));
            let counting_client: Arc<dyn meerkat_client::LlmClient> = Arc::new(CountingLlmClient {
                calls: llm_calls.clone(),
            });
            let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
                meerkat_store::SqliteSessionStore::open(state.join("sessions.db"))
                    .expect("session store"),
            );
            let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
                meerkat_runtime::store::SqliteRuntimeStore::new(state.join("runtime.sqlite"))
                    .expect("runtime store"),
            );
            let blob_store: Arc<dyn meerkat_core::BlobStore> =
                Arc::new(meerkat_store::MemoryBlobStore::new());
            let mut builder = FactoryAgentBuilder::new(
                AgentFactory::new(&state).comms(true),
                scheduled_fire_config(),
            );
            // Sessions the schedule host materializes build on this builder.
            builder.default_llm_client = Some(Arc::clone(&counting_client));
            builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
                session_store.clone(),
            )));
            builder.default_blob_store = Some(blob_store.clone());
            let jobs: Arc<dyn meerkat::DetachedJobStore> =
                Arc::new(meerkat::MemoryDetachedJobStore::new());
            builder.default_detached_job_store = Some(Arc::clone(&jobs));
            let delivery = crate::mob_handle_runtime::MobRuntimeDelivery::new(
                Arc::clone(&runtime_store),
                jobs,
            );
            let attached = attach_schedule_tools_with_identity_targets(&builder, &state)
                .expect("schedule tools attach");
            let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
            let machine = Arc::new(
                crate::mob_handle_runtime::persistent_runtime_machine(
                    Arc::clone(&runtime_store),
                    Arc::clone(&blob_store),
                    governed.then(|| counting_governed_configuration(ingress_checks.clone())),
                )
                .expect("runtime machine"),
            );
            let sessions = Arc::new(PersistentSessionService::new(
                builder,
                16,
                session_store,
                runtime_store,
                blob_store,
            ));
            let mob_id = format!(
                "schedule-hosted-{}-{}",
                if governed { "on" } else { "off" },
                uuid::Uuid::new_v4().simple()
            );
            let mut spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
                scheduled_worker_definition(&mob_id),
                meerkat_mob::MobStorage::in_memory(),
                sessions.clone(),
            )
            .with_session_runtime_adapter(Arc::clone(&machine))
            .expect("session runtime owner")
            .with_runtime_delivery(delivery)
            .with_agent_mob_tools(mob_tools_slot)
            .expect("agent mob tools")
            .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
                allow_ephemeral_sessions: true,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(counting_client),
            });
            if governed {
                spec = spec
                    .with_member_runtime_registration_hook(Arc::new(
                        crate::unified_runtime::held_identity_test_support::SelectingHook,
                    ))
                    .with_tool_consequence_policy_registry(host_policy_registry());
            }
            let runtime = crate::UnifiedRuntime::bootstrap(
                spec,
                crate::MetaConfig {
                    modules: vec![],
                    discovery: crate::DiscoverySpec {
                        namespace: "schedule-hosted".to_string(),
                        modules: vec![],
                    },
                    pre_spawn: vec![],
                },
                Duration::from_secs(2),
            )
            .await
            .expect("bootstrap");
            let member = meerkat_mob::ids::AgentIdentity::from("scheduled-worker");
            runtime
                .spawn_many(vec![meerkat_mob::SpawnMemberSpec::new(
                    meerkat_mob::ProfileName::from("worker"),
                    member.clone(),
                )])
                .await
                .expect("spawn the member");
            let handle = runtime.mob_handle();
            let member_session = handle
                .resolve_bridge_session_id(&member)
                .await
                .expect("the member has a session");
            let host = spawn_schedule_host_with_identity_runtime(
                Arc::clone(&sessions),
                machine,
                attached.service.clone(),
                runtime.mob_runtime().agent_mob_mcp_state(),
                handle,
                None,
                runnables,
                None,
                "schedule-hosted",
            )
            .expect("spawn the schedule host");
            Self {
                runtime,
                sessions,
                schedules: attached.service,
                host,
                mob_id,
                member,
                member_session,
                llm_calls,
                ingress_checks,
                _temp_dir: temp_dir,
            }
        }

        async fn target(&self, kind: ScheduledTargetKind) -> TargetBinding {
            let prompt = meerkat_core::ContentInput::Text("run the scheduled check".to_string());
            let action = ScheduledSessionAction::Prompt {
                prompt: prompt.clone(),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            };
            match kind {
                ScheduledTargetKind::MobMember => {
                    TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                        mob_id: self.mob_id.clone(),
                        member_id: crate::member_comms_id::mob_member_id("scheduled-worker")
                            .to_string(),
                        action: ScheduledMobAction::Send {
                            content: prompt,
                            render_metadata: None,
                        },
                    }))
                }
                ScheduledTargetKind::MemberIdentity => {
                    let binding = self
                        .sessions
                        .load_authoritative_session(&self.member_session)
                        .await
                        .expect("load the member's session")
                        .expect("the member's session exists")
                        .session_metadata()
                        .and_then(|metadata| metadata.mob_member_binding)
                        .expect("the member's session names its mob member");
                    TargetBinding::identity(meerkat::IdentityTargetBinding::resumable(
                        meerkat::surface::mob_member_schedule_identity(&binding),
                        action,
                    ))
                }
                ScheduledTargetKind::MemberSession => {
                    TargetBinding::session(SessionTargetBinding::ExactSession {
                        session_id: self.member_session.clone(),
                        action,
                    })
                }
                ScheduledTargetKind::MaterializedSession => {
                    TargetBinding::session(SessionTargetBinding::materialize_on_demand(
                        meerkat::SessionMaterializationSpec {
                            model: "gpt-5.5".to_string(),
                            system_prompt: None,
                            max_tokens: None,
                            provider: None,
                            output_schema: None,
                            structured_output_retries: None,
                            provider_params: None,
                            comms_name: None,
                            peer_meta: None,
                            labels: BTreeMap::new(),
                            preload_skills: Vec::new(),
                            additional_instructions: Vec::new(),
                            realm_id: None,
                            instance_id: None,
                            backend: None,
                            config_generation: None,
                            keep_alive: false,
                            app_context: None,
                        },
                        action,
                    ))
                }
            }
        }

        async fn session_ids(&self) -> std::collections::BTreeSet<SessionId> {
            use meerkat_core::service::SessionService;

            self.sessions
                .list(meerkat_core::service::SessionQuery::default())
                .await
                .expect("list sessions")
                .into_iter()
                .map(|summary| summary.session_id)
                .collect()
        }

        async fn member_message_count(&self) -> usize {
            use meerkat_core::service::SessionService;

            self.sessions
                .read(&self.member_session)
                .await
                .expect("read the member's session")
                .state
                .message_count
        }

        /// The member's message count once it reaches `expected`, or what it
        /// is after [`HOSTED_FIRE_RUN_WINDOW`]: the read can trail the run's
        /// events.
        async fn member_message_count_reaching(&self, expected: usize) -> usize {
            let deadline = tokio::time::Instant::now() + HOSTED_FIRE_RUN_WINDOW;
            loop {
                let count = self.member_message_count().await;
                if count == expected || tokio::time::Instant::now() >= deadline {
                    return count;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }

        /// Schedule one fire of `kind`'s target due in a second, let the
        /// schedule host claim and deliver it, and follow its occurrence to a
        /// terminal phase or [`HOSTED_FIRE_TERMINAL_WAIT`]. A fire to the
        /// member is then followed until a run it started ends, or
        /// [`HOSTED_FIRE_RUN_WINDOW`] shows none started.
        async fn fire(&self, kind: ScheduledTargetKind) -> HostedFireOutcome {
            use futures::StreamExt;
            use meerkat_core::service::SessionService;
            use std::sync::atomic::Ordering;

            let target = self.target(kind).await;
            let handle = self.runtime.mob_handle();
            let sessions_before = self.session_ids().await;
            let member_messages_before = self.member_message_count().await;
            let mut probe = match kind {
                ScheduledTargetKind::MaterializedSession => None,
                _ => Some(
                    handle
                        .subscribe_agent_events(&self.member)
                        .await
                        .expect("probe the member's events"),
                ),
            };
            let llm_baseline = self.llm_calls.load(Ordering::SeqCst);
            let ingress_baseline = self.ingress_checks.load(Ordering::SeqCst);
            let schedule = self
                .schedules
                .create(CreateScheduleRequest {
                    name: Some(format!("{kind:?}")),
                    description: None,
                    trigger: TriggerSpec::Once {
                        due_at_utc: chrono::Utc::now() + chrono::Duration::seconds(1),
                    },
                    target,
                    misfire_policy: meerkat::MisfirePolicy::default(),
                    overlap_policy: meerkat::OverlapPolicy::default(),
                    missing_target_policy: meerkat::MissingTargetPolicy::default(),
                    labels: BTreeMap::new(),
                    planning_horizon_days: None,
                    planning_horizon_occurrences: None,
                })
                .await
                .expect("create the schedule");
            let deadline = tokio::time::Instant::now() + HOSTED_FIRE_TERMINAL_WAIT;
            let occurrence = loop {
                let occurrence = self
                    .schedules
                    .list_occurrences(&schedule.schedule_id)
                    .await
                    .expect("list occurrences")
                    .into_iter()
                    .next();
                let terminal = occurrence.as_ref().is_some_and(|occurrence| {
                    matches!(
                        occurrence.phase,
                        OccurrencePhase::Completed
                            | OccurrencePhase::Skipped
                            | OccurrencePhase::Misfired
                            | OccurrencePhase::Superseded
                            | OccurrencePhase::DeliveryFailed
                    )
                });
                if terminal || tokio::time::Instant::now() >= deadline {
                    break occurrence;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            };
            let mut member_events = Vec::new();
            let mut run_failure = None;
            if let Some(probe) = probe.as_mut() {
                let _ = tokio::time::timeout(HOSTED_FIRE_RUN_WINDOW, async {
                    while let Some(event) = probe.next().await {
                        member_events.push(
                            meerkat_core::event::agent_event_type(&event.payload).to_string(),
                        );
                        match event.payload {
                            meerkat_core::event::AgentEvent::RunCompleted { .. } => break,
                            meerkat_core::event::AgentEvent::RunFailed { error_report, .. } => {
                                run_failure = Some(error_report);
                                break;
                            }
                            _ => {}
                        }
                    }
                })
                .await;
            }
            drop(probe);
            let mut new_sessions = Vec::new();
            for session_id in self.session_ids().await {
                if sessions_before.contains(&session_id) {
                    continue;
                }
                let kinds = self
                    .sessions
                    .load_authoritative_session(&session_id)
                    .await
                    .expect("load the new session")
                    .expect("the new session exists")
                    .messages()
                    .iter()
                    .map(message_kind)
                    .collect();
                let view = self
                    .sessions
                    .read(&session_id)
                    .await
                    .expect("read the new session");
                new_sessions.push((session_id, kinds, view.state.last_assistant_text));
            }
            let bound_session = match self
                .schedules
                .get(&schedule.schedule_id)
                .await
                .expect("read the schedule")
                .target
            {
                TargetBinding::Session(binding) => binding.resolved_session_id().cloned(),
                _ => None,
            };
            HostedFireOutcome {
                schedule_id: schedule.schedule_id,
                occurrence_id: occurrence
                    .as_ref()
                    .map(|occurrence| occurrence.occurrence_id.clone()),
                occurrence_session: occurrence.as_ref().map(Occurrence::materialized_session_id),
                phase: occurrence.as_ref().map(|occurrence| occurrence.phase),
                failure_class: occurrence
                    .as_ref()
                    .and_then(|occurrence| occurrence.failure_class),
                failure_detail: occurrence
                    .as_ref()
                    .and_then(|occurrence| occurrence.failure_detail.clone()),
                bound_session,
                new_sessions,
                member_events,
                run_failure,
                member_session_after: handle.resolve_bridge_session_id(&self.member).await,
                member_messages: (member_messages_before, self.member_message_count().await),
                llm_calls: self.llm_calls.load(Ordering::SeqCst) - llm_baseline,
                ingress_checks: self.ingress_checks.load(Ordering::SeqCst) - ingress_baseline,
            }
        }

        async fn shutdown(self) {
            self.host.shutdown().await;
            self.runtime.shutdown().await;
        }
    }

    /// The refusal Core gives a governed runtime's input that carries no
    /// input authority association.
    const NATIVE_ADMISSION_REFUSAL: &str =
        "Input validation failed: native work authority association is unavailable or mismatched";

    /// The schedule host's member fires: a mob target naming the member, and
    /// the member's `mob_member:` identity, which Meta delivers through the
    /// same internal work door. On a runtime built with
    /// `native_grant_work_configuration` each fails at the fire: the member's
    /// session refuses the internal work at native admission, so the
    /// occurrence ends `DeliveryFailed` (`RuntimeRejected`), no run starts,
    /// no provider call is made, and the member keeps its session and
    /// transcript. Without that configuration each runs the member's turn
    /// and completes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_governed_members_identity_fire_fails_like_its_mob_target_fire() {
        let kinds = [
            ScheduledTargetKind::MobMember,
            ScheduledTargetKind::MemberIdentity,
        ];
        let ungoverned = HostedScheduleFixture::new(false).await;
        for kind in kinds {
            let outcome = ungoverned.fire(kind).await;
            assert_eq!(
                outcome.phase,
                Some(OccurrencePhase::Completed),
                "{kind:?}: {outcome:#?}"
            );
            assert_eq!(outcome.failure_class, None, "{kind:?}");
            assert_eq!(outcome.failure_detail, None, "{kind:?}");
            assert_eq!(
                outcome.member_events.first().map(String::as_str),
                Some("run_started"),
                "{kind:?}: {outcome:#?}"
            );
            assert_eq!(
                outcome.member_events.last().map(String::as_str),
                Some("run_completed"),
                "{kind:?}: {outcome:#?}"
            );
            assert!(outcome.run_failure.is_none(), "{kind:?}: {outcome:#?}");
            assert_eq!(outcome.llm_calls, 1, "{kind:?} runs one turn");
            assert_eq!(outcome.ingress_checks, 0, "{kind:?}");
            assert!(outcome.new_sessions.is_empty(), "{kind:?}: {outcome:#?}");
            assert_eq!(
                outcome.member_session_after.as_ref(),
                Some(&ungoverned.member_session),
                "{kind:?} runs in the member's own session"
            );
            let expected = outcome.member_messages.0 + 2;
            assert_eq!(
                ungoverned.member_message_count_reaching(expected).await,
                expected,
                "{kind:?} adds the prompt and the reply: {outcome:#?}"
            );
        }
        ungoverned.shutdown().await;

        let governed = HostedScheduleFixture::new(true).await;
        let refusal = format!(
            "internal schedule delivery failed (member scheduled-worker): member session {} did \
             not admit the input: {NATIVE_ADMISSION_REFUSAL}",
            governed.member_session
        );
        for kind in kinds {
            let outcome = governed.fire(kind).await;
            assert_eq!(
                outcome.phase,
                Some(OccurrencePhase::DeliveryFailed),
                "{kind:?}: {outcome:#?}"
            );
            assert_eq!(
                outcome.failure_class,
                Some(meerkat::OccurrenceFailureClass::RuntimeRejected),
                "{kind:?}"
            );
            assert_eq!(
                outcome.failure_detail.as_deref(),
                Some(refusal.as_str()),
                "{kind:?}"
            );
            assert!(
                outcome.member_events.is_empty(),
                "{kind:?} starts no run: {outcome:#?}"
            );
            assert!(outcome.run_failure.is_none(), "{kind:?}");
            assert_eq!(outcome.llm_calls, 0, "{kind:?} runs no turn");
            assert_eq!(
                outcome.ingress_checks, 0,
                "{kind:?} is refused before the host's ingress check is asked"
            );
            assert!(outcome.new_sessions.is_empty(), "{kind:?}: {outcome:#?}");
            assert_eq!(
                outcome.member_session_after.as_ref(),
                Some(&governed.member_session),
                "{kind:?}"
            );
            assert_eq!(
                outcome.member_messages.1, outcome.member_messages.0,
                "{kind:?} leaves the member's transcript unchanged"
            );
        }
        governed.shutdown().await;
    }

    /// A session target naming a mob member's session reaches it through
    /// the schedule host's session host, which submits the prompt as plain
    /// runtime input. On a runtime built with
    /// `native_grant_work_configuration` Core refuses that input at
    /// admission, and again on the host's exact redrive, so the occurrence
    /// ends `DeliveryFailed` classed `TransportError`; no run starts, no
    /// provider call is made, and the member keeps its session and
    /// transcript. Without that configuration the fire runs the member's
    /// turn and completes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_governed_members_session_target_fire_does_not_run_and_an_ungoverned_one_does() {
        let ungoverned = HostedScheduleFixture::new(false).await;
        let outcome = ungoverned.fire(ScheduledTargetKind::MemberSession).await;
        assert_eq!(
            outcome.phase,
            Some(OccurrencePhase::Completed),
            "{outcome:#?}"
        );
        assert_eq!(outcome.failure_class, None);
        assert_eq!(outcome.failure_detail, None);
        assert_eq!(
            outcome.member_events.first().map(String::as_str),
            Some("run_started"),
            "{outcome:#?}"
        );
        assert_eq!(
            outcome.member_events.last().map(String::as_str),
            Some("run_completed"),
            "{outcome:#?}"
        );
        assert!(outcome.run_failure.is_none(), "{outcome:#?}");
        assert_eq!(outcome.llm_calls, 1, "the ungoverned fire runs one turn");
        assert_eq!(outcome.ingress_checks, 0);
        assert!(outcome.new_sessions.is_empty(), "{outcome:#?}");
        assert_eq!(
            outcome.bound_session.as_ref(),
            Some(&ungoverned.member_session)
        );
        assert_eq!(
            outcome.member_session_after.as_ref(),
            Some(&ungoverned.member_session)
        );
        let expected = outcome.member_messages.0 + 2;
        assert_eq!(
            ungoverned.member_message_count_reaching(expected).await,
            expected,
            "the fire adds the prompt and the reply: {outcome:#?}"
        );
        ungoverned.shutdown().await;

        let governed = HostedScheduleFixture::new(true).await;
        let outcome = governed.fire(ScheduledTargetKind::MemberSession).await;
        let occurrence = outcome
            .occurrence_id
            .clone()
            .expect("the fire's occurrence");
        assert_eq!(
            outcome.phase,
            Some(OccurrencePhase::DeliveryFailed),
            "{outcome:#?}"
        );
        assert_eq!(
            outcome.failure_class,
            Some(meerkat::OccurrenceFailureClass::TransportError)
        );
        assert_eq!(
            outcome.failure_detail,
            Some(format!(
                "internal error: runtime admission failed before any durable binding for \
                 stable key schedule:{}:occurrence:{occurrence} \
                 ({NATIVE_ADMISSION_REFUSAL}; redrive: {NATIVE_ADMISSION_REFUSAL})",
                outcome.schedule_id
            ))
        );
        assert!(
            outcome.member_events.is_empty(),
            "no run starts: {outcome:#?}"
        );
        assert!(outcome.run_failure.is_none());
        assert_eq!(outcome.llm_calls, 0, "the governed fire runs no turn");
        assert_eq!(
            outcome.ingress_checks, 0,
            "refused before the host's ingress check is asked"
        );
        assert!(outcome.new_sessions.is_empty(), "{outcome:#?}");
        assert_eq!(
            outcome.member_session_after.as_ref(),
            Some(&governed.member_session)
        );
        assert_eq!(
            outcome.member_messages.1, outcome.member_messages.0,
            "the member's transcript is unchanged"
        );
        governed.shutdown().await;
    }

    /// A session target that materializes a session at the fire. On a
    /// runtime built with `native_grant_work_configuration` the fire fails
    /// late, after materializing: the schedule host materializes the
    /// session (under the occurrence's session id) and binds it to the
    /// schedule, then Core refuses the prompt at admission, and again on
    /// the host's exact redrive, so the occurrence ends `DeliveryFailed`
    /// classed `TransportError`. The materialized session stays behind
    /// holding only its system prompt. No event probe watches that session,
    /// so the evidence that no run started is its system-only transcript
    /// and the absence of any provider call.
    ///
    /// Without that configuration the fire materializes the session, runs
    /// its turn and completes. Before Meerkat 0.9.3 the occurrence stayed
    /// `Dispatching` after the turn ran: the first fire of a
    /// materialize-on-demand target never completed.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_governed_materialized_session_fire_materializes_then_fails_without_running() {
        let ungoverned = HostedScheduleFixture::new(false).await;
        let outcome = ungoverned
            .fire(ScheduledTargetKind::MaterializedSession)
            .await;
        let session = outcome
            .occurrence_session
            .clone()
            .expect("the fire's occurrence");
        // Meerkat 0.9.3: the first materialize-on-demand fire completes.
        assert_eq!(
            outcome.phase,
            Some(OccurrencePhase::Completed),
            "{outcome:#?}"
        );
        assert_eq!(outcome.failure_class, None);
        assert_eq!(outcome.failure_detail, None);
        assert_eq!(outcome.bound_session.as_ref(), Some(&session));
        assert_eq!(
            outcome.new_sessions,
            vec![(
                session,
                vec!["system", "user", "assistant"],
                Some("done".to_string())
            )],
            "the materialized session runs its turn: {outcome:#?}"
        );
        assert_eq!(outcome.llm_calls, 1, "the ungoverned fire runs one turn");
        assert_eq!(outcome.ingress_checks, 0);
        assert_eq!(
            outcome.member_messages.1, outcome.member_messages.0,
            "the member is not addressed"
        );
        ungoverned.shutdown().await;

        let governed = HostedScheduleFixture::new(true).await;
        let outcome = governed
            .fire(ScheduledTargetKind::MaterializedSession)
            .await;
        let occurrence = outcome
            .occurrence_id
            .clone()
            .expect("the fire's occurrence");
        let session = outcome
            .occurrence_session
            .clone()
            .expect("the fire's occurrence");
        assert_eq!(
            outcome.phase,
            Some(OccurrencePhase::DeliveryFailed),
            "{outcome:#?}"
        );
        assert_eq!(
            outcome.failure_class,
            Some(meerkat::OccurrenceFailureClass::TransportError)
        );
        assert_eq!(
            outcome.failure_detail,
            Some(format!(
                "internal error: runtime admission failed before any durable binding for \
                 stable key schedule:{}:occurrence:{occurrence} \
                 ({NATIVE_ADMISSION_REFUSAL}; redrive: {NATIVE_ADMISSION_REFUSAL})",
                outcome.schedule_id
            ))
        );
        assert_eq!(
            outcome.bound_session.as_ref(),
            Some(&session),
            "the materialized session is bound to the schedule"
        );
        assert_eq!(
            outcome.new_sessions,
            vec![(session, vec!["system"], None)],
            "the session is materialized and holds only its system prompt: {outcome:#?}"
        );
        assert_eq!(outcome.llm_calls, 0, "the governed fire runs no turn");
        assert_eq!(
            outcome.ingress_checks, 0,
            "refused before the host's ingress check is asked"
        );
        assert_eq!(
            outcome.member_messages.1, outcome.member_messages.0,
            "the member is not addressed"
        );
        governed.shutdown().await;
    }

    /// What one scheduled fire to an identity-first member did on the
    /// identity lane: the schedule host's identity runtime dispatches it.
    #[derive(Debug)]
    struct IdentityFireOutcome {
        /// The receipt detail of a dispatch, or the schedule domain error.
        dispatch: Result<Option<String>, String>,
        terminal_phase: Option<OccurrencePhase>,
        terminal_reason: Option<meerkat::DeliveryFailureReason>,
        terminal_detail: Option<String>,
        /// The identity's lifecycle state, mob member count and session
        /// before and after the fire.
        state: (
            crate::identity_first::IdentityLifecycleState,
            crate::identity_first::IdentityLifecycleState,
        ),
        members: (usize, usize),
        session: (Option<SessionId>, Option<SessionId>),
        /// Core's materialization phase of the identity's member before and
        /// after the fire: a seated Dormant member reads `Active` and is
        /// listed, so only this phase tells it from a live one.
        phase: (
            Option<meerkat_mob::machines::mob_machine::MemberMaterializationPhase>,
            Option<meerkat_mob::machines::mob_machine::MemberMaterializationPhase>,
        ),
        /// The identity's session after the fire: message count and last
        /// assistant text.
        transcript_after: Option<(usize, Option<String>)>,
        /// The member's agent events after the fire, when it was live before.
        member_events: Vec<String>,
        run_failure: Option<meerkat_core::event::AgentErrorReport>,
        /// Provider calls the fire caused.
        llm_calls: usize,
        /// Native ingress checks the governed composition was asked.
        ingress_checks: usize,
    }

    /// Fire one due schedule whose target is an identity-first member's mob
    /// target through [`InternalDeliveryScheduleMobHost`] with the runtime's
    /// identity runtime, as the gateway composes it, on a runtime built with
    /// or without `native_grant_work_configuration` (the composition
    /// [`scheduled_member_fire`] uses). The roster seats the identity Dormant:
    /// it is a member that reads active, and nothing is built until something
    /// materializes it; `dormant` keeps it so up to the fire.
    async fn scheduled_identity_fire(governed: bool, dormant: bool) -> IdentityFireOutcome {
        use crate::identity_first::{
            AgentIdentity, ContinuityStore, IdentityFirstRuntimeContext, LocalContinuityStore,
        };
        use crate::unified_runtime::held_identity_test_support as support;
        use futures::StreamExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let temp_dir = tempfile::tempdir().expect("temp dir");
        let llm_calls = Arc::new(AtomicUsize::new(0));
        let ingress_checks = Arc::new(AtomicUsize::new(0));
        let mob_id = format!(
            "schedule-identity-{}-{}",
            if governed { "on" } else { "off" },
            uuid::Uuid::new_v4().simple()
        );
        let mut builder = crate::UnifiedRuntime::builder()
            .definition(scheduled_worker_definition(&mob_id))
            .meerkat_config(scheduled_fire_config())
            .persistent_state(temp_dir.path().join("state"))
            .default_llm_client(Arc::new(CountingLlmClient {
                calls: llm_calls.clone(),
            }));
        if governed {
            builder = builder
                .native_grant_work_configuration(counting_governed_configuration(
                    ingress_checks.clone(),
                ))
                .member_runtime_registration_hook(Arc::new(support::SelectingHook))
                .tool_consequence_policy_registry(host_policy_registry());
        }
        let mut runtime = builder.build().await.expect("build runtime");
        let identity = AgentIdentity::parse("scheduled-identity").expect("identity");
        let roster = vec![support::member(&identity)];
        let continuity: Arc<dyn ContinuityStore> =
            Arc::new(LocalContinuityStore::in_memory().expect("continuity store"));
        let identity_runtime = support::identity_runtime(&runtime, continuity, &mob_id);
        runtime.install_identity_first_context(Arc::new(
            IdentityFirstRuntimeContext::new_with_lazy_materialization(
                Arc::clone(&identity_runtime),
                Arc::new(support::Roster(roster.clone())),
                None,
                None,
                Some(runtime.mob_handle().definition().clone()),
                true,
            ),
        ));
        runtime
            .bootstrap_installed_identity_first_context(&roster)
            .await
            .expect("register the roster");
        if !dormant {
            identity_runtime
                .materialize(&identity)
                .await
                .expect("materialize the identity");
        }
        let handle = runtime.mob_handle();
        let member = crate::member_comms_id::roster_member_id_for_identity(identity.as_str());
        let status_before = identity_runtime
            .status(&identity)
            .await
            .expect("identity status");
        let members_before = handle.list_members().await.len();
        let phase_before = handle.member_materialization_for_test(&member);
        let mut probe = if dormant {
            None
        } else {
            Some(
                handle
                    .subscribe_agent_events(&member)
                    .await
                    .expect("probe the member's events"),
            )
        };
        let llm_baseline = llm_calls.load(Ordering::SeqCst);
        let ingress_baseline = ingress_checks.load(Ordering::SeqCst);

        let binding = MobTargetBinding::Member {
            mob_id: mob_id.clone(),
            member_id: member.to_string(),
            action: ScheduledMobAction::Send {
                content: meerkat_core::ContentInput::Text("run the scheduled check".to_string()),
                render_metadata: None,
            },
        };
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("governed-identity-fire".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::Mob(Box::new(binding.clone())),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("schedule");
        let occurrence = Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("occurrence");
        let host = InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: handle.clone(),
                identity_runtime: runtime.identity_runtime_ref().cloned(),
                fires: None,
            },
        };
        let (dispatch_result, terminal) = match host
            .deliver_mob_target(
                &occurrence,
                &meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence),
                &binding,
            )
            .await
        {
            Ok(dispatch) => {
                let detail = dispatch.receipt.detail.clone();
                let terminal = dispatch.completion.await.expect("delivery terminal");
                (Ok(detail), Some(terminal))
            }
            Err(error) => (Err(error.to_string()), None),
        };
        let mut member_events = Vec::new();
        let mut run_failure = None;
        match probe.as_mut() {
            Some(probe) => {
                let _ = tokio::time::timeout(Duration::from_secs(5), async {
                    while let Some(event) = probe.next().await {
                        member_events.push(
                            meerkat_core::event::agent_event_type(&event.payload).to_string(),
                        );
                        match event.payload {
                            meerkat_core::event::AgentEvent::RunCompleted { .. } => break,
                            meerkat_core::event::AgentEvent::RunFailed { error_report, .. } => {
                                run_failure = Some(error_report);
                                break;
                            }
                            _ => {}
                        }
                    }
                })
                .await;
            }
            // No member to probe before the fire: give a run it started the
            // same window to reach the provider.
            None => tokio::time::sleep(Duration::from_secs(5)).await,
        }
        drop(probe);
        let status_after = identity_runtime
            .status(&identity)
            .await
            .expect("identity status");
        // The session read can trail a run's events: after a provider call,
        // wait (bounded) for the reply to reach it.
        let ran = llm_calls.load(Ordering::SeqCst) > llm_baseline;
        let mut transcript_after = None;
        if let (Some(session), Some(sessions)) = (
            status_after.session_id.as_ref(),
            runtime.mob_runtime().session_service(),
        ) {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                transcript_after = sessions
                    .read(session)
                    .await
                    .ok()
                    .map(|view| (view.state.message_count, view.state.last_assistant_text));
                let settled = transcript_after
                    .as_ref()
                    .is_some_and(|(_, reply)| reply.is_some());
                if !ran || settled || tokio::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        let outcome = IdentityFireOutcome {
            dispatch: dispatch_result,
            terminal_phase: terminal.as_ref().map(|terminal| terminal.phase),
            terminal_reason: terminal
                .as_ref()
                .and_then(|terminal| terminal.delivery_failure_reason),
            terminal_detail: terminal.and_then(|terminal| terminal.detail),
            state: (status_before.state, status_after.state),
            members: (members_before, handle.list_members().await.len()),
            session: (status_before.session_id, status_after.session_id),
            phase: (
                phase_before,
                handle.member_materialization_for_test(&member),
            ),
            transcript_after,
            member_events,
            run_failure,
            llm_calls: llm_calls.load(Ordering::SeqCst) - llm_baseline,
            ingress_checks: ingress_checks.load(Ordering::SeqCst) - ingress_baseline,
        };
        drop(host);
        runtime.shutdown().await;
        outcome
    }

    /// The gateway hands the schedule host the runtime's identity runtime,
    /// so a fire to a durable identity's member takes the identity lane
    /// (the identity runtime's dispatch, through its session bridge), not
    /// the plain internal work door. On a runtime built with
    /// `native_grant_work_configuration` that lane meets the same refusal:
    /// the occurrence ends `DeliveryFailed` (`RuntimeRejected`) at the fire,
    /// no run starts and no provider call is made. A dormant identity is a
    /// member of Core's mob seated Dormant (materialized on first use): it is
    /// listed and reads active on the session its seat named, with nothing
    /// built, so only Core's materialization phase tells it from a live one.
    /// The fire materializes it first, creating that session, and it stays
    /// live. The identity here was never embodied, so its session is fresh
    /// and holds only its system prompt; no probe watches a member that is
    /// not materialized before the fire, so its no-run evidence is that
    /// system-only transcript and the absence of provider calls. Without
    /// that configuration an active and a dormant identity both run the
    /// turn.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_governed_identity_lane_fire_does_not_run_and_materializes_a_dormant_identity_first()
    {
        use crate::identity_first::IdentityLifecycleState::Active;
        use meerkat_mob::machines::mob_machine::MemberMaterializationPhase as Phase;

        for dormant in [false, true] {
            let before = if dormant { Phase::Dormant } else { Phase::Live };
            let ungoverned = scheduled_identity_fire(false, dormant).await;
            assert_eq!(ungoverned.dispatch, Ok(None), "{ungoverned:#?}");
            assert_eq!(
                ungoverned.terminal_phase,
                Some(OccurrencePhase::Completed),
                "{ungoverned:#?}"
            );
            assert_eq!(ungoverned.terminal_reason, None);
            assert_eq!(ungoverned.terminal_detail, None);
            // A seated Dormant member is a member that reads active.
            assert_eq!(ungoverned.state, (Active, Active));
            assert_eq!(ungoverned.members, (1, 1));
            assert_eq!(
                ungoverned.phase,
                (Some(before), Some(Phase::Live)),
                "the fire materializes a dormant identity: {ungoverned:#?}"
            );
            assert!(ungoverned.session.1.is_some(), "{ungoverned:#?}");
            assert_eq!(ungoverned.session.0, ungoverned.session.1);
            if !dormant {
                assert_eq!(
                    ungoverned.member_events.first().map(String::as_str),
                    Some("run_started"),
                    "{ungoverned:#?}"
                );
                assert_eq!(
                    ungoverned.member_events.last().map(String::as_str),
                    Some("run_completed"),
                    "{ungoverned:#?}"
                );
            }
            assert_eq!(
                ungoverned.transcript_after,
                Some((3, Some("done".to_string()))),
                "the ungoverned fire runs one turn: {ungoverned:#?}"
            );
            assert!(ungoverned.run_failure.is_none());
            assert_eq!(ungoverned.llm_calls, 1);
            assert_eq!(ungoverned.ingress_checks, 0);

            let governed = scheduled_identity_fire(true, dormant).await;
            let session = governed
                .session
                .1
                .clone()
                .expect("the identity has a session after the fire");
            assert_eq!(governed.dispatch, Ok(None), "{governed:#?}");
            assert_eq!(
                governed.terminal_phase,
                Some(OccurrencePhase::DeliveryFailed),
                "{governed:#?}"
            );
            assert_eq!(
                governed.terminal_reason,
                Some(meerkat::DeliveryFailureReason::RuntimeRejected)
            );
            assert_eq!(
                governed.terminal_detail,
                Some(format!(
                    "identity schedule delivery failed (member scheduled-identity): internal: \
                     bridge deliver: session bridge mob error: session bridge mob error: member \
                     session {session} did not admit the input: {NATIVE_ADMISSION_REFUSAL}"
                ))
            );
            assert_eq!(
                (governed.state, governed.members, governed.session.0.clone()),
                ((Active, Active), (1, 1), Some(session)),
                "the identity keeps its member and its session"
            );
            assert_eq!(
                governed.phase,
                (Some(before), Some(Phase::Live)),
                "a dormant identity is materialized before the refusal: {governed:#?}"
            );
            assert_eq!(
                governed.transcript_after,
                Some((1, None)),
                "the session holds only its system prompt: {governed:#?}"
            );
            if !dormant {
                assert!(
                    governed.member_events.is_empty(),
                    "no run starts: {governed:#?}"
                );
            }
            assert!(governed.run_failure.is_none());
            assert_eq!(governed.llm_calls, 0, "the governed fire runs no turn");
            assert_eq!(
                governed.ingress_checks, 0,
                "refused before the host's ingress check is asked"
            );
        }
    }

    // -----------------------------------------------------------------------
    // A Rust host's runnables, and mob announcement sources' runners
    // -----------------------------------------------------------------------

    /// A runnable that keeps every invocation it is handed.
    #[derive(Default)]
    struct RecordingRunnable {
        invocations: std::sync::Mutex<Vec<HostRunnableInvocation>>,
    }

    impl RecordingRunnable {
        fn handed(&self) -> Vec<HostRunnableInvocation> {
            self.invocations.lock().expect("invocations lock").clone()
        }
    }

    #[async_trait]
    impl HostRunnable for RecordingRunnable {
        async fn run(
            &self,
            invocation: HostRunnableInvocation,
        ) -> Result<HostRunnableOutcome, HostRunnableError> {
            self.invocations
                .lock()
                .expect("invocations lock")
                .push(invocation);
            Ok(HostRunnableOutcome::completed())
        }
    }

    /// The whole schedule a `meerkat_schedule_get` of `schedule_id` through
    /// `gate` answers the turn of the session `caller`.
    async fn read_through_the_gate(
        gate: &crate::console_schedules::ConsoleScheduleToolGate,
        schedule_id: &str,
        caller: &SessionId,
    ) -> Value {
        let args = RawValue::from_string(json!({ "schedule_id": schedule_id }).to_string())
            .expect("the read's arguments");
        let outcome = gate
            .dispatch_with_context(
                ToolCallView {
                    id: "read-through-the-gate",
                    name: "meerkat_schedule_get",
                    args: &args,
                },
                &turn_of(caller),
            )
            .await
            .unwrap_or_else(|error| panic!("the read is taken: {error}"));
        assert!(
            !outcome.result.is_error,
            "the read answers the schedule: {}",
            outcome.result.text_content()
        );
        serde_json::from_str(&outcome.result.text_content()).expect("the read answers JSON")
    }

    /// WHAT A SCHEDULE'S WAKES READ IS SHOWN TO THE MEMBER ITS TARGET NAMES AND
    /// TO NO OTHER MEMBER. The schedule tool gate asks its audience whether a
    /// schedule's target names the calling agent, and this registry answers
    /// for a member target, for an identity target and for a session target.
    /// Through the gate over the schedule tools, with this registry as its
    /// audience and a mob of two members: the member a schedule's target
    /// names reads the list of what its wakes read; the other member, which
    /// is shown the same schedule, reads it with no `read_at_wake` member at
    /// all and otherwise as the named member reads it.
    #[tokio::test]
    async fn the_wake_reads_of_a_schedule_are_shown_to_the_member_its_target_names_and_to_no_other()
    {
        let fixture = HostedScheduleFixture::new(false).await;
        let other = meerkat_mob::ids::AgentIdentity::from("other-worker");
        fixture
            .runtime
            .spawn_many(vec![meerkat_mob::SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("worker"),
                other.clone(),
            )])
            .await
            .expect("spawn the other member");
        let other_session = fixture
            .runtime
            .mob_handle()
            .resolve_bridge_session_id(&other)
            .await
            .expect("the other member has a session");
        let mob_state = fixture.runtime.mob_runtime().agent_mob_mcp_state();
        assert!(
            mob_state.is_some(),
            "the fixture's runtime holds the mob state the registry adopts"
        );
        let registry = ScheduleMobTargetRegistry::default();
        registry.set_mob_state(mob_state.clone());
        let gate = crate::console_schedules::ConsoleScheduleToolGate::new(
            Arc::new(InnerScheduleToolDispatcher::new(fixture.schedules.clone())),
            fixture.schedules.clone(),
        )
        .with_audience(Arc::new(registry));
        let wake_reads = json!([
            { "kind": "work_item", "id": "made-up-item" },
            { "kind": "file", "path": "made-up/notes.md" }
        ]);

        for (arm, kind) in [
            ("a member target", ScheduledTargetKind::MobMember),
            ("an identity target", ScheduledTargetKind::MemberIdentity),
            ("a session target", ScheduledTargetKind::MemberSession),
        ] {
            let schedule = fixture
                .schedules
                .create_with_options(
                    CreateScheduleRequest {
                        name: None,
                        description: None,
                        trigger: TriggerSpec::Once {
                            due_at_utc: chrono::Utc::now() + chrono::Duration::days(1),
                        },
                        target: fixture.target(kind).await,
                        misfire_policy: meerkat::MisfirePolicy::default(),
                        overlap_policy: meerkat::OverlapPolicy::default(),
                        missing_target_policy: meerkat::MissingTargetPolicy::default(),
                        labels: BTreeMap::new(),
                        planning_horizon_days: Some(1),
                        planning_horizon_occurrences: Some(1),
                    },
                    &meerkat::ScheduleDefinitionOptions::default().with_read_at_wake(vec![
                        meerkat::ScheduleWakeReference::work_item("made-up-item"),
                        meerkat::ScheduleWakeReference::file("made-up/notes.md"),
                    ]),
                )
                .await
                .unwrap_or_else(|error| panic!("{arm}: the schedule is created: {error}"));
            let schedule_id = schedule.schedule_id.to_string();

            // The fixture's schedule host plans the new schedule at a tick
            // of its own, which moves the schedule's planning facts (its
            // next occurrence's ordinal, its planning cursor). The two
            // members' reads are compared where no such write landed
            // between them: the named member reads the same schedule before
            // and after the other member's read.
            let mut settled = None;
            for _ in 0..5 {
                let before =
                    read_through_the_gate(&gate, &schedule_id, &fixture.member_session).await;
                let other = read_through_the_gate(&gate, &schedule_id, &other_session).await;
                let after =
                    read_through_the_gate(&gate, &schedule_id, &fixture.member_session).await;
                if before == after {
                    settled = Some((before, other));
                    break;
                }
            }
            let (by_the_named, by_the_other) = settled.unwrap_or_else(|| {
                panic!("{arm}: the schedule kept changing between the two members' reads")
            });
            assert_eq!(
                by_the_named["read_at_wake"], wake_reads,
                "{arm}: the member the target names reads the list: {by_the_named}"
            );

            assert!(
                by_the_other.get("read_at_wake").is_none(),
                "{arm}: another member that is shown the schedule reads no read_at_wake member: \
                 {by_the_other}"
            );
            let mut without_the_list = by_the_named.clone();
            without_the_list
                .as_object_mut()
                .expect("the read answers an object")
                .remove("read_at_wake");
            assert_eq!(
                by_the_other, without_the_list,
                "{arm}: the other member reads the schedule otherwise as the named member does"
            );
        }
    }

    /// A Rust host's runnables (what `GatewayHostComposition::host_runnables`
    /// hands init) register beside the SDK's callback runnables, and a fire
    /// hands one Core's invocation unchanged: its occurrence, schedule,
    /// trigger time, params and delivery idempotency key are the ones Core
    /// built. A callback runnable's name taken again, or the steward's
    /// reserved one, is refused.
    #[tokio::test]
    async fn a_rust_host_runnable_is_registered_beside_the_callback_runnables() {
        let bridge = ScriptedCallbackBridge::new(Ok(Value::Null));
        let collector = Arc::new(RecordingRunnable::default());
        let host = gateway_runnable_host_with(
            None,
            Some((
                Arc::clone(&bridge) as Arc<dyn CallbackBridge>,
                vec![runnable_name("digest")],
            )),
            vec![(
                runnable_name("inbox-collector"),
                Arc::clone(&collector) as Arc<dyn HostRunnable>,
            )],
        )
        .expect("compose runnable host")
        .expect("runnables registered");
        assert_eq!(
            host.probe_runnable(&runnable_name("digest")),
            meerkat::RunnableProbe::Registered
        );
        assert_eq!(
            host.probe_runnable(&runnable_name("inbox-collector")),
            meerkat::RunnableProbe::Registered
        );
        let mut invocation = callback_invocation(
            "inbox-collector",
            Some(r#"{"mob_id":"payments","source_id":"inbox"}"#),
        );
        invocation.delivery_idempotency_key = format!(
            "schedule:{}:occurrence:{}",
            invocation.schedule_id, invocation.occurrence_id
        );
        host.run_occurrence(invocation.clone())
            .await
            .expect("the host's runnable completes the occurrence");
        let handed = collector.handed();
        assert_eq!(handed.len(), 1);
        let handed = &handed[0];
        assert_eq!(handed.occurrence_id, invocation.occurrence_id);
        assert_eq!(handed.schedule_id, invocation.schedule_id);
        assert_eq!(
            handed.delivery_idempotency_key, invocation.delivery_idempotency_key,
            "Core's delivery idempotency key reaches the runnable unchanged"
        );
        assert_eq!(handed.runnable, invocation.runnable);
        assert_eq!(handed.trigger_time, invocation.trigger_time);
        assert_eq!(
            handed.params.as_deref().map(RawValue::get),
            invocation.params.as_deref().map(RawValue::get)
        );
        assert!(
            bridge.calls.lock().expect("calls lock").is_empty(),
            "a host runnable's fire never reaches the callback bridge"
        );
        for taken in ["digest", STEWARD_DREAM_RUNNABLE] {
            let refused = gateway_runnable_host_with(
                None,
                Some((
                    Arc::clone(&bridge) as Arc<dyn CallbackBridge>,
                    vec![runnable_name("digest")],
                )),
                vec![(
                    runnable_name(taken),
                    Arc::clone(&collector) as Arc<dyn HostRunnable>,
                )],
            );
            assert!(refused.is_err(), "{taken} refuses the composition");
        }
    }

    /// A source's runner fires on a governed gateway: the schedule host runs
    /// the collector's host runnable with the source it collects and Core's
    /// delivery identity for the occurrence, where the same runtime refuses
    /// a scheduled fire to a member. Collecting is host work, not member
    /// admission.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_declared_source_runner_fires_on_a_governed_gateway() {
        use crate::mob_announcements::AnnouncementStore as _;

        let collector = Arc::new(RecordingRunnable::default());
        let runnables = gateway_runnable_host_with(
            None,
            None,
            vec![(
                runnable_name("inbox-collector"),
                Arc::clone(&collector) as Arc<dyn HostRunnable>,
            )],
        )
        .expect("compose runnable host");
        let governed = HostedScheduleFixture::with_runnables(true, runnables).await;

        let sources = tempfile::tempdir().expect("sources dir");
        let store = crate::mob_announcements::SqliteAnnouncementStore::open(
            sources.path().join("mob_announcements.sqlite3"),
        )
        .expect("announcement store");
        let put: crate::mob_announcements::PutSource = serde_json::from_value(json!({
            "mob_id": "payments",
            "source_id": "inbox",
            "expected_revision": null,
            "new_generation": false,
            "config": {
                "identity": {
                    "provider": "google.gmail",
                    "principal": {
                        "kind": "connector_verified_account",
                        "issuer": "https://accounts.example",
                        "strategy_id": "oauth-code",
                        "subject": "subject-1",
                    },
                    "scope": { "kind": "mailbox_label", "id": "INBOX" },
                },
                "observation": { "baseline": "delta", "deletions": "explicit" },
                "topics": ["mail.received"],
                "audience": [
                    { "kind": "member", "member": { "mob_id": "payments", "identity": "agent:a" } }
                ],
                "routes": [{ "kind": "direct" }],
                "runner": { "host_runnable": "inbox-collector", "every_seconds": 60 },
            },
        }))
        .expect("a source declaration");
        let source = store
            .put_source(
                &crate::mob_announcements::OperationId::new("put-inbox").expect("operation id"),
                put,
                1,
            )
            .await
            .expect("source declared");
        crate::schedule_wiring::ScheduleSourceRunners::new(governed.schedules.clone())
            .reconcile(&source)
            .await
            .expect("the runner's schedule");
        let schedules = governed.schedules.list().await.expect("list schedules");
        assert_eq!(schedules.len(), 1, "{schedules:#?}");
        let schedule_id = schedules[0].schedule_id.clone();

        let deadline = tokio::time::Instant::now() + HOSTED_FIRE_TERMINAL_WAIT;
        let occurrence = loop {
            let completed = governed
                .schedules
                .list_occurrences(&schedule_id)
                .await
                .expect("list occurrences")
                .into_iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::Completed);
            if let Some(occurrence) = completed {
                break occurrence;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the runner's first occurrence never completed: {:#?}",
                governed.schedules.list_occurrences(&schedule_id).await
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let handed = collector.handed();
        let invocation = handed
            .iter()
            .find(|invocation| invocation.occurrence_id == occurrence.occurrence_id)
            .unwrap_or_else(|| panic!("the collector ran the occurrence: {handed:#?}"));
        assert_eq!(invocation.runnable.as_str(), "inbox-collector");
        assert_eq!(invocation.schedule_id, schedule_id);
        assert_eq!(
            invocation
                .params
                .as_deref()
                .map(|params| serde_json::from_str::<Value>(params.get()).expect("params")),
            Some(json!({ "mob_id": "payments", "source_id": "inbox" }))
        );
        assert_eq!(
            invocation.delivery_idempotency_key,
            meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence).idempotency_key,
            "the collector dedupes on Core's delivery identity for the occurrence"
        );
        assert_eq!(
            governed.llm_calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "collecting runs no turn"
        );
        governed.shutdown().await;
    }

    // -----------------------------------------------------------------------
    // A candidate launch drives no schedule store
    // -----------------------------------------------------------------------

    /// A gateway-shaped launch over the schedule store in `schedule_state`,
    /// composed the way `rpc_gateway` composes one: its own session and
    /// runtime stores, the gateway's schedule tools attached for `authority`,
    /// a runtime bootstrapped for that authority, and its schedule host spawned
    /// through the gateway composition with `runnables`.
    struct ScheduleLaunch {
        runtime: crate::UnifiedRuntime,
        attached: AttachedScheduleTools,
        host: Option<ScheduleHostHandle>,
        watchdog: tokio::task::JoinHandle<()>,
        _stores: tempfile::TempDir,
    }

    impl ScheduleLaunch {
        async fn boot(
            schedule_state: &Path,
            authority: crate::mob_composition_manifest::CompositionAuthority,
            runnables: Option<Arc<dyn ScheduleRunnableHost>>,
        ) -> Self {
            let stores = tempfile::tempdir().expect("stores dir");
            let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
                meerkat_store::SqliteSessionStore::open(stores.path().join("sessions.db"))
                    .expect("session store"),
            );
            let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
                meerkat_runtime::store::SqliteRuntimeStore::new(
                    stores.path().join("runtime.sqlite"),
                )
                .expect("runtime store"),
            );
            let blob_store: Arc<dyn meerkat_core::BlobStore> =
                Arc::new(meerkat_store::MemoryBlobStore::new());
            let mut builder = FactoryAgentBuilder::new(
                AgentFactory::new(stores.path()).comms(true),
                Config::default(),
            );
            builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
                session_store.clone(),
            )));
            builder.default_blob_store = Some(blob_store.clone());
            let jobs: Arc<dyn meerkat::DetachedJobStore> =
                Arc::new(meerkat::MemoryDetachedJobStore::new());
            builder.default_detached_job_store = Some(Arc::clone(&jobs));
            let delivery = crate::mob_handle_runtime::MobRuntimeDelivery::new(
                Arc::clone(&runtime_store),
                jobs,
            );
            let attached = crate::gateway_composition::attach_gateway_schedule_tools(
                &builder,
                schedule_state,
                crate::gateway_composition::ScheduleFiringRole::for_composition_authority(
                    authority,
                ),
            )
            .expect("schedule tools attach");
            // The attach itself quiesces a candidate's tools, before any member
            // is built against the slot; an executor's stay pending until its
            // host spawns.
            assert_eq!(
                attached.firing_host_binding.is_quiesced_candidate(),
                !authority.speaks_for_composition()
            );
            assert!(!attached.firing_host_binding.is_bound());
            let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
            let machine = Arc::new(
                meerkat_runtime::MeerkatMachine::persistent(
                    Arc::clone(&runtime_store),
                    Arc::clone(&blob_store),
                )
                .expect("runtime machine"),
            );
            let sessions = Arc::new(PersistentSessionService::new(
                builder,
                16,
                session_store,
                runtime_store,
                blob_store,
            ));
            let definition = meerkat_mob::MobDefinition::from_toml(&format!(
                "[mob]\nid = \"schedule-launch-{}\"\n\n[profiles.general]\nmodel = \"gpt-5.5\"\n",
                uuid::Uuid::new_v4().simple()
            ))
            .expect("definition");
            let spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
                definition,
                meerkat_mob::MobStorage::in_memory(),
                sessions.clone(),
            )
            .with_session_runtime_adapter(Arc::clone(&machine))
            .expect("the session runtime owner")
            .with_runtime_delivery(delivery)
            .with_agent_mob_tools(mob_tools_slot)
            .expect("install the agent mob tools")
            .with_composition_authority(authority)
            // As a gateway does for a launch that has a schedule service.
            .with_mob_schedules_declared()
            .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
                allow_ephemeral_sessions: true,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(meerkat_client::TestClient::for_provider(
                    meerkat_core::Provider::OpenAI,
                ))),
            });
            let runtime = crate::UnifiedRuntime::bootstrap(
                spec,
                crate::MetaConfig {
                    modules: vec![],
                    discovery: crate::DiscoverySpec {
                        namespace: "schedule-launch".to_string(),
                        modules: vec![],
                    },
                    pre_spawn: vec![],
                },
                Duration::from_secs(2),
            )
            .await
            .expect("bootstrap");
            let mob_state = crate::gateway_composition::adopt_schedule_mob_targets(
                &runtime,
                &attached.service,
                &attached.mob_target_registry,
            )
            .await;
            let (host, watchdog) = crate::gateway_composition::spawn_gateway_schedule_host(
                &runtime,
                mob_state,
                crate::gateway_composition::GatewayScheduleHostInputs {
                    schedule_service: attached.service.clone(),
                    session_service: sessions,
                    runtime_adapter: machine,
                    schedule_store_path: schedule_state.join(SCHEDULE_STORE_FILE),
                    firing_host_binding: attached.firing_host_binding.clone(),
                    runnable_host: runnables,
                    workgraph_service: None,
                    owner_id: format!("schedule-launch-{}", uuid::Uuid::new_v4().simple()),
                },
            )
            .await;
            Self {
                runtime,
                attached,
                host,
                watchdog,
                _stores: stores,
            }
        }

        async fn shutdown(self) {
            if let Some(host) = self.host {
                host.shutdown().await;
            }
            self.watchdog.abort();
            let _ = self.watchdog.await;
            self.runtime.shutdown().await;
        }
    }

    /// How long a candidate is watched over a due occurrence: many driver
    /// ticks, had it spawned one.
    const CANDIDATE_SCHEDULE_WATCH: Duration = Duration::from_secs(3);

    /// A candidate launch fires no due schedule. Over a durable schedule store
    /// holding an occurrence that is due, the candidate's gateway schedule
    /// host spawns no driver: no executor lease is taken, its runnable is
    /// never handed the occurrence, the occurrence stays pending, and its
    /// schedule tools stay quiesced. The authoritative launch that follows
    /// over the same store fires it exactly once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_candidate_launch_fires_no_due_schedule_and_the_authoritative_launch_fires_it_once() {
        use crate::mob_composition_manifest::CompositionAuthority;

        let schedule_state = tempfile::tempdir().expect("schedule state dir");
        let probe = Arc::new(RecordingRunnable::default());
        let runnables = || {
            gateway_runnable_host_with(
                None,
                None,
                vec![(
                    runnable_name("candidate-probe"),
                    Arc::clone(&probe) as Arc<dyn HostRunnable>,
                )],
            )
            .expect("compose runnable host")
        };
        // What the candidate boots against: one occurrence due now, late
        // enough to be decided only by a launch that drives the store.
        let schedule_id = {
            let written = ScheduleService::new(Arc::new(
                SqliteScheduleStore::open(schedule_state.path().join(SCHEDULE_STORE_FILE))
                    .expect("open the schedule store"),
            ));
            written
                .create(CreateScheduleRequest {
                    name: Some("candidate probe".to_string()),
                    description: None,
                    trigger: TriggerSpec::Once {
                        due_at_utc: chrono::Utc::now(),
                    },
                    target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                        runnable: runnable_name("candidate-probe"),
                        params: None,
                    }),
                    misfire_policy: meerkat::MisfirePolicy::CatchUpWithin {
                        window_seconds: 600,
                    },
                    overlap_policy: meerkat::OverlapPolicy::default(),
                    missing_target_policy: meerkat::MissingTargetPolicy::default(),
                    labels: BTreeMap::new(),
                    planning_horizon_days: None,
                    planning_horizon_occurrences: None,
                })
                .await
                .expect("create the due schedule")
                .schedule_id
        };

        let candidate = ScheduleLaunch::boot(
            schedule_state.path(),
            CompositionAuthority::NonAuthoritative,
            runnables(),
        )
        .await;
        assert!(
            candidate.host.is_none(),
            "a candidate spawns no schedule firing host"
        );
        assert!(
            candidate
                .attached
                .firing_host_binding
                .is_quiesced_candidate()
        );
        tokio::time::sleep(CANDIDATE_SCHEDULE_WATCH).await;
        assert!(
            probe.handed().is_empty(),
            "a candidate fired the due occurrence: {:#?}",
            probe.handed()
        );
        let occurrences = candidate
            .attached
            .service
            .list_occurrences(&schedule_id)
            .await
            .expect("list occurrences");
        assert!(
            !occurrences.is_empty()
                && occurrences
                    .iter()
                    .all(|occurrence| occurrence.phase == OccurrencePhase::Pending),
            "the due occurrence stays pending for the authoritative launch: {occurrences:#?}"
        );
        assert_eq!(
            observe_schedule_firing_authority(&candidate.attached.service).await,
            ScheduleFiringAuthority::Vacant,
            "a candidate takes no executor lease"
        );
        assert!(
            matches!(
                candidate.runtime.mob_runtime().mob_schedules().standing(),
                crate::mob_schedules_release::MobSchedulesStanding::Owed
            ),
            "a candidate launch declares its schedules and is never handed their release"
        );
        candidate.shutdown().await;

        let authoritative = ScheduleLaunch::boot(
            schedule_state.path(),
            CompositionAuthority::Authoritative,
            runnables(),
        )
        .await;
        assert!(authoritative.host.is_some());
        assert!(authoritative.attached.firing_host_binding.is_bound());
        assert!(
            matches!(
                authoritative
                    .runtime
                    .mob_runtime()
                    .mob_schedules()
                    .standing(),
                crate::mob_schedules_release::MobSchedulesStanding::Bound(_)
            ),
            "the launch that speaks for its composition is handed the release of a mob's schedules"
        );
        let deadline = tokio::time::Instant::now() + HOSTED_FIRE_TERMINAL_WAIT;
        let fired = loop {
            let completed = authoritative
                .attached
                .service
                .list_occurrences(&schedule_id)
                .await
                .expect("list occurrences")
                .into_iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::Completed);
            if let Some(occurrence) = completed {
                break occurrence;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the authoritative launch never fired the due occurrence: {:#?}",
                authoritative
                    .attached
                    .service
                    .list_occurrences(&schedule_id)
                    .await
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        authoritative.shutdown().await;
        let handed = probe.handed();
        assert_eq!(handed.len(), 1, "fired exactly once: {handed:#?}");
        assert_eq!(handed[0].occurrence_id, fired.occurrence_id);
    }

    /// A candidate launch never fires a source runner, even with mob
    /// announcements off: these launches compose no announcements at all. The
    /// schedule a source's declaration keeps for its runner is due when a
    /// candidate boots over the same schedule store: the candidate's
    /// collector is never handed it, and the occurrence stays pending. The
    /// authoritative launch that follows runs the collector once for that
    /// occurrence, with the source it collects.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_candidate_launch_never_fires_a_source_runner() {
        use crate::mob_announcements::AnnouncementStore as _;
        use crate::mob_composition_manifest::CompositionAuthority;

        let schedule_state = tempfile::tempdir().expect("schedule state dir");
        let collector = Arc::new(RecordingRunnable::default());
        let runnables = || {
            gateway_runnable_host_with(
                None,
                None,
                vec![(
                    runnable_name("inbox-collector"),
                    Arc::clone(&collector) as Arc<dyn HostRunnable>,
                )],
            )
            .expect("compose runnable host")
        };
        // What the candidate boots against: the source declared with a
        // runner, and the runner schedule its declaration made, first due at
        // once. Its lateness window is widened so that only the launch that
        // drives the store decides the occurrence, however long the boots
        // take.
        let sources = tempfile::tempdir().expect("sources dir");
        let store = crate::mob_announcements::SqliteAnnouncementStore::open(
            sources.path().join("mob_announcements.sqlite3"),
        )
        .expect("announcement store");
        let put: crate::mob_announcements::PutSource = serde_json::from_value(json!({
            "mob_id": "payments",
            "source_id": "inbox",
            "expected_revision": null,
            "new_generation": false,
            "config": {
                "identity": {
                    "provider": "google.gmail",
                    "principal": {
                        "kind": "connector_verified_account",
                        "issuer": "https://accounts.example",
                        "strategy_id": "oauth-code",
                        "subject": "subject-1",
                    },
                    "scope": { "kind": "mailbox_label", "id": "INBOX" },
                },
                "observation": { "baseline": "delta", "deletions": "explicit" },
                "topics": ["mail.received"],
                "audience": [
                    { "kind": "member", "member": { "mob_id": "payments", "identity": "agent:a" } }
                ],
                "routes": [{ "kind": "direct" }],
                "runner": { "host_runnable": "inbox-collector", "every_seconds": 60 },
            },
        }))
        .expect("a source declaration");
        let source = store
            .put_source(
                &crate::mob_announcements::OperationId::new("put-inbox").expect("operation id"),
                put,
                1,
            )
            .await
            .expect("source declared");
        let schedule_id = {
            let written = ScheduleService::new(Arc::new(
                SqliteScheduleStore::open(schedule_state.path().join(SCHEDULE_STORE_FILE))
                    .expect("open the schedule store"),
            ));
            ScheduleSourceRunners::new(written.clone())
                .reconcile(&source)
                .await
                .expect("the runner's schedule");
            let schedules = written.list().await.expect("list schedules");
            assert_eq!(schedules.len(), 1, "{schedules:#?}");
            written
                .update(
                    &schedules[0].schedule_id,
                    UpdateScheduleRequest {
                        misfire_policy: Some(meerkat::MisfirePolicy::CatchUpWithin {
                            window_seconds: 600,
                        }),
                        ..Default::default()
                    },
                )
                .await
                .expect("widen the lateness window");
            schedules[0].schedule_id.clone()
        };

        let candidate = ScheduleLaunch::boot(
            schedule_state.path(),
            CompositionAuthority::NonAuthoritative,
            runnables(),
        )
        .await;
        assert!(candidate.host.is_none());
        tokio::time::sleep(CANDIDATE_SCHEDULE_WATCH).await;
        assert!(
            collector.handed().is_empty(),
            "a candidate ran the source's collector: {:#?}",
            collector.handed()
        );
        let occurrences = candidate
            .attached
            .service
            .list_occurrences(&schedule_id)
            .await
            .expect("list occurrences");
        // Nothing was claimed, run or misfired: the due occurrence waits (an
        // earlier one the widening replanned reads superseded).
        assert!(
            occurrences
                .iter()
                .any(|occurrence| occurrence.phase == OccurrencePhase::Pending)
                && occurrences.iter().all(|occurrence| matches!(
                    occurrence.phase,
                    OccurrencePhase::Pending | OccurrencePhase::Superseded
                )),
            "the runner's occurrence stays pending for the authoritative launch: \
             {occurrences:#?}"
        );
        candidate.shutdown().await;

        let authoritative = ScheduleLaunch::boot(
            schedule_state.path(),
            CompositionAuthority::Authoritative,
            runnables(),
        )
        .await;
        let deadline = tokio::time::Instant::now() + HOSTED_FIRE_TERMINAL_WAIT;
        let fired = loop {
            let completed = authoritative
                .attached
                .service
                .list_occurrences(&schedule_id)
                .await
                .expect("list occurrences")
                .into_iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::Completed);
            if let Some(occurrence) = completed {
                break occurrence;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the authoritative launch never ran the collector: {:#?}",
                authoritative
                    .attached
                    .service
                    .list_occurrences(&schedule_id)
                    .await
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        authoritative.shutdown().await;
        // The runner fires every minute: only the occurrence the candidate
        // left pending is judged.
        let handed = collector
            .handed()
            .into_iter()
            .filter(|invocation| invocation.occurrence_id == fired.occurrence_id)
            .collect::<Vec<_>>();
        assert_eq!(handed.len(), 1, "the collector ran once: {handed:#?}");
        assert_eq!(
            handed[0]
                .params
                .as_deref()
                .map(|params| serde_json::from_str::<Value>(params.get()).expect("params")),
            Some(json!({ "mob_id": "payments", "source_id": "inbox" }))
        );
    }

    /// R51b: a schedule fire maps the identity's refusal by type. The
    /// refusals that clear on their own leave the occurrence reclaimable; an
    /// unknown identity and an unresumable session end it typed, distinct
    /// from `RuntimeRejected`; and a refusal that reads retryable while Core
    /// holds the member Broken is final.
    #[tokio::test]
    async fn r51b_identity_fire_refusals_are_mapped_by_type()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::identity_first::IdentityRuntimeError as Refusal;

        #[derive(Default)]
        struct FireCore {
            core: crate::identity_first::core_test_members::CoreTestMembers,
        }

        #[async_trait::async_trait]
        impl crate::identity_first::SessionBridge for FireCore {
            async fn create_session(
                &self,
                identity: &crate::identity_first::AgentIdentity,
                _spec: &crate::identity_first::DurableAgentSpec,
                _draft: &crate::identity_first::AgentBuildDraft,
            ) -> Result<
                crate::identity_first::MemberRuntimeBinding,
                crate::identity_first::BridgeError,
            > {
                Err(crate::identity_first::BridgeError::Mob(format!(
                    "{identity}: not used"
                )))
            }

            async fn resume_session(
                &self,
                identity: &crate::identity_first::AgentIdentity,
                _spec: &crate::identity_first::DurableAgentSpec,
                _draft: &crate::identity_first::AgentBuildDraft,
                _session_id: &SessionId,
                _resume_from_role: Option<&meerkat_mob::ProfileName>,
            ) -> Result<
                crate::identity_first::ResumeSessionOutcome,
                crate::identity_first::BridgeError,
            > {
                Err(crate::identity_first::BridgeError::Mob(format!(
                    "{identity}: not used"
                )))
            }

            async fn live_member(
                &self,
                identity: &crate::identity_first::AgentIdentity,
            ) -> Result<
                Option<crate::identity_first::MemberRuntimeBinding>,
                crate::identity_first::BridgeError,
            > {
                self.core.live_member(identity)
            }

            async fn member_binding_history(
                &self,
            ) -> Result<meerkat_mob::MemberBindingHistory, crate::identity_first::BridgeError>
            {
                self.core.history()
            }

            async fn identity_entry(
                &self,
                identity: &crate::identity_first::AgentIdentity,
            ) -> Result<crate::identity_first::CoreIdentityEntry, crate::identity_first::BridgeError>
            {
                Ok(self.core.identity_entry(identity, false))
            }

            async fn deliver_admitted(
                &self,
                runtime_id: &crate::identity_first::AgentRuntimeId,
                _delivery: crate::identity_first::BridgeDelivery,
            ) -> Result<SessionId, crate::identity_first::BridgeError> {
                Err(crate::identity_first::BridgeError::Mob(format!(
                    "{runtime_id}: not used"
                )))
            }

            async fn checkpoint_session(
                &self,
                runtime_id: &crate::identity_first::AgentRuntimeId,
                _session_id: &SessionId,
            ) -> Result<crate::identity_first::SessionSnapshot, crate::identity_first::BridgeError>
            {
                Err(crate::identity_first::BridgeError::Mob(format!(
                    "{runtime_id}: not used"
                )))
            }

            async fn retire_member(
                &self,
                runtime_id: &crate::identity_first::AgentRuntimeId,
            ) -> Result<(), crate::identity_first::BridgeError> {
                self.core.retire(runtime_id);
                Ok(())
            }

            async fn apply_declared_roster(
                &self,
                roster: crate::identity_first::DeclaredRosterRequest,
            ) -> Result<
                crate::identity_first::DeclaredRosterAnswer,
                crate::identity_first::BridgeError,
            > {
                Ok(crate::identity_first::DeclaredRosterAnswer::kept_for(
                    &roster,
                ))
            }
        }

        let alice = crate::identity_first::AgentIdentity::parse("personal:alice")?;
        let session = SessionId::new();
        for broken in [false, true] {
            let core = Arc::new(FireCore::default());
            let runtime = crate::identity_first::IdentityRuntime::new(
                crate::identity_first::IdentityRuntimeConfig {
                    continuity_store: Arc::new(
                        crate::identity_first::LocalContinuityStore::in_memory()?,
                    ),
                    lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                    runtime_instance_id: "schedule-fire-refusals".to_string(),
                    has_runtime_store: true,
                    durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                    bridge: Some(core.clone()),
                    default_timeout: None,
                },
            );
            crate::identity_first::core_test_bridge::register_live(
                &runtime,
                &core.core,
                crate::identity_first::DurableAgentSpec {
                    identity: alice.clone(),
                    profile: meerkat_mob::ProfileName::from("personal"),
                    addressability: crate::identity_first::AgentAddressability::Addressable,
                    display_name: None,
                    labels: BTreeMap::new(),
                    context: None,
                    additional_instructions: Vec::new(),
                    initial_message: None,
                    runtime_mode_override: None,
                    backend: None,
                    binding: None,
                    placement: None,
                },
                1,
                session.clone(),
            )
            .await?;
            if broken {
                core.core.mark_broken(
                    &alice,
                    crate::identity_first::CoreBrokenMember::new("the session cannot be restored"),
                );
            }
            let retryable = [
                Refusal::IdentityHistoryUnavailable {
                    identity: alice.clone(),
                    detail: "Core's history did not read".to_string(),
                },
                Refusal::IdentityWakeRetryable {
                    identity: alice.clone(),
                    session_id: None,
                    detail: "the wake ran past its bound".to_string(),
                },
                Refusal::FirstBootRowPending {
                    identity: alice.clone(),
                    kind: crate::identity_first::FirstBootRowKind::Resume,
                    waiting_for: crate::identity_first::FirstBootWait::CarryOut,
                    operation: "wake",
                },
                Refusal::HeldCompletionOwed {
                    identity: alice.clone(),
                },
                Refusal::AdmissionBacklogFull {
                    identity: alice.clone(),
                    depth: 64,
                },
            ];
            for error in &retryable {
                assert_eq!(
                    classify_identity_fire_refusal(&runtime, &alice, error).await,
                    if broken {
                        IdentityFireRefusal::Final(
                            meerkat::DeliveryFailureReason::TargetMaterializationFailed,
                        )
                    } else {
                        IdentityFireRefusal::Retry
                    },
                    "broken {broken}: {error}"
                );
            }
            assert_eq!(
                classify_identity_fire_refusal(
                    &runtime,
                    &alice,
                    &Refusal::UnknownIdentity(alice.clone())
                )
                .await,
                IdentityFireRefusal::Final(meerkat::DeliveryFailureReason::TargetMissing)
            );
            assert_eq!(
                classify_identity_fire_refusal(
                    &runtime,
                    &alice,
                    &Refusal::IdentityUnresumable {
                        identity: alice.clone(),
                        session_id: session.clone(),
                        reason: crate::identity_first::UnresumableReason::ArchivedNotRevivable,
                        detail: "archived beyond revival".to_string(),
                    }
                )
                .await,
                IdentityFireRefusal::Final(
                    meerkat::DeliveryFailureReason::TargetMaterializationFailed
                )
            );
            // Core's final wake refusal reaches the submit path untyped: a
            // member Core holds broken still ends the fire as a member that
            // cannot be materialized, and any other one is rejected.
            let final_refusals = [
                Refusal::AdmissionFailed {
                    identity: alice.clone(),
                    detail: "Core refused the wake: the session cannot be restored".to_string(),
                },
                Refusal::Internal("a bridge fault".to_string()),
            ];
            for error in &final_refusals {
                assert_eq!(
                    classify_identity_fire_refusal(&runtime, &alice, error).await,
                    if broken {
                        IdentityFireRefusal::Final(
                            meerkat::DeliveryFailureReason::TargetMaterializationFailed,
                        )
                    } else {
                        IdentityFireRefusal::Rejected
                    },
                    "broken {broken}: {error}"
                );
            }
        }
        Ok(())
    }

    /// A schedule fire's refusal class comes from Core's entry of the
    /// identity, read for the fire, never from a read that stood in for it.
    /// While Core's member history cannot be read and Core holds the member
    /// Broken, Core's final refusal of the member's wake ends the fire as a
    /// member that cannot be materialized; and while Core's entry of the
    /// identity cannot be read either, the fire stays reclaimable (retried),
    /// never rejected.
    ///
    /// RED before the class read Core's entry: it read the identity's whole
    /// status, took a read that failed for "not Broken", and rejected the
    /// fire (`RuntimeRejected`) of a member Core holds Broken.
    #[tokio::test]
    async fn schedule_fire_refusal_class_comes_from_core_not_a_defaulted_read()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::identity_first::IdentityRuntimeError as Refusal;
        use crate::identity_first::core_test_bridge::CoreReadsBridge;

        let bridge = Arc::new(CoreReadsBridge::default());
        let runtime = crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()?
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: "schedule-fire-refusal-class".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(bridge.clone()),
                default_timeout: None,
            },
        );
        let alice = crate::identity_first::AgentIdentity::parse("personal:alice")?;
        crate::identity_first::core_test_bridge::register_live(
            &runtime,
            &bridge.core,
            crate::identity_first::DurableAgentSpec {
                identity: alice.clone(),
                profile: meerkat_mob::ProfileName::from("personal"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            },
            1,
            SessionId::new(),
        )
        .await?;
        bridge.core.mark_broken(
            &alice,
            crate::identity_first::CoreBrokenMember::new("the member's restore failed"),
        );
        // Core's final refusal of the wake of a member it holds Broken, as
        // the identity runtime answers it.
        let refusal = Refusal::AdmissionFailed {
            identity: alice.clone(),
            detail: "Core holds the member Broken: its restore failed".to_string(),
        };

        bridge.fail_history_reads(0, u64::MAX);
        assert_eq!(
            classify_identity_fire_refusal(&runtime, &alice, &refusal).await,
            IdentityFireRefusal::Final(meerkat::DeliveryFailureReason::TargetMaterializationFailed),
            "Core's entry says the member is Broken: the fire ends typed"
        );

        bridge.fail_entry_reads(0, u64::MAX);
        assert_eq!(
            classify_identity_fire_refusal(&runtime, &alice, &refusal).await,
            IdentityFireRefusal::Retry,
            "an entry read Core could not serve leaves the fire reclaimable"
        );
        Ok(())
    }
}
