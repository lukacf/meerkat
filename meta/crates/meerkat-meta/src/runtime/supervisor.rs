//! Module supervisor — process lifecycle, health monitoring, and restart logic.

use super::module_boundary::{module_env_with_extra, module_uses_mcp, probe_module_mcp_tools};
use super::module_process::{FirstLine, ModuleProcess, read_first_line};
use super::*;

pub fn run_module_boundary_once(
    module: &ModuleConfig,
    pre_spawn: Option<&PreSpawnData>,
    timeout: Duration,
) -> Result<EventEnvelope<UnifiedEvent>, RuntimeBoundaryError> {
    run_module_boundary_with_env(module, pre_spawn, &[], timeout)
}

pub(super) fn run_module_boundary_with_env(
    module: &ModuleConfig,
    pre_spawn: Option<&PreSpawnData>,
    extra_env: &[(String, String)],
    timeout: Duration,
) -> Result<EventEnvelope<UnifiedEvent>, RuntimeBoundaryError> {
    let env = module_env_with_extra(module, pre_spawn, extra_env);
    let line = run_process_json_line(&module.command, &module.args, &env, timeout)
        .map_err(RuntimeBoundaryError::Process)?;
    normalize_event_line(&line).map_err(RuntimeBoundaryError::Normalize)
}

pub fn run_discovered_module_once(
    config: &MetaConfig,
    module_id: &str,
    timeout: Duration,
) -> Result<EventEnvelope<UnifiedEvent>, RuntimeFromConfigError> {
    let module = config
        .modules
        .iter()
        .find(|module| module.id == module_id)
        .ok_or_else(|| {
            RuntimeFromConfigError::Config(ConfigResolutionError::ModuleNotConfigured(
                module_id.to_string(),
            ))
        })?;

    if !config.discovery.modules.iter().any(|id| id == module_id) {
        return Err(RuntimeFromConfigError::Config(
            ConfigResolutionError::ModuleNotDiscovered(module_id.to_string()),
        ));
    }

    let pre_spawn = config
        .pre_spawn
        .iter()
        .find(|data| data.module_id == module_id);
    run_module_boundary_once(module, pre_spawn, timeout).map_err(RuntimeFromConfigError::Runtime)
}

impl MetaRuntimeHandle {
    pub(super) fn is_module_loaded(&self, module_id: &str) -> bool {
        self.loaded_modules.contains(module_id)
    }
    pub fn shutdown(&mut self) -> RuntimeShutdownReport {
        let mut seq = self
            .lifecycle_events
            .last()
            .map_or(0, |event| event.seq + 1);
        self.lifecycle_events.push(LifecycleEvent {
            seq,
            stage: LifecycleStage::ShutdownRequested,
        });
        seq += 1;
        self.lifecycle_events.push(LifecycleEvent {
            seq,
            stage: LifecycleStage::ShutdownComplete,
        });
        self.running = false;

        let terminated_modules: Vec<String> = self.loaded_modules.iter().cloned().collect();
        self.loaded_modules.clear();

        let mut orphan_processes = 0_u32;
        let mut reaped = Vec::new();
        let children = std::mem::take(&mut self.live_children);
        // Only the owner's confirmed wait counts as a reap. A child whose
        // termination was not confirmed stays owned here, retained for
        // `progress_module_cleanup` and reported as outstanding.
        for (_, mut child) in children {
            if child.terminate(false).is_ok() {
                reaped.push(child.reaped());
            } else {
                orphan_processes += 1;
                self.retained_cleanup.retain(child);
            }
        }
        // Earlier retained processes (an aborted respawn's replacement) get
        // one more non-blocking step; their confirmed reaps are reported too.
        let mut physical_cleanup = self.retained_cleanup.progress();
        reaped.append(&mut physical_cleanup.reaped);
        physical_cleanup.reaped = reaped;
        orphan_processes = orphan_processes.max(physical_cleanup.outstanding.len() as u32);

        RuntimeShutdownReport {
            terminated_modules,
            orphan_processes,
            delivery_settlement: self.delivery_calls.shutdown_snapshot(),
            physical_cleanup,
        }
    }

    /// Retained module cleanup as its owners see it, without advancing it.
    pub fn module_cleanup_observation(&self) -> ModuleCleanupObservation {
        self.retained_cleanup.observation(Vec::new())
    }

    /// One non-blocking cleanup step for every retained module process.
    pub fn progress_module_cleanup(&mut self) -> ModuleCleanupObservation {
        self.retained_cleanup.progress()
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn loaded_modules(&self) -> Vec<String> {
        self.loaded_modules.iter().cloned().collect()
    }

    pub(super) fn module_and_prespawn(
        &self,
        module_id: &str,
    ) -> Option<(&ModuleConfig, Option<&PreSpawnData>)> {
        let module = self
            .config
            .modules
            .iter()
            .find(|module| module.id == module_id)?;
        let pre_spawn = self
            .config
            .pre_spawn
            .iter()
            .find(|data| data.module_id == module_id);
        Some((module, pre_spawn))
    }

    pub fn reconcile_modules(
        &mut self,
        modules: Vec<String>,
        timeout: Duration,
    ) -> Result<usize, RuntimeMutationError> {
        self.module_edits(None)?.reconcile(modules, timeout)
    }

    pub fn spawn_member(
        &mut self,
        module_id: &str,
        timeout: Duration,
    ) -> Result<(), RuntimeMutationError> {
        self.module_edits(None)?.spawn(module_id, timeout)
    }

    // Only the runtime can admit a new installation. The exclusive borrow
    // spans discovery edits, every attempt and publication. Shutdown cannot
    // interleave, and a waiter arriving after shutdown cannot reopen intake.
    pub(crate) fn module_edits(
        &mut self,
        report_reap: Option<fn(ModuleCleanupReapedProcess)>,
    ) -> Result<ModuleEdits<'_>, RuntimeMutationError> {
        if !self.running {
            return Err(RuntimeMutationError::Stopped);
        }
        Ok(ModuleEdits {
            report_reap,
            config: &mut self.config,
            options: &self.runtime_options,
            events: &mut self.merged_events,
            slots: ModuleSlots {
                loaded: &mut self.loaded_modules,
                live: &mut self.live_children,
                retained: &mut self.retained_cleanup,
                transitions: &mut self.supervisor_report.transitions,
            },
        })
    }
}

/// A borrow from a running host. Bootstrap constructs its initial slots
/// before there is a runtime handle to borrow.
pub(crate) struct ModuleEdits<'a> {
    // The unified host owns cleanup on behalf of its callers. Direct handle
    // users collect their own receipts with progress_module_cleanup().
    report_reap: Option<fn(ModuleCleanupReapedProcess)>,
    config: &'a mut MetaConfig,
    options: &'a RuntimeOptions,
    events: &'a mut Vec<EventEnvelope<UnifiedEvent>>,
    slots: ModuleSlots<'a>,
}

impl ModuleEdits<'_> {
    pub(crate) fn reconcile(
        &mut self,
        modules: Vec<String>,
        timeout: Duration,
    ) -> Result<usize, RuntimeMutationError> {
        for module_id in &modules {
            if self
                .config
                .modules
                .iter()
                .all(|configured| configured.id != *module_id)
            {
                return Err(RuntimeMutationError::Config(
                    ConfigResolutionError::ModuleNotConfigured(module_id.clone()),
                ));
            }
        }

        self.config.discovery.modules = modules.clone();
        let mut added = 0_usize;
        for module_id in modules {
            if self.slots.loaded.contains(&module_id) {
                continue;
            }
            self.spawn(&module_id, timeout)?;
            added += 1;
        }
        Ok(added)
    }

    pub(crate) fn spawn(
        &mut self,
        module_id: &str,
        timeout: Duration,
    ) -> Result<(), RuntimeMutationError> {
        let module = self
            .config
            .modules
            .iter()
            .find(|module| module.id == module_id)
            .ok_or_else(|| {
                RuntimeMutationError::Config(ConfigResolutionError::ModuleNotConfigured(
                    module_id.to_string(),
                ))
            })?;

        let pre_spawn = self
            .config
            .pre_spawn
            .iter()
            .find(|data| data.module_id == module_id);

        // Only progress an existing owner before an explicit start. The
        // supervisor still decides whether a fresh attempt is admissible.
        if let Some(report) = self.report_reap {
            for receipt in self.slots.retained.progress_matching(Some(module_id)) {
                report(receipt);
            }
        }

        let start = self
            .slots
            .supervise_module_start(module, pre_spawn, timeout, self.options);
        let event = start.map_err(|refused| {
            insert_event_sorted(self.events, refused.warning);
            RuntimeMutationError::Runtime(refused.error)
        })?;
        if !self
            .config
            .discovery
            .modules
            .iter()
            .any(|configured| configured == module_id)
        {
            self.config.discovery.modules.push(module_id.to_string());
        }
        insert_event_sorted(self.events, event);
        Ok(())
    }
}

mod start;

use start::{
    ModuleStartMachineAuthority as StartOwner, ModuleStartMachineMutator, StartEffect as Effect,
    StartInput as Input,
};

/// One mutable installation site, borrowed for the synchronous start. The
/// incumbent stays in place until the machine issues Publish.
pub(super) struct ModuleSlots<'a> {
    pub loaded: &'a mut BTreeSet<String>,
    pub live: &'a mut BTreeMap<String, ModuleProcess>,
    pub retained: &'a mut module_process::RetainedModuleCleanup,
    pub transitions: &'a mut Vec<ModuleHealthTransition>,
}

/// Each attempt to install one module publishes one event. A refusal
/// also returns its cause to the caller of an explicit spawn.
pub(super) struct ModuleStartFailure {
    pub error: RuntimeBoundaryError,
    pub warning: EventEnvelope<UnifiedEvent>,
}

type ModuleStartReceipt = Result<EventEnvelope<UnifiedEvent>, Box<ModuleStartFailure>>;

struct Candidate {
    event: EventEnvelope<UnifiedEvent>,
    child: Option<ModuleProcess>,
}

#[derive(Default)]
struct Evidence {
    candidate: Option<Candidate>,
    published: Option<EventEnvelope<UnifiedEvent>>,
    failure: Option<RuntimeBoundaryError>,
}

fn protocol_error() -> RuntimeBoundaryError {
    RuntimeBoundaryError::Process(ProcessBoundaryError::Io(
        "module start instruction and process evidence disagree".into(),
    ))
}

fn start_request(
    module: &ModuleConfig,
    pre_spawn: Option<&PreSpawnData>,
    options: &RuntimeOptions,
) -> Input {
    if module_uses_mcp(module, pre_spawn) {
        return Input::Probe;
    }
    match module.restart_policy {
        RestartPolicy::Never => Input::Once,
        RestartPolicy::OnFailure => Input::OnFailure {
            retries: options.on_failure_retry_budget.into(),
            report_limit: u32::MAX.into(),
        },
        RestartPolicy::Always => Input::Always {
            retries: options.always_restart_budget.into(),
            report_limit: u32::MAX.into(),
        },
    }
}

impl ModuleSlots<'_> {
    pub(super) fn supervise_module_start(
        &mut self,
        module: &ModuleConfig,
        pre_spawn: Option<&PreSpawnData>,
        timeout: Duration,
        options: &RuntimeOptions,
    ) -> ModuleStartReceipt {
        let mut evidence = Evidence::default();
        self.drive(module, pre_spawn, timeout, options, &mut evidence)
            .map_err(|error| {
                // A malformed instruction must not drop an acquired child.
                if let Some(process) = evidence.candidate.and_then(|candidate| candidate.child) {
                    self.retained.retain(process);
                }
                Box::new(ModuleStartFailure {
                    warning: supervisor_warning_event(&module.id, &error),
                    error,
                })
            })
    }

    /// The history is a write-only projection. Only the last effect of a
    /// command instructs the executor, and the next input reports its outcome.
    fn command(
        &mut self,
        owner: &mut StartOwner,
        module_id: &str,
        previous: &mut Option<ModuleHealthState>,
        input: Input,
    ) -> Result<Effect, RuntimeBoundaryError> {
        let mut effects = owner
            .apply(input)
            .map_err(|_| protocol_error())?
            .into_effects();
        let instruction = effects.pop().ok_or_else(protocol_error)?;
        for mark in effects {
            let to = match mark {
                Effect::Starting => ModuleHealthState::Starting,
                Effect::Healthy => ModuleHealthState::Healthy,
                Effect::Restarting => ModuleHealthState::Restarting,
                Effect::Failed => ModuleHealthState::Failed,
                Effect::Stopped => ModuleHealthState::Stopped,
                _ => return Err(protocol_error()),
            };
            let attempt = if to == ModuleHealthState::Starting {
                0
            } else {
                u32::try_from(owner.state().attempt).map_err(|_| protocol_error())?
            };
            self.transitions.push(ModuleHealthTransition {
                module_id: module_id.to_owned(),
                from: previous.replace(to.clone()),
                to,
                attempt,
            });
        }
        Ok(instruction)
    }

    fn drive(
        &mut self,
        module: &ModuleConfig,
        pre_spawn: Option<&PreSpawnData>,
        timeout: Duration,
        options: &RuntimeOptions,
        evidence: &mut Evidence,
    ) -> Result<EventEnvelope<UnifiedEvent>, RuntimeBoundaryError> {
        let mut owner = StartOwner::new();
        let mut previous = None;
        let id = &module.id;
        // The exclusive borrow covers both the custody read and installation.
        // Never reconstruct cleanup from a previous attempt's health report.
        let prior = self.retained.unconfirmed_child(id);
        let mut input = Input::Inspect {
            retained: prior.is_some(),
        };
        let force = options.supervisor_test_force_terminate_failure;
        loop {
            input = match self.command(&mut owner, id, &mut previous, input)? {
                Effect::ReadPolicy => start_request(module, pre_spawn, options),
                Effect::CleanupBlocked => {
                    return Err(RuntimeBoundaryError::Process(
                        ProcessBoundaryError::CleanupUnconfirmed {
                            pid: prior.ok_or_else(protocol_error)?,
                            source: format!(
                                "a prior start of module {id} still owns this child. Call progress_module_cleanup before retrying"
                            ),
                        },
                    ));
                }
                Effect::Spawn => {
                    match spawn_module_capture_first_event(module, pre_spawn, timeout, force) {
                        Ok((event, child)) => evidence.observe(Ok(Candidate {
                            event,
                            child: Some(child),
                        })),
                        Err(failed) => {
                            let (error, unconfirmed) = *failed;
                            if let Some(process) = unconfirmed {
                                self.retained.retain(process);
                                evidence.failure = Some(error);
                                Input::CleanupOutstanding
                            } else {
                                evidence.observe(Err(error))
                            }
                        }
                    }
                }
                Effect::FetchTools => evidence.observe(
                    probe_module_mcp_tools(module, pre_spawn, timeout).map(|tools| Candidate {
                        event: mcp_ready_event(module, tools),
                        child: None,
                    }),
                ),
                Effect::EndAttempt => evidence.end_attempt(force)?,
                Effect::Wait => {
                    apply_restart_backoff(options);
                    Input::Waited
                }
                Effect::CheckPrior => Input::Prior {
                    present: self.live.contains_key(id),
                },
                Effect::EndPrior => {
                    let incumbent = self.live.get_mut(id).ok_or_else(protocol_error)?;
                    match incumbent.terminate(force) {
                        Ok(()) => Input::PriorReleased,
                        Err(err) => {
                            let candidate =
                                evidence.candidate.as_ref().ok_or_else(protocol_error)?;
                            let kind = if candidate.child.is_some() {
                                "respawn"
                            } else {
                                "MCP respawn"
                            };
                            evidence.failure = Some(RuntimeBoundaryError::Process(
                                ProcessBoundaryError::Io(format!(
                                    "failed to terminate existing child before {kind}: {err}"
                                )),
                            ));
                            Input::PriorStillOwned
                        }
                    }
                }
                Effect::Discard { replacement } => {
                    evidence.discard(self.retained, replacement)?;
                    Input::DiscardSettled
                }
                Effect::Publish => {
                    let candidate = evidence.candidate.take().ok_or_else(protocol_error)?;
                    if let Some(process) = candidate.child {
                        self.live.insert(id.clone(), process);
                    } else {
                        self.live.remove(id);
                    }
                    self.loaded.insert(id.clone());
                    evidence.published = Some(candidate.event);
                    Input::Published
                }
                Effect::Accept => return evidence.published.take().ok_or_else(protocol_error),
                Effect::Reject => {
                    return Err(evidence.failure.take().unwrap_or_else(protocol_error));
                }
                Effect::Starting
                | Effect::Healthy
                | Effect::Failed
                | Effect::Restarting
                | Effect::Stopped => {
                    return Err(protocol_error());
                }
            };
        }
    }
}

impl Evidence {
    fn observe(&mut self, result: Result<Candidate, RuntimeBoundaryError>) -> Input {
        match result {
            Ok(candidate) => {
                self.candidate = Some(candidate);
                self.failure = None;
                Input::Ready
            }
            Err(error) => {
                self.failure = Some(error);
                Input::AttemptFailed
            }
        }
    }

    fn end_attempt(&mut self, force: bool) -> Result<Input, RuntimeBoundaryError> {
        let child = self
            .candidate
            .as_mut()
            .and_then(|candidate| candidate.child.as_mut())
            .ok_or_else(protocol_error)?;
        match child.terminate(force) {
            Ok(()) => {
                self.candidate = None;
                Ok(Input::AttemptStopped)
            }
            Err(error) => {
                self.failure = Some(RuntimeBoundaryError::Process(ProcessBoundaryError::Io(
                    format!("terminate child failed during restart: {error}"),
                )));
                Ok(Input::AttemptStillOwned)
            }
        }
    }

    fn discard(
        &mut self,
        cleanup: &mut module_process::RetainedModuleCleanup,
        replacement: bool,
    ) -> Result<(), RuntimeBoundaryError> {
        let candidate = self.candidate.take().ok_or_else(protocol_error)?;
        if let Some(mut child) = candidate.child
            && let Err(error) = child.terminate(false)
        {
            cleanup.retain(child);
            let Some(RuntimeBoundaryError::Process(ProcessBoundaryError::Io(detail))) =
                &mut self.failure
            else {
                return Err(protocol_error());
            };
            let target = if replacement {
                "replacement child after aborted respawn"
            } else {
                "candidate after aborted installation"
            };
            detail.push_str(&format!("; failed to terminate {target}: {error}"));
        }
        Ok(())
    }
}

fn mcp_ready_event(module: &ModuleConfig, tools: Vec<String>) -> EventEnvelope<UnifiedEvent> {
    let timestamp_ms = current_time_ms();
    EventEnvelope {
        event_id: format!("evt-mcp-ready-{}-{timestamp_ms}", module.id),
        source: "module".to_string(),
        timestamp_ms,
        event: UnifiedEvent::Module(ModuleEvent {
            module: module.id.clone(),
            event_type: "mcp.ready".to_string(),
            payload: serde_json::json!({
                "tools": tools,
            }),
        }),
    }
}

fn apply_restart_backoff(options: &RuntimeOptions) {
    if options.supervisor_restart_backoff_ms == 0 {
        return;
    }
    std::thread::sleep(Duration::from_millis(options.supervisor_restart_backoff_ms));
}

/// A failed start attempt and its child, when that child's termination was
/// not confirmed and it must stay owned by the caller.
type FailedModuleStart = (RuntimeBoundaryError, Option<ModuleProcess>);

fn spawn_module_capture_first_event(
    module: &ModuleConfig,
    pre_spawn: Option<&PreSpawnData>,
    timeout: Duration,
    force_terminate_failure: bool,
) -> Result<(EventEnvelope<UnifiedEvent>, ModuleProcess), Box<FailedModuleStart>> {
    let env = module_env_with_extra(module, pre_spawn, &[]);
    let mut command = Command::new(&module.command);
    command
        .args(&module.args)
        .envs(env.iter().map(|(k, v)| (k, v)));
    let (mut child, stdout) = ModuleProcess::spawn(&module.id, command)
        .map_err(|error| Box::new((RuntimeBoundaryError::Process(error), None)))?;

    // Every failure below terminates the child; if that is not confirmed, the
    // child is handed back to the caller's retained cleanup, still owned.
    let failure = match read_first_line(stdout, timeout) {
        FirstLine::Line(mut line) => {
            if line.ends_with('\n') {
                line.pop();
                if line.ends_with('\r') {
                    line.pop();
                }
            }
            match normalize_event_line(&line) {
                Ok(event) => return Ok((event, child)),
                Err(err) => (
                    format!("normalize error: {err:?}"),
                    RuntimeBoundaryError::Normalize(err),
                ),
            }
        }
        // Closing stdout does not mean the module exited.
        FirstLine::Closed => (
            "empty output".to_string(),
            RuntimeBoundaryError::Process(ProcessBoundaryError::EmptyOutput),
        ),
        FirstLine::ReadFailed(err) => (
            format!("io read error: {err}"),
            RuntimeBoundaryError::Process(ProcessBoundaryError::Io(err)),
        ),
        FirstLine::TimedOut => {
            let timeout_ms = timeout.as_millis() as u64;
            (
                format!("timeout({timeout_ms}ms)"),
                RuntimeBoundaryError::Process(ProcessBoundaryError::Timeout { timeout_ms }),
            )
        }
    };
    let (context, error) = failure;
    if let Err(terminate_err) = child.terminate(force_terminate_failure) {
        return Err(Box::new((
            RuntimeBoundaryError::Process(ProcessBoundaryError::Io(format!(
                "cleanup terminate failed after {context}: {terminate_err}"
            ))),
            Some(child),
        )));
    }
    Err(Box::new((error, None)))
}

fn supervisor_warning_event(
    module_id: &str,
    error: &RuntimeBoundaryError,
) -> EventEnvelope<UnifiedEvent> {
    let timestamp_ms = current_time_ms();
    EventEnvelope {
        event_id: format!("evt-supervisor-warning-{module_id}-{timestamp_ms}"),
        source: "module".to_string(),
        timestamp_ms,
        event: UnifiedEvent::Module(ModuleEvent {
            module: module_id.to_string(),
            event_type: "supervisor.warning".to_string(),
            payload: serde_json::json!({
                "error": format!("{error:?}")
            }),
        }),
    }
}
