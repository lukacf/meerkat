//! Runtime lifecycle management — startup, shutdown, rediscovery, and periodic maintenance.

use std::future::Future;
use std::future::IntoFuture;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// Bound on the mob actor's terminal teardown in [`UnifiedRuntime::shutdown`],
/// a phase of its own in the published shutdown horizon.
///
/// The teardown unregisters every member runtime concurrently and returns as
/// soon as the last one ends, so the bound only caps a slow teardown: a large
/// fleet's unregisters, each several durable commits through one runtime
/// store, finish inside it, and a member still pending at it really is stuck.
pub const MOB_TERMINAL_SHUTDOWN_BUDGET: Duration = Duration::from_secs(35);

/// Bound on standing durable child mobs down in [`UnifiedRuntime::shutdown`],
/// taken when the root mob's terminal teardown has returned, so a root that
/// spends its whole budget does not starve the child root. A phase of its own
/// in the published shutdown horizon.
///
/// It covers the agent mob-tool state's admission close, each child's own
/// shutdown and the state's stand-down. A child mob with a fleet too large to
/// unregister within it is reported Retained, and its root stays owned.
pub const CHILD_MOB_STAND_DOWN_BUDGET: Duration = Duration::from_secs(10);

/// Budget the shutdown horizon reserves for joining retired supervisor
/// cleanups. Meta runs no lease-renewal or continuity-repair
/// supervisor, so nothing is ever retired and the phase completes at once;
/// the budget stays in the advertised horizon until the deletion sweep
/// removes the phase from the report.
pub const RETIRED_SUPERVISOR_JOIN_BUDGET: Duration = Duration::from_secs(2);

/// The identity runtime's lifecycle projection's share of the shutdown's
/// event drain window: half of it. The post-stop drain, which gives a turn
/// the shutdown interrupted its terminal console frame, and the metadata
/// settle keep the rest, however slow a lifecycle side effect is.
fn lifecycle_projection_share(drain_window: Duration) -> Duration {
    drain_window / 2
}

use meerkat_mob::SpawnMemberSpec;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::watch;

use crate::gateway_composition::streaming_listener;
use crate::mob_handle_runtime::MobRuntimeError;
use crate::runtime::RuntimeDecisionState;

use super::event_log::{
    EventLogHandle, EventLogIntakeEnded, EventLogRoom, LastFlush, not_awaited_line,
};
use super::types::{
    IdentityAuthorityReleaseOutcome, MemberMcpSettlement, MobStopOutcome,
    MobTerminalShutdownOutcome, RediscoverReport, RetiredSupervisorCleanupOutcome,
    ShutdownDrainReport, UnifiedRuntimeError, UnifiedRuntimeRunReport,
    UnifiedRuntimeShutdownReport,
};
use super::{MobEventIngress, UnifiedRuntime, discovery_spec_to_spawn_spec};

/// The `HostLoopCrash` detail for a `run_failed` agent event.
///
/// meerkat's `RunFailed` carries its failure truth as the typed
/// `error_report { class, reason, message }` and the projected payload keeps
/// it, so name it here: for a non-retryable provider failure (a 401 on a bad
/// key) meerkat itself logs nothing at warn or above, which makes this ERROR
/// line the only place an operator reading logs learns WHY the run failed.
/// A payload without a report (a producer that predates it, or a
/// payload-less envelope) falls back to the bare event id the line always
/// carried.
pub(super) fn run_failed_crash_error(
    event_id: &str,
    payload: Option<&serde_json::Value>,
) -> String {
    fn string_field(value: Option<&serde_json::Value>) -> Option<&str> {
        value.and_then(serde_json::Value::as_str)
    }
    let mut detail = format!("agent run failed (event_id: {event_id})");
    let Some(report) = payload.and_then(|payload| payload.get("error_report")) else {
        return detail;
    };
    if let Some(class) = string_field(report.get("class")) {
        detail.push_str(&format!(" class={class}"));
    }
    if let Some(reason_type) = string_field(
        report
            .get("reason")
            .and_then(|reason| reason.get("reason_type")),
    ) {
        detail.push_str(&format!(" reason={reason_type}"));
    }
    if let Some(message) = string_field(report.get("message")) {
        detail.push_str(&format!(": {message}"));
    }
    detail
}

/// Reset the resolved mob `mob` and run its own discovery again (see
/// [`UnifiedRuntime::rediscover`] for the steps): its own roster, discovery,
/// managed edges and edge policy. A failure is reported on the host's
/// error hook, whichever mob it was.
///
/// A candidate launch certifies a composition without acting for it. A
/// rediscover resets the mob, which retires every member, before it asks
/// the discovery and spawns what that names: a candidate with a discovery
/// is refused before the reset, and the error hook is not told
/// ([`MobRuntimeError::is_candidate_launch_refusal`]). With no discovery
/// there is nothing to rediscover, for any launch.
pub(super) async fn rediscover_in(
    mob: &super::MobEntryRef<'_>,
) -> Result<Option<RediscoverReport>, MobRuntimeError> {
    if mob.entry().discovery.is_some() && !mob.speaks_for_composition() {
        return Err(MobRuntimeError::candidate_launch_refusal(
            crate::mob_handle_runtime::CANDIDATE_LAUNCH_REDISCOVERS_NO_MOB,
        ));
    }
    match rediscover_steps(mob).await {
        Ok(report) => Ok(report),
        Err(err) => {
            mob.runtime()
                .fire_error(super::types::ErrorEvent::RediscoverFailure {
                    error: format!("{err}"),
                });
            Err(err)
        }
    }
}

async fn rediscover_steps(
    mob: &super::MobEntryRef<'_>,
) -> Result<Option<RediscoverReport>, MobRuntimeError> {
    let entry = mob.entry();
    let discovery = match &entry.discovery {
        Some(d) => d,
        None => return Ok(None),
    };
    if entry.identity_runtime_ref().is_some() {
        return Err(MobRuntimeError::InvalidConfig(
            "rediscover resets the whole mob and is unavailable with identity-first authority; use refresh_desired_topology"
                .to_string(),
        ));
    }

    // 1. Reset the mob: retires all, clears state, returns to Running
    entry
        .mob_runtime
        .handle()
        .reset()
        .await
        .map_err(MobRuntimeError::Mob)?;

    // 2. Re-run discovery (no pre-spawn context: PreSpawnHook is FnOnce)
    let specs = discovery.discover(serde_json::Value::Null).await;
    let spawn_specs: Vec<SpawnMemberSpec> =
        specs.iter().map(discovery_spec_to_spawn_spec).collect();
    let spawned: Vec<String> = spawn_specs.iter().map(|s| s.identity.to_string()).collect();

    // 3. Spawn discovered members (the default mob's post-spawn hook is
    //    told of the default mob's members)
    super::mob_ops::spawn_many_in(mob, spawn_specs).await?;

    // 4. Clear stale managed edges (old topology is gone after reset)
    entry.managed_dynamic_edges.write().await.clear();

    // 5. Reconcile edges
    let edges = mob.reconcile_edges().await;

    Ok(Some(RediscoverReport { spawned, edges }))
}

impl UnifiedRuntime {
    /// Reset the mob and re-run discovery + edge reconciliation.
    ///
    /// Sequence:
    /// 1. `MobHandle::reset()` — retires all members, clears projections,
    ///    restarts MCP servers, returns mob to Running state
    /// 2. Re-runs the stored `Discovery` (with `Value::Null` context since
    ///    `PreSpawnHook` is consumed at boot and cannot be replayed)
    /// 3. Spawns discovered members via `spawn_many`
    /// 4. Clears managed dynamic edges (stale after reset)
    /// 5. Runs edge reconciliation if `EdgeDiscovery` is configured
    ///
    /// Returns `None` if no `Discovery` is configured (nothing to rediscover).
    ///
    /// This is the default mob's form of the operation: it resets and
    /// rediscovers the mob the launch names.
    ///
    /// A candidate launch with a discovery resets and rediscovers no mob:
    /// the call is refused before the reset
    /// ([`MobRuntimeError::is_candidate_launch_refusal`]). It does not ask
    /// its discovery at its start either.
    pub async fn rediscover(&self) -> Result<Option<RediscoverReport>, MobRuntimeError> {
        rediscover_in(&self.default_mob_resolved()).await
    }

    pub async fn run<F>(
        &self,
        listener: tokio::net::TcpListener,
        decisions: RuntimeDecisionState,
        shutdown_signal: F,
    ) -> UnifiedRuntimeRunReport
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let app = served_by(&listener, self.build_reference_app_router(decisions));
        let serve = axum::serve(streaming_listener(listener), app)
            .with_graceful_shutdown(shutdown_signal)
            .into_future();
        let serve_result = self.serve_while_draining(serve).await;
        let shutdown = self.shutdown().await;
        UnifiedRuntimeRunReport {
            serve_result,
            shutdown,
        }
    }

    pub async fn serve(
        &self,
        listener: tokio::net::TcpListener,
        decisions: RuntimeDecisionState,
    ) -> std::io::Result<()> {
        let app = served_by(&listener, self.build_reference_app_router(decisions));
        self.serve_while_draining(axum::serve(streaming_listener(listener), app).into_future())
            .await
    }

    /// Drive `serve` while the mob events drain every 25 ms, earlier on a
    /// turn's first text, a full router or a drain that left events queued
    /// ([`pause_before_next_drain`]).
    ///
    /// A drain can wait for room in the event log, so it runs beside the
    /// server rather than between its polls: a slow or stalled store holds
    /// up neither new connections nor the graceful-shutdown signal. When
    /// serving ends during a drain, the drain is told to stop and awaited.
    /// It stops before it takes its next event, at once when it is waiting
    /// for room, and is never cut off in the middle of an event; the
    /// shutdown's drains take the rest.
    async fn serve_while_draining<T>(&self, serve: impl Future<Output = T>) -> T {
        tokio::pin!(serve);
        let (stop, stopping) = watch::channel(false);
        let mut more_queued = false;
        loop {
            tokio::select! {
                result = &mut serve => return result,
                () = pause_before_next_drain(more_queued, &self.first_text_ready) => {
                    let drain = self.drain_mob_agent_events_until(Some(&stopping));
                    tokio::pin!(drain);
                    tokio::select! {
                        result = &mut serve => {
                            stop.send_replace(true);
                            let _ = drain.await;
                            return result;
                        }
                        end = &mut drain => {
                            more_queued = matches!(end, Ok(DrainEnd::MoreQueued));
                        }
                    }
                }
            }
        }
    }

    /// Spawn a detached task that periodically drains mob agent events and
    /// projects them onto the ConsoleEventStore. Returns a [`tokio::task::JoinHandle`] -
    /// callers that manage graceful shutdown should abort it before stopping
    /// the runtime.
    ///
    /// Use this when embedding [`UnifiedRuntime`] inside a host-owned axum
    /// server (so [`Self::serve`]'s built-in drain loop isn't running).
    /// Without this task the mob event router fills up, agent turns never
    /// reach the console SSE stream, and event-log consumers miss events.
    /// It drains every 25 ms, earlier on first text or a full router and
    /// at once after a drain that left more events queued.
    pub fn spawn_event_drain_task(self: std::sync::Arc<Self>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut more_queued = false;
            loop {
                pause_before_next_drain(more_queued, &self.first_text_ready).await;
                if self.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                match self.drain_mob_agent_events_until(None).await {
                    Ok(end) => more_queued = end == DrainEnd::MoreQueued,
                    Err(err) => {
                        more_queued = false;
                        if matches!(err, UnifiedRuntimeError::RuntimeShuttingDown) {
                            break;
                        }
                        // Transient drain failures are logged but don't stop the
                        // task: the next tick will try again.
                        tracing::warn!(error = %err, "mob agent event drain tick failed");
                    }
                }
            }
        })
    }

    /// How long [`Self::shutdown`] may legitimately take.
    ///
    /// **Bound your wait on this, not on a generic stage timeout.** Shutdown
    /// covers two provider-callback windows, runtime event and mob drains,
    /// bounded RPC/HTTP/stdout phases, and process-reap margin. A caller that
    /// gives it less is not detecting a hang - it is interrupting work the
    /// runtime is bounded to finish, and abandoning the wait does not stop it:
    /// the shutdown keeps running while the caller proceeds to exit, which is
    /// how cleanup gets killed mid-flight.
    ///
    /// This exists because the number was already published, documented and
    /// arithmetically asserted - and two independent consumers still bounded it
    /// 4x and 11x too tightly on the same night (2026-08-31), each by applying
    /// an ordinary host stage timeout. A `pub const` in a module they had no
    /// reason to open was not discoverable at the point of use. This method is
    /// reachable from the value they already hold and are about to shut down.
    ///
    /// The stdio surface has always advertised its horizon over the wire via
    /// `stdio_shutdown_horizon_ms`; this is the embedder's equivalent.
    ///
    /// ```no_run
    /// # async fn example(runtime: meerkat_meta::UnifiedRuntime) {
    /// tokio::time::timeout(runtime.shutdown_horizon(), runtime.shutdown())
    ///     .await
    ///     .expect("shutdown exceeded its own published horizon");
    /// # }
    /// ```
    #[must_use]
    pub fn shutdown_horizon(&self) -> Duration {
        crate::gateway_composition::GATEWAY_RUNTIME_SHUTDOWN_TIMEOUT
    }

    /// Retained module cleanup as its process owners see it. `None` while the
    /// module runtime is busy (for example inside its own shutdown): an
    /// absent observation, never a settled one.
    pub fn try_module_cleanup_observation(
        &self,
    ) -> Option<crate::runtime::ModuleCleanupObservation> {
        self.module_runtime
            .try_lock()
            .ok()
            .map(|runtime| runtime.module_cleanup_observation())
    }

    pub async fn shutdown(&self) -> UnifiedRuntimeShutdownReport {
        // Bootstrap can shut down on several error branches. Keep the full
        // teardown future out of each caller's frame on the successful path.
        crate::boxed_future::boxed(|| self.shutdown_with_root_budget(MOB_TERMINAL_SHUTDOWN_BUDGET))
            .await
    }

    /// [`Self::shutdown`] with `root_budget` bounding the mob actor's
    /// terminal teardown in place of [`MOB_TERMINAL_SHUTDOWN_BUDGET`]. The
    /// child stand-down keeps [`CHILD_MOB_STAND_DOWN_BUDGET`].
    pub(super) async fn shutdown_with_root_budget(
        &self,
        root_budget: Duration,
    ) -> UnifiedRuntimeShutdownReport {
        // The close begins under the bootstrap completion's gate: a running
        // publication finishes first, and every later one is refused.
        self.close_gate.close();
        self.shutting_down.store(true, Ordering::SeqCst);
        // No peer message of another mob of this process wakes a member of
        // a runtime that is closing: its links go first.
        self.close_cross_mob_links();
        // So do the links of every other mob of this host, and no entry of
        // such a mob is begun once its table reads this (a pass that is
        // making one puts it in, and the table's close ends it).
        self.other_mobs().begin_close();
        // Nothing is delivered once teardown starts: stop the mob
        // announcement dispatcher first, whichever surface composed it.
        // Stopping is idempotent; a gateway may already have stopped it.
        if let Some(announcements) = self.mob_announcements() {
            announcements.stop();
        }
        // Close delivery before any teardown can release authority. Take
        // the bounded set under the admission lock, then wait outside it.
        let delivery_settlement = {
            let mut modules = self.module_runtime.lock().await;
            let claims = self
                .state_dir_claims
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            modules.begin_delivery_drain(&claims)
        };
        // The liveness probe is observation only. Abort it before anything
        // can quiesce the mob actor so an intentional shutdown stall cannot
        // page a false ActorLoopStalled.
        if let Some(task) = self.default_mob().actor_loop_probe_task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
        // The continuity mirror writes its last copy while the mob still
        // serves reads; the mirror's own deadline bounds the wait.
        let continuity_mirror = self.default_mob().continuity_mirror.lock().await.take();
        if let Some(mirror) = continuity_mirror {
            let counts = mirror.stop().await;
            tracing::info!(
                writes = counts.writes.load(Ordering::Relaxed),
                failures = counts.failures.load(Ordering::Relaxed),
                "continuity mirror stopped"
            );
        }
        // The fact tail owns only a lossy wake projection, so shutdown does
        // not drain it. Abort and join the sole runtime-owned task before
        // taking down the authoritative WorkGraph-bearing mob runtime.
        if let Some(task) = self
            .default_mob()
            .workgraph_fact_tail_task
            .lock()
            .await
            .take()
        {
            task.abort();
            let _ = task.await;
        }
        if let Some(observer) = self.agent_memory_observer_task.lock().await.take() {
            observer.abort_and_join().await;
        }
        if let Some(task) = self.agent_memory_steward_task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
        // Reconnect probes are observation accelerants only, but they own
        // sockets and may be mid-authentication. Stop and join the sole task
        // before closing the listener or quiescing member/session authority.
        if let Some(task) = self.remote_host_reconnect_task.lock().await.take() {
            abort_and_join_remote_host_reconnect(task).await;
        }
        // Stop accepting cross-mob control RPC before the mob quiesces so a
        // late inbound wire/inject cannot race member teardown.
        if let Some(task) = self.cross_mob_control_task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
        let identity_runtime = self.identity_runtime_ref().cloned();
        if let Some(identity_runtime) = identity_runtime.as_ref() {
            // Close request admission before background work is drained. A
            // caller may disappear while its lazy wake is in flight; the
            // runtime, not the caller, owns that task to its end.
            identity_runtime.close_foreground_operations();
        }
        if let Some(identity_runtime) = identity_runtime.as_ref() {
            // Background hydration owns concrete member creation/resume work;
            // stop and join it before quiescing the mob actor.
            identity_runtime.cancel_identity_bootstrap().await;
            // Foreground request tasks can share the same materialization and
            // lifecycle locks. Join them after the warmer has stopped and
            // before the mob actor is taken down.
            identity_runtime.join_foreground_operations().await;
        }
        // The identity runtimes of the host's other mobs close the same
        // way, before any mob's actor is taken down.
        self.other_mobs().close_identity_requests().await;
        if let Some(task) = self.implicit_delegate_retirement_task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }

        // Phase 1: Drain in-flight events
        let drain_start = std::time::Instant::now();
        // Phase 1 and the post-stop drain before Phase 3 share this window:
        // the published shutdown horizon counts one event drain.
        let drain_deadline = tokio::time::Instant::from_std(drain_start) + self.drain_timeout;
        // The console events this shutdown's drains project follow this
        // position; the post-stop drain makes each of them durable.
        let console_drain_position = self.console_events.latest_event_id().await;
        let mut drained_count = 0_usize;
        // The identity runtime's lifecycle projection drains in the same
        // window, before the mob stops: it runs the side effects of the
        // lifecycle steps Core journaled (the retirement hook, the
        // distillation of a retired session, the exit interview,
        // `after_create`), then stops. It takes its share of the window
        // only: the post-stop drain and the metadata settle below keep the
        // rest, however slow a side effect is. What it does not reach in its
        // share runs at the next start, from its durable cursor.
        let lifecycle_projection_deadline = tokio::time::Instant::from_std(drain_start)
            + lifecycle_projection_share(self.drain_timeout);
        let lifecycle_projection_stop = async {
            if let Some(identity_runtime) = identity_runtime.as_ref() {
                identity_runtime
                    .stop_lifecycle_projection(lifecycle_projection_deadline)
                    .await;
            }
            // The other mobs' projections stop in the same share of the
            // window.
            self.other_mobs()
                .stop_identity_lifecycle_projections(lifecycle_projection_deadline)
                .await;
        };
        let event_drain = tokio::time::timeout(self.drain_timeout, async {
            loop {
                if self.drain_mob_agent_events().await.is_err() {
                    break;
                }
                let ingress = self.mob_event_ingress.lock().await;
                if ingress.is_none() {
                    break;
                }
                drop(ingress);
                drained_count += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
                if drained_count > 1 {
                    break;
                }
            }
        });
        let (drain_result, ()) = tokio::join!(event_drain, lifecycle_projection_stop);
        let drain = ShutdownDrainReport {
            drained_count,
            timed_out: drain_result.is_err(),
            drain_duration_ms: drain_start.elapsed().as_millis() as u64,
        };

        // Phase 2: Stop the mob actor while its router/module dependencies
        // are still alive. Closing them first can race Stop against an
        // already-dropped actor reply channel under teardown pressure.
        // The Stop holds the members' run starts and leaves the runs they are
        // in running: the terminal Shutdown below decides each one, keeping a
        // durable member's in-flight run and eligible queued input for its
        // next start and ending the others. Without a drain window this is
        // the drain's own Stop with a zero window; after a drain the mob is
        // already Stopped and this Stop is refused as such, which counts as
        // stopped. A mob that has completed is refused a Stop as well (the
        // machine stops a running mob alone) and counts as stopped: its
        // members are archived, and the terminal Shutdown below is admitted
        // from Completed.
        // Any other refusal stays Err: the gates below (detaching identity
        // authority, terminal teardown) are conservative on a mob that did
        // not quiesce. Phases 3 and 4 continue either way. A candidate launch
        // stops nothing ([`Self::stop_mob_unless_candidate`]).
        let stop_started = std::time::Instant::now();
        let mob_stop = self
            .stop_mob_unless_candidate(meerkat_mob::StopOptions::default().leave_runs_running())
            .await;
        let stop_elapsed = stop_started.elapsed();
        let stop_cut_while_waiting_on = mob_stop.cut_while_waiting_on;
        let mob_stop = mob_stop.result;
        // Shutdown is terminal: the delivery owner stops with the mob rather
        // than when the last runtime clone happens to drop. Undelivered rows
        // stay pending in the durable inbox.
        self.default_mob().mob_runtime.stop_runtime_delivery();
        // Terminal as well: no member is built or admitted after Stop, and
        // the builder's tool slots otherwise keep the whole composition alive.
        self.default_mob().mob_runtime.release_composition_slots();

        // Meta holds no identity lease authority: Core owns every
        // member binding, so there is no grant to release here.
        let identity_authority_release = IdentityAuthorityReleaseOutcome::NotConfigured;
        if mob_stop.is_ok() {
            // Break the MobRuntime <-> IdentityRuntime authority cycle only
            // after the mob is stopped; the runs it left running end, or are
            // kept, in the terminal teardown below. This is required for
            // failed builders to release persistent topology/store locks
            // before returning Err; on a failed mob stop the authority
            // deliberately stays attached. The mob's one identity runtime
            // slot is cleared for every holder of its plane.
            self.default_mob()
                .mob_runtime
                .clear_identity_runtime_authority();
        }

        // `stop` quiesces members but keeps the mob actor - and its
        // `{mob_id}/__mob_supervisor__` in-proc route - alive for resume.
        // UnifiedRuntime shutdown is terminal, and meerkat 0.8.23 refuses
        // route displacement, so a same-process cold replacement for this mob
        // id must observe the name actually freed. Drive the mob's own
        // terminal teardown (which retires the supervisor route) only AFTER
        // identity authority is detached. Core reports which member bindings
        // remain outstanding. Its actor must also return to release its store.
        let mob_terminal_shutdown = if mob_stop.is_ok() {
            self.shutdown_mob_actor(root_budget).await
        } else {
            MobTerminalShutdownOutcome::SkippedMobStopFailed
        };

        // Durable child mobs stand down after the root mob, which a failed
        // root stop skips because children may still be running. Their root
        // claim is released only after a proven stand-down. Their window
        // starts now: a root teardown that spent its whole budget must not
        // leave them an expired deadline.
        let child_mob_stand_down = if mob_stop.is_ok() {
            self.default_mob()
                .mob_runtime
                .stand_down_child_mobs(std::time::Instant::now() + CHILD_MOB_STAND_DOWN_BUDGET)
                .await
        } else if self.default_mob().mob_runtime.owns_child_mob_root() {
            crate::child_mob_storage::ChildMobStandDownOutcome::SkippedMobStopFailed
        } else {
            crate::child_mob_storage::ChildMobStandDownOutcome::NotConfigured
        };
        // The skip above changes nothing here: it is said once, with what was
        // observed of the stop.
        if let Err(stop_error) = &mob_stop {
            Self::warn_mob_teardown_skipped(
                &self.default_mob().mob_runtime,
                stop_error,
                stop_cut_while_waiting_on,
                stop_elapsed,
                &mob_terminal_shutdown,
                &child_mob_stand_down,
            );
        }

        // The member teardown above is bounded, so it can end before a stdio
        // close's own bound, and an agent's release of its MCP router is not a
        // cleanup receipt. Start every member MCP close in custody and wait
        // for each native outcome before any cleanup is reported: only a close
        // that reported settled counts as complete.
        let member_mcp_settlement = self.settle_member_mcp().await;

        // The terminal teardown above ends a member's in-flight run (or, for
        // a durable member, suspends it for its next start) after Phase 1
        // drained, so the run's terminal reaches the router only now. Drain
        // once more and make the console frames durable before the router
        // closes and the live projection detaches, or a turn the shutdown
        // interrupted never gets its terminal frame.
        self.drain_terminal_events_after_stop(drain_deadline, console_drain_position)
            .await;

        // Phase 3: Close event router
        self.close_event_router().await;
        // The aborted structural-events subscription's last cursor write may
        // still run on the metadata store's own task (cursor writes are
        // coalesced off the caller). It lands within what is left of the
        // drain window; dropped with the runtime it would poison the
        // cursor's host store scope in this process, and the next start
        // would replay the events after the previous cursor.
        let _ = tokio::time::timeout_at(
            drain_deadline,
            self.persistent_metadata.settle_detached_writes(),
        )
        .await;
        // The final module snapshot, taken under the same lock as settlement,
        // counts any dispatches that outlive the drain window.
        let _ = tokio::time::timeout_at(drain_deadline, delivery_settlement).await;
        // A runtime that keeps the gating owner's state in its metadata
        // store writes the last state before the modules stop, within what
        // is left of the drain window.
        let _ = tokio::time::timeout_at(drain_deadline, self.stop_gating_persistence()).await;
        // The router's close closed the event log's intake, and the log
        // then writes what it still holds in one last flush. Wait for that
        // flush here, within what is left of the drain window: a host may
        // close its store's client as soon as this call returns, and a
        // flush that ran after it would lose the batch.
        self.await_event_log_last_flush(drain_deadline).await;

        // The runtime owns the console projector. Detach its live source after
        // draining runtime events so closed runtimes cannot retain discovery tasks.
        if let Some(projection) = self.console_projection.get() {
            projection.unregister_runtime("default");
        }
        // Console schedule fires stop with the Console they send through.
        self.console_schedule_doors.clear();
        // The members' questions stop with the Console they are shown on.
        self.stop_ask_user();

        // Phase 4: Shutdown modules
        let module_shutdown = self.module_runtime.lock().await.shutdown();
        if !module_shutdown.delivery_settlement.is_drained() {
            tracing::warn!(
                delivery_settlement = ?module_shutdown.delivery_settlement,
                "delivery tasks retain custody after the shutdown deadline"
            );
        }
        // No supervisor is ever retired (see
        // `RETIRED_SUPERVISOR_JOIN_BUDGET`).
        let retired_supervisor_cleanup = RetiredSupervisorCleanupOutcome::NothingPending;
        // The shutdown ran to its end: a later drop has nothing to hand over.
        // Entering shutdown alone never disarms the drop path.
        self.teardown_settled.store(true, Ordering::SeqCst);
        // A mob runtime that stood down cleanly released its share of the
        // state directory's claim. This runtime's own share ends with the
        // shutdown that covered it. Each outstanding delivery keeps its own
        // share through settlement, even if this runtime is dropped.
        if !self.default_mob().mob_runtime.holds_state_dir_claims() {
            self.state_dir_claims
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        }
        // The members' inboxes are gone: so are the routes between them and
        // the members of other mobs of this process.
        self.clear_cross_mob_wake_routes();
        // The entries of the other mobs of this host go with the runtime:
        // each clears its own part of the link table and ends the tasks
        // that served its mob. Their actors are the mob set's to stand down.
        self.other_mobs().close().await;
        UnifiedRuntimeShutdownReport {
            drain,
            module_shutdown,
            mob_stop,
            identity_authority_release,
            retired_supervisor_cleanup,
            mob_terminal_shutdown,
            child_mob_stand_down,
            member_mcp_settlement,
        }
    }

    /// Shutdown's post-stop drain: at most two drain passes 50 ms apart, as
    /// in Phase 1, then the console projection of every event this
    /// shutdown's drains appended after `console_drain_position`, all
    /// within `deadline`. Projection dedupes on the source event id, so
    /// frames the live projection already wrote are not written twice.
    async fn drain_terminal_events_after_stop(
        &self,
        deadline: tokio::time::Instant,
        console_drain_position: Option<String>,
    ) {
        let drained = tokio::time::timeout_at(deadline, async {
            for pass in 0..2 {
                if pass > 0 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if self.drain_mob_agent_events().await.is_err()
                    || self.mob_event_ingress.lock().await.is_none()
                {
                    break;
                }
            }
            let Some(projection) = self.console_projection.get() else {
                return;
            };
            let events = match self
                .console_events
                .replay_all(console_drain_position.as_deref())
                .await
            {
                Ok(events) => events,
                // The position aged out of the replay buffer: project all
                // the buffer still holds.
                Err(_) => self
                    .console_events
                    .replay_all(None)
                    .await
                    .unwrap_or_default(),
            };
            if let Err(error) = projection.project_runtime_events("default", events).await {
                tracing::warn!(
                    %error,
                    "shutdown could not persist every console frame of its final drain"
                );
            }
        })
        .await;
        if drained.is_err() {
            tracing::warn!(
                "shutdown's post-stop event drain reached the end of the event drain window"
            );
        }
    }

    /// The members' MCP servers, closed through the custody the gateway
    /// composed them under, with each close's native outcome. Each wait ends
    /// at the deadline Meerkat derives from the closes it started, within
    /// [`MEMBER_MCP_SETTLEMENT_BUDGET`](crate::member_mcp_custody::MEMBER_MCP_SETTLEMENT_BUDGET).
    /// Safe to repeat: a gateway's executor-exit boundary runs
    /// [`Self::settle_member_mcp_to_exit`] after it.
    pub(crate) async fn settle_member_mcp(&self) -> MemberMcpSettlement {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(custody) = self.default_mob().mob_runtime.member_mcp_custody() {
            return custody.settle().await;
        }
        MemberMcpSettlement::NothingOwned
    }

    /// The member MCP settlement at a gateway's executor-exit boundary: as
    /// [`Self::settle_member_mcp`], except that a close still pending at its
    /// deadline is waited for until its native outcome reports. Nothing
    /// settles these closes after it, so no deadline ends its wait; a close
    /// that needed the wait still counts under `deadline`.
    pub(crate) async fn settle_member_mcp_to_exit(&self) -> MemberMcpSettlement {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(custody) = self.default_mob().mob_runtime.member_mcp_custody() {
            return custody.settle_to_exit().await;
        }
        MemberMcpSettlement::NothingOwned
    }

    /// The mob actor's terminal teardown, once: meerkat 0.8.51's
    /// `shutdown_with_report` owns its convergence (stuck retirements, held
    /// unregisters and in-flight runs are settled or reported, not retried),
    /// bounded by `budget` ([`MOB_TERMINAL_SHUTDOWN_BUDGET`] in production).
    /// Its report is final: Meta never follows or rewrites a member's
    /// outcome after it. A candidate launch's teardown keeps every member's
    /// work as the store holds it
    /// ([`crate::MobRuntime::mob_shutdown_options`]).
    ///
    /// The actor answers the Shutdown first and drops what it owns after,
    /// Core's execution custody of the runtime store among it
    /// (`MobHandle::actor_task_watch`). A teardown that completed, or found
    /// the actor already ended, waits within the same budget for the actor's
    /// task to return. Once the actor returns it holds nothing of the mob,
    /// so after a teardown that settled every member the runtime's own
    /// drop releases that custody and a successor that composes on the same
    /// state directory in this process is not refused as in use. A member
    /// unregister the teardown reports pending, and an actor still exiting at
    /// the deadline, keep the custody until they end.
    async fn shutdown_mob_actor(&self, budget: Duration) -> MobTerminalShutdownOutcome {
        let deadline = std::time::Instant::now() + budget;
        // The watch holds no store handle and reports the task's end
        // whenever it is taken.
        let mut actor_task = self.mob_handle().actor_task_watch();
        match self
            .mob_handle()
            .shutdown_with_report(
                self.default_mob()
                    .mob_runtime
                    .mob_shutdown_options(deadline),
            )
            .await
        {
            Ok(report) => {
                if !report.is_clean() {
                    tracing::warn!(
                        members = ?report.members,
                        budget_ms = u64::try_from(budget.as_millis()).unwrap_or(u64::MAX),
                        "mob terminal shutdown completed with members it could not settle \
                         within its budget"
                    );
                }
                match Self::await_mob_actor_exit(&mut actor_task, deadline).await {
                    meerkat_mob::MobActorTaskWait::Returned => {
                        MobTerminalShutdownOutcome::Completed(report)
                    }
                    meerkat_mob::MobActorTaskWait::Lost => {
                        MobTerminalShutdownOutcome::ActorTaskLost(report)
                    }
                    _ => MobTerminalShutdownOutcome::ActorExitPending(report),
                }
            }
            // Concurrent shutdowns join the draining actor and get its report.
            // A closed channel gives no evidence of member settlement, even
            // when the actor has since returned.
            Err(
                meerkat_mob::MobError::ActorCommandChannelClosed
                | meerkat_mob::MobError::ActorReplyChannelClosed,
            ) => {
                let _ = Self::await_mob_actor_exit(&mut actor_task, deadline).await;
                MobTerminalShutdownOutcome::AlreadyShutDown
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "mob terminal shutdown after stop was refused; the supervisor in-proc \
                     route may remain registered until process exit"
                );
                MobTerminalShutdownOutcome::Refused {
                    error: error.to_string(),
                }
            }
        }
    }

    /// Only a normal return confirms the actor dropped its store handles.
    async fn await_mob_actor_exit(
        actor_task: &mut meerkat_mob::MobActorTaskWatch,
        deadline: std::time::Instant,
    ) -> meerkat_mob::MobActorTaskWait {
        use meerkat_mob::MobActorTaskWait;
        let exit =
            tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), actor_task.wait())
                .await
                .unwrap_or(MobActorTaskWait::Pending);
        match exit {
            MobActorTaskWait::Returned => {}
            MobActorTaskWait::Lost => tracing::warn!(
                "the mob actor's task ended without returning; what it held is not attested"
            ),
            _ => tracing::warn!(
                "the mob actor was still exiting when its terminal teardown budget ran out; \
                 it keeps the runtime store's execution custody until it has exited"
            ),
        }
        exit
    }

    /// Stop the mob for teardown: [`MobStopOutcome::Stopped`], or the stop's
    /// refusal as [`MobStopOutcome::Failed`].
    ///
    /// This Stops the mob on any launch, a candidate launch
    /// (`CompositionAuthority::NonAuthoritative`) included: the Stop journals
    /// `MobStopped` in the shared mob store and fails pending spawns, cancels
    /// pending peer deliveries and closes kickoff origins. An embedder must
    /// not call it on a candidate launch; [`Self::shutdown`] is the
    /// candidate-safe teardown, which on a candidate stops nothing and runs
    /// the keep Shutdown alone.
    ///
    /// Since MobKit 0.8.46 this never returns
    /// [`MobStopOutcome::ProceededWithoutInterrupt`]: that degraded a
    /// `Runtime not ready: attached` refusal from meerkat's old stop
    /// interrupt path, which meerkat 0.8.51's Stop no longer takes. The
    /// variant (and [`super::types::ErrorEvent::MobStopProceededWithoutInterrupt`]) stays
    /// for wire and SDK compatibility.
    pub async fn stop_mob_for_teardown(&self) -> MobStopOutcome {
        let outcome = match self.stop_mob().await {
            Ok(()) => MobStopOutcome::Stopped,
            Err(error) => MobStopOutcome::Failed(error),
        };
        // Teardown: no delivery may be applied to the stopped mob.
        self.default_mob().mob_runtime.stop_runtime_delivery();
        outcome
    }

    /// Stop the mob, settling its active flow runs first when they hold the
    /// Stop (see [`super::mob_stop`]). meerkat 0.8.51's Stop settles member
    /// work itself, so nothing here cancels member work or re-sends the stop
    /// on a timer; any other refusal is returned as is.
    async fn stop_mob(&self) -> Result<(), MobRuntimeError> {
        self.stop_mob_with(meerkat_mob::StopOptions::default())
            .await
            .result
    }

    /// [`Self::stop_mob_with`] for a shutdown's teardown, where a candidate
    /// launch stops nothing: a Stop, even one that leaves every run running,
    /// journals `MobStopped` in the shared mob store and fails pending
    /// spawns, cancels pending peer deliveries and closes kickoff origins.
    /// A candidate's teardown is its keep Shutdown alone, from Running
    /// ([`crate::MobRuntime::mob_shutdown_options`]); it counts as stopped.
    ///
    /// A mob that has completed counts as stopped too. It archived every
    /// member when it completed, so a Stop has no member work left to
    /// quiesce, and the mob machine has a Stop from Running alone; its
    /// terminal Shutdown is admitted from Completed, so the teardown goes on
    /// as for a mob this stopped. The machine's own refusal of the Stop says
    /// so, not a phase read before the Stop: a mob that completes between
    /// such a read and the Stop is refused all the same.
    async fn stop_mob_unless_candidate(
        &self,
        options: meerkat_mob::StopOptions,
    ) -> super::mob_stop::StopAttempt {
        if !self.speaks_for_composition() {
            tracing::info!(
                "candidate launch: the mob is not stopped before its keep shutdown, so no stop \
                 is journaled in the shared mob store"
            );
            return super::mob_stop::StopAttempt::answered(Ok(()));
        }
        let attempt = self.stop_mob_with(options).await;
        if attempt
            .result
            .as_ref()
            .is_err_and(stop_refused_for_a_completed_mob)
        {
            // The machine answered the Stop, so nothing was cut short.
            return super::mob_stop::StopAttempt::answered(Ok(()));
        }
        attempt
    }

    /// [`Self::stop_mob`] with `options` for the mob's Stop: its result, and
    /// what the stop was waiting on if its budget ran out.
    async fn stop_mob_with(
        &self,
        options: meerkat_mob::StopOptions,
    ) -> super::mob_stop::StopAttempt {
        // A stopped mob holds no link to another mob of this process.
        self.close_cross_mob_links();
        super::mob_stop::attempt_settle_flow_runs_then_stop(
            &super::mob_stop::HandleStopTarget(&self.mob_handle(), options),
            super::mob_stop::MOB_STOP_FLOW_SETTLE_BUDGET,
        )
        .await
    }

    /// The one warning of a shutdown that skips the mob's terminal teardown
    /// because the mob's stop did not complete. It changes nothing: the
    /// skip, the report and every later phase are as they were.
    ///
    /// It says only what was observed, and nothing of the stop error's own
    /// text: a kind, ids, counts and typed states. The field `stop` says how
    /// the stop ROUTINE ended ([`super::mob_stop::stop_end`]), which is not
    /// always an answer to a Stop: the routine also subscribes, lists and
    /// cancels. Where its bound ran out with nothing recorded, "the mob did
    /// not answer within the bound", and `stop_was_waiting_on` names the one
    /// thing it had asked and had no answer to: the line does not say that a
    /// Stop ran, runs or will finish, and does not call it refused. The
    /// mob's lifecycle is printed as its handles read it when the line is
    /// written, without asking the actor: a snapshot of what the actor last
    /// published, which may change the next instant, and in which "a Stop
    /// owed" covers a Stop that began and failed as well as one in progress,
    /// and "nothing owed" covers a Stop that is queued as well as one that
    /// was refused. `actor_failure_read_now` says whether those handles read
    /// a failure the actor stopped with (it fail-stopped, or its task ended
    /// while the mob was live): a mob in that state admits no command, a
    /// Stop included, until a restart recovers it.
    ///
    /// It takes the mob's runtime from its caller and reads no mob of its
    /// own: the shutdown that calls it is the one that says which mob.
    pub(crate) fn warn_mob_teardown_skipped(
        mob_runtime: &crate::mob_handle_runtime::MobRuntime,
        stop_error: &MobRuntimeError,
        stop_cut_while_waiting_on: Option<super::mob_stop::StopWaitPoint>,
        stop_elapsed: Duration,
        mob_terminal_shutdown: &MobTerminalShutdownOutcome,
        child_mob_stand_down: &crate::child_mob_storage::ChildMobStandDownOutcome,
    ) {
        let end = super::mob_stop::stop_end(stop_error);
        let stop_was_waiting_on = stop_cut_while_waiting_on.map_or(
            "not_cut_by_the_bound",
            super::mob_stop::StopWaitPoint::as_str,
        );
        let lifecycle = mob_runtime.handle().lifecycle_observation();
        tracing::warn!(
            mob_id = %mob_runtime.mob_id(),
            stop = %end.kind.as_str(),
            stop_error_kind = %end.error_kind.as_str(),
            invalid_transition = %end.invalid_transition_label(),
            stop_was_waiting_on = %stop_was_waiting_on,
            stop_bound_ms = u64::try_from(super::mob_stop::MOB_STOP_FLOW_SETTLE_BUDGET.as_millis())
                .unwrap_or(u64::MAX),
            stop_elapsed_ms = u64::try_from(stop_elapsed.as_millis()).unwrap_or(u64::MAX),
            unsettled_flow_runs = end.unsettled_flow_runs,
            mob_terminal_shutdown = %mob_terminal_shutdown.diagnostic_label(),
            child_mob_stand_down = ?child_mob_stand_down,
            identity_authority_attached = mob_runtime.installed_identity_runtime().is_some(),
            lifecycle_phase_read_now = ?lifecycle.phase,
            owed_intent_read_now = ?lifecycle.owed_intent,
            // Whether the mob's actor had stopped with a failure on record
            // when the line was written: a fact, without the failure's text.
            actor_failure_read_now = lifecycle.failure.is_some(),
            "the mob's stop routine did not complete: the mob's terminal teardown is skipped, \
             and so is the stand-down of child mobs where this runtime owns a child root (the \
             field child_mob_stand_down says which); shutdown goes on to close the event router \
             and stop the modules"
        );
    }

    /// Let the mob's in-flight turns finish before a graceful shutdown:
    /// close this runtime's own ingress, stop the mob leaving every member's
    /// current run running, then wait until `until` for the run each member
    /// had ([`meerkat_mob::MobHandle::drain_stopped_runs`]). The
    /// [`Self::shutdown`] that must follow settles what is still running, as
    /// it does without a drain: its terminal Shutdown keeps a durable
    /// member's run and eligible queued input for the member's next start,
    /// and ends every other member's run.
    ///
    /// A mob that has completed has archived every member, so no run is in
    /// flight: its drain reports that it drained, with no member.
    ///
    /// In order it closes cross-mob control inbound, identity foreground
    /// operations (admission closed, bootstrap cancelled, operations
    /// joined; a wait on a turn's outcome keeps waiting, so a drained turn's
    /// caller hears how it ended), the actor-loop probe and runtime delivery.
    /// Each is a step
    /// [`Self::shutdown`] repeats, so that shutdown finds it done. The
    /// identity steps are bounded by `until`: a held member add or a roster
    /// pass still settling at `until` cuts the drain before its Stop
    /// ([`InFlightDrainOutcome::IdentityForegroundBusy`]), and the shutdown
    /// settles them inside its own budget. The event router and console
    /// projection, the continuity mirror, memory, WorkGraph, member MCP and
    /// the session runtime keep running through the drain.
    ///
    /// [`InFlightDrainOutcome::IdentityForegroundBusy`]: super::InFlightDrainOutcome::IdentityForegroundBusy
    pub async fn drain_in_flight_turns(
        &self,
        until: std::time::Instant,
    ) -> super::InFlightDrainReport {
        let started = std::time::Instant::now();
        let report = |outcome| super::InFlightDrainReport {
            outcome,
            window: until.saturating_duration_since(started),
            waited: started.elapsed(),
        };
        // Cross-mob control inbound closes first, as in shutdown: no late
        // wire or inject reaches the stopping mob.
        if let Some(task) = self.cross_mob_control_task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
        if let Some(identity_runtime) = self.identity_runtime_ref().cloned() {
            // Waiters on a turn's outcome keep waiting: the drained turns'
            // waiters report how they ended.
            identity_runtime.close_foreground_operations_for_drain();
            // Both waits can outlast the window (a held add holds the
            // bootstrap controller until it ends). Both are cancel-safe: the
            // stop requests are set before the controller lock is awaited,
            // and the join resumes in the shutdown.
            let settled = tokio::time::timeout_at(tokio::time::Instant::from_std(until), async {
                identity_runtime.cancel_identity_bootstrap().await;
                identity_runtime.join_foreground_operations().await;
            })
            .await
            .is_ok();
            if !settled {
                return report(super::InFlightDrainOutcome::IdentityForegroundBusy);
            }
        }
        // The liveness probe is observation only: a Stopped mob with long
        // turns must not page a false ActorLoopStalled.
        if let Some(task) = self.default_mob().actor_loop_probe_task.lock().await.take() {
            task.abort();
            let _ = task.await;
        }
        self.default_mob().mob_runtime.stop_runtime_delivery();
        // A candidate launch holds every stored member, so no run is in
        // flight to drain, and it stops nothing
        // ([`Self::stop_mob_unless_candidate`]).
        if !self.speaks_for_composition() {
            return report(super::InFlightDrainOutcome::Drained(
                meerkat_mob::MobRunDrainReport::default(),
            ));
        }
        match self
            .stop_mob_with(meerkat_mob::StopOptions::default().leave_runs_running())
            .await
            .result
        {
            Ok(()) => {}
            // A mob that has completed archived every member before it
            // entered Completed, so no run is in flight to drain: the drain
            // reports no member, as for a candidate launch above.
            Err(error) if stop_refused_for_a_completed_mob(&error) => {
                return report(super::InFlightDrainOutcome::Drained(
                    meerkat_mob::MobRunDrainReport::default(),
                ));
            }
            Err(error) => {
                return report(super::InFlightDrainOutcome::StopFailed {
                    error: error.to_string(),
                });
            }
        }
        tracing::info!(
            remaining_ms = u64::try_from(
                until
                    .saturating_duration_since(std::time::Instant::now())
                    .as_millis()
            )
            .unwrap_or(u64::MAX),
            "in-flight drain: the mob is stopped with its members' runs left running; waiting for them"
        );
        match self.mob_handle().drain_stopped_runs(until).await {
            Ok(drained) => report(super::InFlightDrainOutcome::Drained(drained)),
            Err(error) => report(super::InFlightDrainOutcome::DrainFailed {
                error: error.to_string(),
            }),
        }
    }

    /// Drain pending agent/module events from the mob event router and
    /// project them onto the ConsoleEventStore + event log. Callers that
    /// embed `UnifiedRuntime` inside their own axum server (rather than
    /// using `.serve()`) must poll this periodically — typically via
    /// [`UnifiedRuntime::spawn_event_drain_task`] — or console/event-log
    /// consumers will never see agent responses.
    ///
    /// A call takes the backlog it finds on entry; events that arrive while
    /// it runs wait for the next call. It takes an event only once the event
    /// log, when one is configured, has room for it, so this call (and
    /// [`UnifiedRuntime::subscribe_events`], which drains first) can wait on
    /// the event log store: a slow store slows the drain and the console
    /// projection it also feeds, and a store that never answers holds it
    /// until shutdown closes the log's intake (a shutdown whose drain window
    /// ends with events still queued reports `drain.timed_out`, and its
    /// cleanup is not attested). The wait is cancel-safe: a drain cut off
    /// while it waits for room has taken nothing. A host loop that awaits a
    /// drain inside a `select!` handler must race it against its own
    /// shutdown signal, or a stalled store keeps that loop from seeing the
    /// signal.
    pub async fn drain_mob_agent_events(&self) -> Result<(), UnifiedRuntimeError> {
        if self.drain_mob_agent_events_until(None).await? == DrainEnd::MoreQueued {
            // The serving drain may have spent its wake while this request
            // held the router. Hand the remainder back after releasing it.
            self.first_text_ready.notify_one();
        }
        Ok(())
    }

    /// [`Self::drain_mob_agent_events`], stopping before it takes its next
    /// event once `stop` is raised: between events, never in the middle of
    /// one. It says whether it left events queued after taking its backlog.
    async fn drain_mob_agent_events_until(
        &self,
        stop: Option<&watch::Receiver<bool>>,
    ) -> Result<DrainEnd, UnifiedRuntimeError> {
        let mut disconnected = false;
        let mut end = DrainEnd::Done;
        let mut ingress_guard = match self.mob_event_ingress.try_lock() {
            Ok(guard) => guard,
            Err(_) => {
                // A previous drain tick may still be projecting a burst of
                // events. Skip this tick instead of killing the host-owned
                // background drain task.
                return Ok(DrainEnd::Done);
            }
        };
        let ingress = match ingress_guard.as_mut() {
            Some(i) => i,
            None => return Ok(DrainEnd::Done),
        };
        let events = Self::ingress_events(ingress);
        // The backlog found on entry is this call's work. Events that arrive
        // meanwhile wait for the next call, so a router refilled as fast as
        // a slow store lets the drain empty it cannot keep one call running.
        let mut backlog = events.len();

        loop {
            // Nothing queued: done, with no wait for room for nothing. Read
            // closure first: no event arrives once every sender is gone, so a
            // router closed and then empty stays empty.
            let closed = events.is_closed();
            if events.is_empty() {
                disconnected = closed;
                break;
            }
            if backlog == 0 {
                // The backlog is taken and more has arrived since.
                end = DrainEnd::MoreQueued;
                break;
            }
            // The event log's room for the next event, before that event is
            // taken from the router: a full log makes the drain wait here,
            // where stopping it takes nothing.
            let event_log_room = match self.ready_for_next_event(stop).await {
                NextEvent::Take(room) => room,
                NextEvent::Stop => break,
            };
            let forwarded = match events.try_recv() {
                Ok(forwarded) => forwarded,
                // Not seen: this drain holds the router, the only receiver,
                // so the queued event is still there.
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            };
            backlog -= 1;
            // Fire the typed alert the forwarder extracted at ingest, while
            // the member event was still typed: a member compaction
            // persistence rejection, or a failed member run as
            // `HostLoopCrash` (a cancelled run is not a crash). The hook is
            // read here, at drain time, so hooks installed via
            // `set_error_hook` after construction still fire.
            if let Some(alert) = forwarded.alert {
                self.fire_error(alert);
            }
            // The mob the event's row and its place in the merged events
            // name, with the incarnation of the mob the event came from:
            // none for the launch selection, as on a host of one mob.
            let event_mob =
                forwarded
                    .selection
                    .row_mob()
                    .cloned()
                    .map(|mob_id| crate::runtime::EventMob {
                        mob_id,
                        incarnation: forwarded.mob_incarnation,
                    });
            // The console events the event is projected into: those of the
            // mob its selection names, never another mob's.
            let console_events =
                self.console_events_of_selection(&forwarded.selection, forwarded.mob_incarnation);
            let unified_event = forwarded.envelope;
            if let Some(room) = event_log_room {
                room.ingest_of_mob(unified_event.clone(), event_mob.clone());
            }
            if let Some(console_events) = console_events {
                console_events.project_unified_event(&unified_event).await;
            }
            self.module_runtime
                .lock()
                .await
                .append_normalized_event_of_mob(unified_event, event_mob)?;
        }

        if disconnected {
            *ingress_guard = None;
        }

        Ok(end)
    }

    pub(super) async fn close_event_router(&self) {
        // A drain outside this shutdown (a host's drain task, a request that
        // drains) may still hold the router while it waits for room in an
        // event log whose store does not answer. Closing the log's intake
        // ends that wait, so the router is free to take. This shutdown's own
        // drains ran before, each within the drain window. The close also
        // starts the log's last flush, which shutdown waits for once the
        // router is closed.
        if let Some(log) = self.event_log.as_ref() {
            log.close_intake();
        }
        let ingress = self.mob_event_ingress.lock().await.take();
        let undrained = match ingress {
            Some(MobEventIngress::Forwarder(forwarder)) => {
                let task = forwarder.task;
                task.abort();
                let _ = task.await;
                Some(forwarder.event_rx)
            }
            None => None,
        };
        // The monitor of a mob's identity streams is its entry's and stops
        // with the entry, after the forwarder where there is one: a drain
        // that found the forwarder's channel closed dropped the ingress,
        // and the monitor still runs then.
        let health_task = self
            .default_mob()
            .identity_stream_health_task
            .lock()
            .await
            .take();
        if let Some(health_task) = health_task {
            health_task.abort();
            let _ = health_task.await;
        }
        // What no drain took closes with the router: it reaches neither
        // the event log nor the console.
        let left = undrained.map_or(0, |event_rx| event_rx.len());
        if left > 0 {
            tracing::warn!(
                left,
                "the event router closed with forwarded member events no drain took; \
                 they reach neither the event log nor the console"
            );
        }

        // Stop the structural mob-events subscription task as well.
        if let Some(task) = self
            .default_mob()
            .mob_events_subscriber_task
            .lock()
            .await
            .take()
        {
            task.abort();
            let _ = task.await;
        }
    }

    /// Wait until `deadline`, the end of the shutdown's event drain window,
    /// for the event log's last flush, which the log runs once
    /// [`Self::close_event_router`] has closed its intake. A flush still
    /// running at the deadline is reported, with the number of events the
    /// log holds that the store has not taken, and left running: it ends
    /// when its store answers, and those events are lost if the process
    /// exits first. A log that holds no event is not reported: nothing is
    /// at risk.
    ///
    /// The window began before the mob's own stop and teardown. A shutdown
    /// that has used it up by now gives the flush no wait: one poll, which
    /// sees a flush that has already ended.
    async fn await_event_log_last_flush(&self, deadline: tokio::time::Instant) {
        let Some(log) = self.event_log.as_ref() else {
            return;
        };
        match log.last_flush(deadline).await {
            // What the store refused of the last flush, the log reported.
            LastFlush::Ended => {}
            LastFlush::TaskFailed => self.report_event_log_flush_task_end(log),
            LastFlush::StillRunning { unwritten } => {
                if let Some(error) = not_awaited_line(unwritten) {
                    self.fire_error(super::types::ErrorEvent::EventLogFlushFailure { error });
                }
            }
        }
    }

    /// Say, once, that the event log's flush task has ended (its store or
    /// its filter panicked): the log records nothing more.
    fn report_event_log_flush_task_end(&self, log: &EventLogHandle) {
        if log.first_to_see_flush_task_end() {
            self.fire_error(super::types::ErrorEvent::EventLogFlushFailure {
                error: "event log flush task ended: the events it had buffered, the \
                        batch it was writing and every later event are lost"
                    .to_string(),
            });
        }
    }

    /// The router's queue of forwarded member events.
    fn ingress_events(
        ingress: &mut MobEventIngress,
    ) -> &mut tokio::sync::mpsc::Receiver<super::ForwardedMemberEvent> {
        match ingress {
            MobEventIngress::Forwarder(forwarder) => &mut forwarder.event_rx,
        }
    }

    /// Wait, while the event log is full, for room for the next event a
    /// drain takes, or for `stop`. A raised stop wins, room or not.
    async fn ready_for_next_event(&self, stop: Option<&watch::Receiver<bool>>) -> NextEvent<'_> {
        let room = async {
            let Some(log) = self.event_log.as_ref() else {
                return NextEvent::Take(None);
            };
            match log.room().await {
                Ok(room) => NextEvent::Take(Some(room)),
                // Shutdown is closing the event router.
                Err(EventLogIntakeEnded::Closed) => NextEvent::Stop,
                // The log records nothing more. Say so once, and keep
                // feeding the console and the module events.
                Err(EventLogIntakeEnded::FlushTaskEnded) => {
                    self.report_event_log_flush_task_end(log);
                    NextEvent::Take(None)
                }
            }
        };
        tokio::select! {
            biased;
            () = until_raised(stop) => NextEvent::Stop,
            next = room => next,
        }
    }
}

/// Whether `error` is the mob machine's refusal of a Stop for a mob that has
/// completed: a transition refused from Completed to Stopped. Both typed
/// fields are matched and nothing else, so a Stop refused between any other
/// two phases, or for another reason, is not this refusal.
///
/// A shutdown takes this refusal for a mob that needs no stop
/// (`stop_mob_unless_candidate`), and a drain for a mob that has no run in
/// flight (`drain_in_flight_turns`). It is the machine's answer to the Stop
/// that is judged, not a phase read before it: a mob that completes between
/// such a read and the Stop is refused all the same.
fn stop_refused_for_a_completed_mob(error: &MobRuntimeError) -> bool {
    matches!(
        error,
        MobRuntimeError::Mob(meerkat_mob::MobError::InvalidTransition {
            from: meerkat_mob::MobState::Completed,
            to: meerkat_mob::MobState::Stopped,
        })
    )
}

/// What a drain finds before it takes its next event.
enum NextEvent<'a> {
    /// Take it, into this room in the event log when one is configured.
    Take(Option<EventLogRoom<'a>>),
    /// Stop before taking it: serving ended, or shutdown closed the event
    /// log's intake.
    Stop,
}

/// How a drain call ended, for a background loop pacing the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrainEnd {
    /// It took the whole backlog it found, and more has arrived since.
    MoreQueued,
    /// Anything else: nothing left queued, another drain holding the
    /// router, or a drain told to stop.
    Done,
}

/// Wake early for first text, a full router or a backlog left by a request.
/// Keep the tick for ordinary events and as a fallback if a drain is cancelled.
/// A busy router still only yields between backlogs.
async fn pause_before_next_drain(more_queued: bool, first_text_ready: &tokio::sync::Notify) {
    if more_queued {
        tokio::task::yield_now().await;
    } else {
        tokio::select! {
            () = first_text_ready.notified() => {}
            () = tokio::time::sleep(Duration::from_millis(25)) => {}
        }
    }
}

/// Resolves once `stop` is raised, or its sender is gone; never without a
/// `stop`.
async fn until_raised(stop: Option<&watch::Receiver<bool>>) {
    match stop {
        Some(stop) => {
            let mut stop = stop.clone();
            let _ = stop.wait_for(|raised| *raised).await;
        }
        None => std::future::pending::<()>().await,
    }
}

async fn abort_and_join_remote_host_reconnect(task: tokio::task::JoinHandle<()>) {
    task.abort();
    let _ = task.await;
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used)]
mod remote_host_task_tests {
    use super::abort_and_join_remote_host_reconnect;

    struct DropNotify(Option<tokio::sync::oneshot::Sender<()>>);

    impl Drop for DropNotify {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }

    #[tokio::test]
    async fn reconnect_task_abort_is_joined_before_shutdown_continues() {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _notify = DropNotify(Some(sender));
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;

        abort_and_join_remote_host_reconnect(task).await;
        receiver
            .await
            .expect("joined task must drop all owned reconnect state");
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
pub(crate) mod stop_degrade_tests {
    use super::*;
    use std::sync::Arc;

    pub(crate) async fn empty_runtime(mob_id: &str) -> UnifiedRuntime {
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"

[profiles.worker.tools]
comms = true
"#
        ))
        .expect("definition parses");
        UnifiedRuntime::builder()
            .definition(definition)
            .default_llm_client(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            )))
            .build()
            .await
            .expect("runtime builds")
    }

    /// D67: entering `shutdown()` does not disarm the drop path. An explicit
    /// shutdown held in a real phase (module teardown, behind its lock) and
    /// abandoned by its caller has not settled; dropping the runtime then
    /// hands its state to the retained teardown, which runs the shutdown to
    /// its end and only then releases the state.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_abandoned_explicit_shutdown_hands_over_on_drop() {
        let runtime = empty_runtime("abandoned-shutdown").await;
        let modules = Arc::clone(&runtime.module_runtime);
        let state = Arc::downgrade(&modules);
        let settlement = Arc::clone(&runtime.retained_teardown_report);
        let held = modules.lock().await;
        let attempt =
            tokio::time::timeout(std::time::Duration::from_millis(500), runtime.shutdown()).await;
        assert!(attempt.is_err(), "the shutdown is held at module teardown");
        assert!(
            !runtime.teardown_settled.load(Ordering::SeqCst),
            "an entered but abandoned shutdown has not settled"
        );
        drop(held);
        drop(modules);
        drop(runtime);
        let settled = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while settlement.get().is_none() || state.strong_count() > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await;
        assert!(
            settled.is_ok(),
            "the retained teardown resumes and finishes"
        );
        // The cleanup resumed rather than the state merely dropping: the
        // retained teardown ran the shutdown through module teardown (the
        // phase the abandoned call never reached) and reported its outcome.
        let report = settlement.get().expect("the retained teardown reported");
        assert_eq!(
            report.module_shutdown.physical_cleanup.phase,
            crate::ModuleCleanupPhase::Settled,
            "module teardown ran to settlement"
        );
        // The abandoned call had already stopped the mob, so the resumed
        // shutdown reports that phase as it found it; module teardown above
        // is the phase that proves the cleanup resumed.
        tracing::debug!(terminal = ?report.mob_terminal_shutdown, "resumed teardown");
    }

    fn injected_refusal(detail: &str) -> MobRuntimeError {
        MobRuntimeError::Mob(meerkat_mob::MobError::Internal(detail.to_string()))
    }

    /// Teardown sends the mob's Stop once and returns the machine's refusal
    /// as is. A completed mob refuses Stop with `InvalidTransition`; the old
    /// quiescing loop answered that class by cancelling member work and
    /// re-sending the stop every 250 ms for 10 s. With the clock paused, any
    /// such wait advances virtual time, so the teardown must take none.
    #[tokio::test(flavor = "current_thread")]
    async fn teardown_sends_stop_once_and_returns_the_refusal() {
        let runtime = empty_runtime("stop-once-refusal").await;
        runtime
            .mob_handle()
            .complete()
            .await
            .expect("the mob completes");

        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let outcome = runtime.stop_mob_for_teardown().await;
        let waited = started.elapsed();
        tokio::time::resume();

        match outcome {
            MobStopOutcome::Failed(MobRuntimeError::Mob(
                meerkat_mob::MobError::InvalidTransition { .. },
            )) => {}
            other => panic!("a completed mob refuses Stop with InvalidTransition: {other:?}"),
        }
        assert_eq!(
            waited,
            Duration::ZERO,
            "teardown re-sent or waited on the stop instead of returning the refusal"
        );
    }

    /// Exactly one refusal of a Stop is the completed mob's: the mob
    /// machine's refusal of the transition from Completed to Stopped. A Stop
    /// refused between any other two phases is not, and neither is an error
    /// of another kind. For each of those the shutdown's gates (the identity
    /// authority, the mob's terminal teardown, the child mobs' stand-down)
    /// stay shut and a drain reports a failed stop, as before.
    #[test]
    fn only_a_stop_refused_from_completed_to_stopped_is_the_completed_mobs() {
        use meerkat_mob::MobState;

        // A phase added to the machine does not compile here until it has a
        // place in the list below.
        fn place(phase: MobState) -> usize {
            match phase {
                MobState::Creating => 0,
                MobState::Running => 1,
                MobState::Stopped => 2,
                MobState::Completed => 3,
                MobState::Destroyed => 4,
            }
        }
        let phases = [
            MobState::Creating,
            MobState::Running,
            MobState::Stopped,
            MobState::Completed,
            MobState::Destroyed,
        ];
        for (index, phase) in phases.into_iter().enumerate() {
            assert_eq!(place(phase), index, "every phase is in the list once");
        }

        for from in phases {
            for to in phases {
                let refusal =
                    MobRuntimeError::Mob(meerkat_mob::MobError::InvalidTransition { from, to });
                assert_eq!(
                    stop_refused_for_a_completed_mob(&refusal),
                    from == MobState::Completed && to == MobState::Stopped,
                    "a Stop refused from {from:?} to {to:?}"
                );
            }
        }
        assert!(
            !stop_refused_for_a_completed_mob(&injected_refusal("actor task dropped")),
            "an error of another kind is not the completed mob's refusal"
        );
    }

    /// The outcome vocabulary is what callers branch on, and the two
    /// non-failure outcomes must stay TELLABLE APART: teardown may continue
    /// after proceeding without an interrupt, but that is not a clean stop.
    /// Collapsing them is the false-success shape this item refuses.
    #[test]
    fn proceeding_without_an_interrupt_is_never_reported_as_a_clean_stop() {
        let proceeded = MobStopOutcome::ProceededWithoutInterrupt {
            waited_ms: 10_000,
            member: Some("019e3c52-0f1b-73d3-a5c7-4b21c2bbf131".to_string()),
            error: "Runtime not ready: attached".to_string(),
        };

        assert!(MobStopOutcome::Stopped.teardown_may_proceed());
        assert!(MobStopOutcome::Stopped.stopped_cleanly());

        assert!(
            proceeded.teardown_may_proceed(),
            "teardown must not be blocked by a readiness state"
        );
        assert!(
            !proceeded.stopped_cleanly(),
            "proceeding without an interrupt must never read as a clean stop"
        );

        let failed = MobStopOutcome::Failed(injected_refusal("actor task dropped"));
        assert!(!failed.teardown_may_proceed());
        assert!(!failed.stopped_cleanly());
    }

    /// What a `tracing_subscriber::fmt` subscriber writes on the thread that
    /// holds its guard.
    #[derive(Clone, Default)]
    pub(crate) struct CapturedLog(Arc<std::sync::Mutex<Vec<u8>>>);

    impl CapturedLog {
        /// Capture this thread's log lines until the guard drops.
        pub(crate) fn begin(&self) -> (tracing::Dispatch, tracing::subscriber::DefaultGuard) {
            let subscriber = tracing_subscriber::fmt()
                .with_writer(self.clone())
                .with_ansi(false)
                .finish();
            // A second registered Dispatch keeps callsite interest from being
            // cached `never` by threads without a subscriber.
            let anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
            (anchor, tracing::subscriber::set_default(subscriber))
        }

        pub(crate) fn lines_with(&self, text: &str) -> Vec<String> {
            String::from_utf8_lossy(
                &self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
            .lines()
            .filter(|line| line.contains(text))
            .map(str::to_string)
            .collect()
        }
    }

    impl std::io::Write for CapturedLog {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLog {
        type Writer = CapturedLog;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// The words of the one warning a shutdown logs when it skips the mob's
    /// terminal teardown.
    pub(crate) const TEARDOWN_SKIPPED: &str = "the mob's terminal teardown is skipped";

    /// The value of the field `name` in a line the fmt subscriber wrote, for
    /// a value that holds no space.
    pub(crate) fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
        let start = line.find(&format!(" {name}="))? + name.len() + 2;
        line[start..].split(' ').next()
    }

    /// A Stop that gets no answer inside its bound: the shutdown skips the
    /// terminal teardown as it does today, with the report it gives today,
    /// and says so in one warning that tells what it observed: the mob did
    /// not answer within the bound, and the stop routine was waiting on the
    /// Stop's answer. It does not say the Stop was refused, ran, runs or
    /// will finish, and it holds nothing of the error's own text. The
    /// error's text does not speak of flow runs that nobody was settling.
    #[tokio::test]
    async fn an_unanswered_stop_is_logged_once_as_unanswered_with_the_report_it_has_today() {
        let runtime = empty_runtime("stop-unanswered").await;
        super::super::mob_stop::unanswered_stop_for_test::arm("stop-unanswered");
        let log = CapturedLog::default();
        let logged = log.begin();
        let report = runtime.shutdown().await;
        drop(logged);

        // The report, value for value, as it is without this change.
        assert_eq!(
            format!("{:?}", report.mob_stop),
            "Err(MobStopFlowRunsUnsettled(MobStopFlowRunsUnsettled { runs: [], last_refusal: \
             None, budget: 10s }))"
        );
        assert_eq!(
            format!("{:?}", report.mob_terminal_shutdown),
            "SkippedMobStopFailed"
        );
        assert_eq!(
            format!("{:?}", report.child_mob_stand_down),
            "NotConfigured"
        );
        assert_eq!(
            report.identity_authority_release,
            IdentityAuthorityReleaseOutcome::NotConfigured
        );
        assert!(!report.cleanup_completed());

        let text = report
            .mob_stop
            .as_ref()
            .expect_err("the stop did not answer")
            .to_string();
        assert_eq!(
            text,
            "mob stop did not complete within 10s: the mob did not answer in time; no flow run \
             was being settled and no stop refusal was recorded"
        );

        let lines = log.lines_with(TEARDOWN_SKIPPED);
        assert_eq!(lines.len(), 1, "one warning: {lines:?}");
        let line = lines[0].as_str();
        assert!(line.contains(" WARN "), "{line}");
        assert_eq!(field(line, "mob_id"), Some("stop-unanswered"), "{line}");
        assert_eq!(
            field(line, "stop"),
            Some("mob_did_not_answer_within_bound"),
            "{line}"
        );
        assert_eq!(
            field(line, "stop_error_kind"),
            Some("bound_ran_out"),
            "{line}"
        );
        assert_eq!(field(line, "invalid_transition"), Some("none"), "{line}");
        assert_eq!(
            field(line, "stop_was_waiting_on"),
            Some("stop_answer"),
            "{line}"
        );
        assert_eq!(field(line, "stop_bound_ms"), Some("10000"), "{line}");
        let elapsed_ms: u64 = field(line, "stop_elapsed_ms")
            .and_then(|elapsed| elapsed.parse().ok())
            .expect("the elapsed time of the stop");
        assert!(elapsed_ms >= 10_000, "{line}");
        assert_eq!(field(line, "unsettled_flow_runs"), Some("0"), "{line}");
        assert_eq!(
            field(line, "mob_terminal_shutdown"),
            Some("skipped_mob_stop_failed"),
            "{line}"
        );
        assert_eq!(
            field(line, "child_mob_stand_down"),
            Some("NotConfigured"),
            "{line}"
        );
        // Whether an identity runtime is attached to the mob when the line
        // is written: the skip leaves what is attached as it is.
        let attached = runtime
            .default_mob()
            .mob_runtime
            .installed_identity_runtime()
            .is_some();
        assert_eq!(
            field(line, "identity_authority_attached"),
            Some(if attached { "true" } else { "false" }),
            "{line}"
        );
        // What the mob's handles read of its lifecycle when the line was
        // written; the stand-in sent no Stop, so nothing is owed.
        assert_eq!(
            field(line, "lifecycle_phase_read_now"),
            Some("Running"),
            "{line}"
        );
        assert_eq!(field(line, "owed_intent_read_now"), Some("None"), "{line}");
        // The mob's actor is alive: no failure is on record.
        assert_eq!(
            field(line, "actor_failure_read_now"),
            Some("false"),
            "{line}"
        );
        // A kind, ids and counts: nothing of the error's own text.
        assert_eq!(field(line, "stop_error"), None, "{line}");
        for error_text in [text.as_str(), "did not answer in time", "no stop refusal"] {
            assert!(!line.contains(error_text), "{error_text}: {line}");
        }
        for claim in [
            "refused",
            "flow runs",
            "still running",
            "is executing",
            "will finish",
        ] {
            assert!(!line.contains(claim), "{claim}: {line}");
        }
    }

    /// A Stop that ends with an error: the same skip and the same report as
    /// today, one warning, and neither the warning nor the error's text
    /// describes the Stop as unanswered. The warning names the error's kind
    /// and holds nothing of the error's text.
    ///
    /// The mob here was destroyed, so its actor has exited and the Stop
    /// meets a closed channel. A mob that has completed does not come this
    /// way: its shutdown takes it as a mob that needs no stop.
    #[tokio::test]
    async fn a_stop_that_ends_with_an_error_is_logged_once_and_never_as_unanswered() {
        let runtime = empty_runtime("stop-ended-with-an-error").await;
        let actor = runtime.mob_handle().actor_task_watch();
        runtime
            .mob_handle()
            .destroy()
            .await
            .expect("the mob is destroyed");
        tokio::time::timeout(Duration::from_secs(30), async {
            while !actor.has_ended() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the destroyed mob's actor has exited");
        let log = CapturedLog::default();
        let logged = log.begin();
        let report = runtime.shutdown().await;
        drop(logged);

        // What a shutdown gives today for a mob that was destroyed: the Stop
        // meets the closed channel of an actor that has exited, the error is
        // returned as is, and the report is not complete. The row reads the
        // warning on that report; it does not say the report should be so.
        let stop_error = match &report.mob_stop {
            Err(error @ MobRuntimeError::Mob(meerkat_mob::MobError::ActorCommandChannelClosed)) => {
                error.to_string()
            }
            other => panic!("a destroyed mob's Stop meets a closed channel: {other:?}"),
        };
        assert_eq!(
            format!("{:?}", report.mob_terminal_shutdown),
            "SkippedMobStopFailed"
        );
        assert_eq!(
            format!("{:?}", report.child_mob_stand_down),
            "NotConfigured"
        );
        assert_eq!(
            report.identity_authority_release,
            IdentityAuthorityReleaseOutcome::NotConfigured
        );
        assert!(!report.cleanup_completed());
        for unanswered in ["did not answer", "did not complete within"] {
            assert!(
                !stop_error.contains(unanswered),
                "{unanswered}: {stop_error}"
            );
        }

        let lines = log.lines_with(TEARDOWN_SKIPPED);
        assert_eq!(lines.len(), 1, "one warning: {lines:?}");
        let line = lines[0].as_str();
        assert!(line.contains(" WARN "), "{line}");
        assert_eq!(
            field(line, "mob_id"),
            Some("stop-ended-with-an-error"),
            "{line}"
        );
        assert_eq!(field(line, "stop"), Some("ended_with_an_error"), "{line}");
        assert_eq!(
            field(line, "stop_error_kind"),
            Some("actor_channel_closed"),
            "{line}"
        );
        assert_eq!(field(line, "invalid_transition"), Some("none"), "{line}");
        assert_eq!(field(line, "unsettled_flow_runs"), Some("0"), "{line}");
        assert_eq!(
            field(line, "stop_was_waiting_on"),
            Some("not_cut_by_the_bound"),
            "{line}"
        );
        assert_eq!(
            field(line, "mob_terminal_shutdown"),
            Some("skipped_mob_stop_failed"),
            "{line}"
        );
        // A kind and typed states: nothing of the error's own text.
        assert_eq!(field(line, "stop_error"), None, "{line}");
        assert!(!line.contains(&stop_error), "the error's own text: {line}");
        for unanswered in ["did_not_answer", "did not answer"] {
            assert!(!line.contains(unanswered), "{unanswered}: {line}");
        }
    }

    /// The warning of a skipped teardown names the transition a mob
    /// refused. No Stop that a shutdown sends ends so on a mob a row here
    /// can make without a flow (a stopped mob and a completed mob both count
    /// as stopped), so the row hands the warning a refusal of its own
    /// making: the one a mob gives while its flow runs hold the Stop.
    #[tokio::test]
    async fn the_skipped_teardown_warning_names_the_transition_a_mob_refused() {
        let runtime = empty_runtime("stop-refused").await;
        let refusal = MobRuntimeError::Mob(meerkat_mob::MobError::InvalidTransition {
            from: meerkat_mob::MobState::Running,
            to: meerkat_mob::MobState::Stopped,
        });
        let log = CapturedLog::default();
        let logged = log.begin();
        UnifiedRuntime::warn_mob_teardown_skipped(
            &runtime.default_mob().mob_runtime,
            &refusal,
            None,
            Duration::from_millis(3),
            &MobTerminalShutdownOutcome::SkippedMobStopFailed,
            &crate::child_mob_storage::ChildMobStandDownOutcome::NotConfigured,
        );
        drop(logged);
        let report = runtime.shutdown().await;
        assert!(
            report.cleanup_completed(),
            "the row's own runtime shuts down clean"
        );

        let lines = log.lines_with(TEARDOWN_SKIPPED);
        assert_eq!(lines.len(), 1, "one warning: {lines:?}");
        let line = lines[0].as_str();
        assert!(line.contains(" WARN "), "{line}");
        assert_eq!(field(line, "mob_id"), Some("stop-refused"), "{line}");
        assert_eq!(field(line, "stop"), Some("ended_with_an_error"), "{line}");
        assert_eq!(
            field(line, "stop_error_kind"),
            Some("invalid_transition"),
            "{line}"
        );
        assert_eq!(
            field(line, "invalid_transition"),
            Some("Running_to_Stopped"),
            "{line}"
        );
        assert_eq!(field(line, "unsettled_flow_runs"), Some("0"), "{line}");
        assert_eq!(
            field(line, "stop_was_waiting_on"),
            Some("not_cut_by_the_bound"),
            "{line}"
        );
        assert_eq!(
            field(line, "mob_terminal_shutdown"),
            Some("skipped_mob_stop_failed"),
            "{line}"
        );
        assert_eq!(
            field(line, "actor_failure_read_now"),
            Some("false"),
            "{line}"
        );
        // A kind and typed states: nothing of the refusal's own text.
        assert_eq!(field(line, "stop_error"), None, "{line}");
        assert!(
            !line.contains(&refusal.to_string()),
            "the refusal's own text: {line}"
        );
    }

    /// A shutdown whose Stop is answered logs no skipped teardown, and its
    /// report is the clean one.
    #[tokio::test]
    async fn a_clean_shutdown_logs_no_skipped_teardown() {
        let runtime = empty_runtime("stop-clean").await;
        let log = CapturedLog::default();
        let logged = log.begin();
        let report = runtime.shutdown().await;
        drop(logged);

        assert_eq!(format!("{:?}", report.mob_stop), "Ok(())");
        assert!(
            matches!(
                &report.mob_terminal_shutdown,
                MobTerminalShutdownOutcome::Completed(members) if members.is_clean()
            ),
            "{:?}",
            report.mob_terminal_shutdown
        );
        assert_eq!(
            format!("{:?}", report.child_mob_stand_down),
            "NotConfigured"
        );
        assert!(report.cleanup_completed());
        let lines = log.lines_with(TEARDOWN_SKIPPED);
        assert!(lines.is_empty(), "{lines:?}");
    }

    /// The words a gateway's closing line prints for the phases a shutdown
    /// did not complete: one fixed word for each of the phases that
    /// complete cleanup requires, in the order the shutdown runs them. A
    /// phase short of its boundary, in every variant of its outcome, says
    /// its word and no other; a phase at its boundary, in every variant,
    /// says nothing; and the list is empty exactly when the report attests
    /// complete cleanup.
    #[tokio::test]
    async fn each_phase_a_shutdown_did_not_complete_is_said_in_one_fixed_word() {
        use crate::child_mob_storage::ChildMobStandDownOutcome;
        use crate::{MemberMcpUnsettled, ModuleCleanupPhase};

        type Set = fn(&mut UnifiedRuntimeShutdownReport);
        // For each phase, in the order the shutdown runs them: its word, the
        // forms in which it is short of its boundary, and the forms in which
        // it reached it.
        let phases: [(&str, &[Set], &[Set]); 9] = [
            (
                "event_drain",
                &[|report| report.drain.timed_out = true],
                &[|report| report.drain.timed_out = false],
            ),
            (
                "mob_stop",
                &[|report| {
                    report.mob_stop = Err(MobRuntimeError::InvalidInput(
                        "a stand-in for a stop that failed",
                    ));
                }],
                &[|report| report.mob_stop = Ok(())],
            ),
            (
                "identity_authority_release",
                &[
                    |report| {
                        report.identity_authority_release =
                            IdentityAuthorityReleaseOutcome::Failed {
                                error: "the provider's own words".to_string(),
                            };
                    },
                    |report| {
                        report.identity_authority_release =
                            IdentityAuthorityReleaseOutcome::SkippedResetCleanupFailed {
                                error: "the cleanup's own words".to_string(),
                            };
                    },
                    |report| {
                        report.identity_authority_release =
                            IdentityAuthorityReleaseOutcome::SkippedMobStopFailed;
                    },
                ],
                &[
                    |report| {
                        report.identity_authority_release =
                            IdentityAuthorityReleaseOutcome::Released { grant_count: 1 };
                    },
                    |report| {
                        report.identity_authority_release =
                            IdentityAuthorityReleaseOutcome::NotConfigured;
                    },
                ],
            ),
            (
                "mob_terminal_shutdown",
                &[
                    |report| {
                        report.mob_terminal_shutdown =
                            MobTerminalShutdownOutcome::SkippedMobStopFailed;
                    },
                    |report| {
                        report.mob_terminal_shutdown = MobTerminalShutdownOutcome::AlreadyShutDown;
                    },
                ],
                &[|report| {
                    report.mob_terminal_shutdown =
                        MobTerminalShutdownOutcome::Completed(Default::default());
                }],
            ),
            (
                "delivery_settlement",
                &[
                    |report| {
                        report.module_shutdown.delivery_settlement =
                            crate::DeliverySettlement::UnsettledClose;
                    },
                    |report| {
                        report.module_shutdown.delivery_settlement =
                            crate::DeliverySettlement::Outstanding { count: 1 };
                    },
                    |report| {
                        report.module_shutdown.delivery_settlement =
                            crate::DeliverySettlement::Unknown;
                    },
                ],
                &[|report| {
                    report.module_shutdown.delivery_settlement = crate::DeliverySettlement::Drained;
                }],
            ),
            (
                "module_shutdown",
                &[
                    |report| report.module_shutdown.orphan_processes = 1,
                    |report| {
                        report.module_shutdown.orphan_processes = 0;
                        report.module_shutdown.physical_cleanup.phase = ModuleCleanupPhase::Pending;
                    },
                    |report| {
                        report.module_shutdown.physical_cleanup.phase = ModuleCleanupPhase::Failed;
                    },
                ],
                &[|report| {
                    report.module_shutdown.orphan_processes = 0;
                    report.module_shutdown.physical_cleanup.phase = ModuleCleanupPhase::Settled;
                }],
            ),
            (
                "retired_supervisor_cleanup",
                &[
                    |report| {
                        report.retired_supervisor_cleanup =
                            RetiredSupervisorCleanupOutcome::Incomplete {
                                joined: 0,
                                join_failed: 0,
                                pending: 1,
                            };
                    },
                    |report| {
                        report.retired_supervisor_cleanup =
                            RetiredSupervisorCleanupOutcome::Incomplete {
                                joined: 1,
                                join_failed: 1,
                                pending: 0,
                            };
                    },
                ],
                &[
                    |report| {
                        report.retired_supervisor_cleanup =
                            RetiredSupervisorCleanupOutcome::Joined {
                                lease_renewal: 1,
                                continuity_repair: 0,
                            };
                    },
                    |report| {
                        report.retired_supervisor_cleanup =
                            RetiredSupervisorCleanupOutcome::NothingPending;
                    },
                ],
            ),
            (
                "member_mcp_settlement",
                &[|report| {
                    report.member_mcp_settlement =
                        MemberMcpSettlement::Unsettled(MemberMcpUnsettled {
                            routers: 1,
                            deadline: 1,
                            ..MemberMcpUnsettled::default()
                        });
                }],
                &[
                    |report| {
                        report.member_mcp_settlement = MemberMcpSettlement::Settled {
                            routers: 1,
                            servers: 1,
                        };
                    },
                    |report| report.member_mcp_settlement = MemberMcpSettlement::NothingOwned,
                ],
            ),
            (
                "child_mob_stand_down",
                &[
                    |report| {
                        report.child_mob_stand_down =
                            ChildMobStandDownOutcome::HeldUntilProcessExit { child_mobs: 1 };
                    },
                    |report| {
                        report.child_mob_stand_down = ChildMobStandDownOutcome::Retained {
                            unsettled: Vec::new(),
                        };
                    },
                    |report| {
                        report.child_mob_stand_down =
                            ChildMobStandDownOutcome::SkippedMobStopFailed;
                    },
                    |report| report.child_mob_stand_down = ChildMobStandDownOutcome::InProgress,
                    |report| {
                        report.child_mob_stand_down = ChildMobStandDownOutcome::EnumerationFailed {
                            detail: "the listing's own words".to_string(),
                        };
                    },
                ],
                &[
                    |report| {
                        report.child_mob_stand_down =
                            ChildMobStandDownOutcome::Released { child_mobs: 1 };
                    },
                    |report| report.child_mob_stand_down = ChildMobStandDownOutcome::NotConfigured,
                ],
            ),
        ];

        let runtime = empty_runtime("phases-not-completed-words").await;
        let mut report = runtime.shutdown().await;
        assert!(report.cleanup_completed(), "{report:?}");
        assert!(report.phases_not_completed().is_empty(), "{report:?}");

        // One phase at a time, in each of its forms.
        for (word, short, reached) in phases {
            for set in short {
                set(&mut report);
                assert_eq!(report.phases_not_completed(), [word], "{report:?}");
                assert!(!report.cleanup_completed(), "{word}: {report:?}");
            }
            for set in reached {
                set(&mut report);
                assert!(
                    report.phases_not_completed().is_empty(),
                    "{word}: {report:?}"
                );
                assert!(report.cleanup_completed(), "{word}: {report:?}");
            }
        }

        // Every phase short at once, set from the last to the first: the
        // words appear in the order the shutdown runs the phases.
        for (_, short, _) in phases.iter().rev() {
            short[0](&mut report);
        }
        assert_eq!(
            report.phases_not_completed(),
            [
                "event_drain",
                "mob_stop",
                "identity_authority_release",
                "mob_terminal_shutdown",
                "delivery_settlement",
                "module_shutdown",
                "retired_supervisor_cleanup",
                "member_mcp_settlement",
                "child_mob_stand_down",
            ]
        );
        assert!(!report.cleanup_completed());
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod shutdown_horizon_tests {
    /// The published shutdown horizon must not silently collapse.
    ///
    /// `shutdown_horizon()` returns
    /// `gateway_composition::GATEWAY_RUNTIME_SHUTDOWN_TIMEOUT` directly - one
    /// expression, so accessor-vs-constant divergence is visible in the diff
    /// rather than needing a test. What a diff does NOT make obvious is the
    /// constant shrinking, and that is what this guards.
    ///
    /// It matters because the failure is asymmetric. Two independent consumers
    /// bounded this budget 4x and 11x too tightly on the same night
    /// (2026-08-31) while it was merely a documented `pub const`. Now that the
    /// runtime advertises it, an embedder who sizes their wait on the
    /// advertised figure is stranded if it drops beneath what shutdown
    /// actually needs - and they would be MORE confident while being wrong,
    /// because they asked.
    #[test]
    fn the_published_shutdown_horizon_does_not_silently_collapse() {
        const ADVERTISED: std::time::Duration =
            crate::gateway_composition::GATEWAY_RUNTIME_SHUTDOWN_TIMEOUT;
        assert!(
            ADVERTISED.as_secs() >= 300,
            "the published shutdown horizon collapsed to {ADVERTISED:?}. It \
             covers two provider-callback windows plus drains and reap margin; \
             shrinking it below that strands every embedder that sized their \
             wait on the advertised figure"
        );
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod run_failed_crash_error_tests {
    use super::run_failed_crash_error;

    /// The ERROR line names the typed failure: class, the stable
    /// `reason_type`, and meerkat's message, after the event id it always
    /// carried.
    #[test]
    fn names_class_reason_and_message_from_the_error_report() {
        let payload = serde_json::json!({
            "type": "run_failed",
            "session_id": "01a0-session",
            "error_report": {
                "class": "llm",
                "reason": { "reason_type": "llm_auth_error" },
                "message": "LLM error: authentication failed (401)"
            }
        });
        assert_eq!(
            run_failed_crash_error("evt-agent-7", Some(&payload)),
            "agent run failed (event_id: evt-agent-7) class=llm reason=llm_auth_error: \
             LLM error: authentication failed (401)"
        );
    }

    /// A report without a typed reason still names class and message.
    #[test]
    fn omits_the_reason_when_the_report_carries_none() {
        let payload = serde_json::json!({
            "error_report": { "class": "internal", "message": "runner gave up" }
        });
        assert_eq!(
            run_failed_crash_error("evt-1", Some(&payload)),
            "agent run failed (event_id: evt-1) class=internal: runner gave up"
        );
    }

    /// Without a report (a payload-less envelope, or a producer that
    /// predates it) the line is exactly what it was before.
    #[test]
    fn falls_back_to_the_bare_event_id_without_a_report() {
        assert_eq!(
            run_failed_crash_error("evt-2", None),
            "agent run failed (event_id: evt-2)"
        );
        let unrelated = serde_json::json!({ "type": "run_failed", "session_id": "s" });
        assert_eq!(
            run_failed_crash_error("evt-3", Some(&unrelated)),
            "agent run failed (event_id: evt-3)"
        );
    }
}

/// The drain waits for room in the event log instead of dropping events.
/// These rows hold that wait to its bounds: a drain waits only for an event
/// it is about to take, one call takes only the backlog it found (and the
/// drain task goes again at once while events stay queued), serving that
/// ends never cuts a drain off in the middle of an event, and a drain
/// waiting on a store that never answers keeps neither shutdown nor
/// `run()`'s shutdown signal from ending.
///
/// The last four rows hold the log's end: shutdown returns with the batch
/// that waited in the log in the store, a flush the store refuses says how
/// many events it keeps or loses, and a last flush that never answers holds
/// shutdown only to the end of its drain window.
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::panic)]
mod event_log_intake_tests {
    use super::*;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::{Arc, Mutex, OnceLock};

    use tokio::sync::mpsc::Sender;

    use crate::types::{EventEnvelope, ModuleEvent, UnifiedEvent};
    use crate::unified_runtime::{
        ErrorEvent, ErrorHook, EventLogConfig, EventLogError, EventLogStore, EventQuery,
        ForwardedMemberEvent, PersistedEvent,
    };

    type AppendFuture<'a> = Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + 'a>>;
    type QueryFuture<'a> =
        Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + 'a>>;

    /// An event log store whose writes never answer.
    struct StalledStore;

    impl EventLogStore for StalledStore {
        fn append_batch(&self, _events: Vec<PersistedEvent>) -> AppendFuture<'_> {
            Box::pin(std::future::pending())
        }

        fn query(&self, _query: EventQuery) -> QueryFuture<'_> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// An event log store that keeps the ids of the events it is given.
    #[derive(Clone, Default)]
    struct RecordingStore(Arc<Mutex<Vec<String>>>);

    impl RecordingStore {
        fn ids(&self) -> Vec<String> {
            self.0.lock().expect("recorded ids").clone()
        }
    }

    impl EventLogStore for RecordingStore {
        fn append_batch(&self, events: Vec<PersistedEvent>) -> AppendFuture<'_> {
            self.0
                .lock()
                .expect("recorded ids")
                .extend(events.into_iter().map(|event| event.id));
            Box::pin(async { Ok(()) })
        }

        fn query(&self, _query: EventQuery) -> QueryFuture<'_> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// An event log store that refuses every append.
    struct RefusingStore;

    impl EventLogStore for RefusingStore {
        fn append_batch(&self, _events: Vec<PersistedEvent>) -> AppendFuture<'_> {
            Box::pin(async {
                Err(
                    Box::new(std::io::Error::other("the store refused the append"))
                        as EventLogError,
                )
            })
        }

        fn query(&self, _query: EventQuery) -> QueryFuture<'_> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// An event log store that counts the events it is asked to write and
    /// never answers.
    #[derive(Clone, Default)]
    struct AskedThenStalled(Arc<AtomicUsize>);

    impl AskedThenStalled {
        fn asked(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl EventLogStore for AskedThenStalled {
        fn append_batch(&self, events: Vec<PersistedEvent>) -> AppendFuture<'_> {
            self.0.fetch_add(events.len(), Ordering::SeqCst);
            Box::pin(std::future::pending())
        }

        fn query(&self, _query: EventQuery) -> QueryFuture<'_> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// An event log store that answers a write only once the row lets it:
    /// it counts the events it is asked to write at once, and keeps their
    /// ids when it answers.
    #[derive(Clone, Default)]
    struct GatedStore {
        asked: Arc<AtomicUsize>,
        answer: Arc<tokio::sync::Notify>,
        stored: Arc<Mutex<Vec<String>>>,
    }

    impl GatedStore {
        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        /// Let the store answer one write.
        fn let_it_answer(&self) {
            self.answer.notify_one();
        }

        fn ids(&self) -> Vec<String> {
            self.stored.lock().expect("stored ids").clone()
        }
    }

    impl EventLogStore for GatedStore {
        fn append_batch(&self, events: Vec<PersistedEvent>) -> AppendFuture<'_> {
            self.asked.fetch_add(events.len(), Ordering::SeqCst);
            Box::pin(async move {
                self.answer.notified().await;
                self.stored
                    .lock()
                    .expect("stored ids")
                    .extend(events.into_iter().map(|event| event.id));
                Ok(())
            })
        }

        fn query(&self, _query: EventQuery) -> QueryFuture<'_> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// The event log flush failures a runtime told its error hook.
    #[derive(Clone, Default)]
    struct FlushFailures(Arc<Mutex<Vec<String>>>);

    impl FlushFailures {
        /// An error hook that keeps the line of every flush failure.
        fn hook(&self) -> ErrorHook {
            let lines = Arc::clone(&self.0);
            let hook: ErrorHook = Arc::new(move |event| {
                let lines = Arc::clone(&lines);
                Box::pin(async move {
                    if let ErrorEvent::EventLogFlushFailure { error } = event {
                        lines.lock().expect("flush failure lines").push(error);
                    }
                })
            });
            hook
        }

        fn lines(&self) -> Vec<String> {
            self.0.lock().expect("flush failure lines").clone()
        }
    }

    /// An event log store that puts a new event on the router for each event
    /// it writes, while its refills last: a forwarder that refills the router
    /// as fast as a slow store lets the drain empty it.
    struct RefillingStore {
        router: Arc<OnceLock<Sender<ForwardedMemberEvent>>>,
        refills: AtomicUsize,
    }

    impl EventLogStore for RefillingStore {
        fn append_batch(&self, events: Vec<PersistedEvent>) -> AppendFuture<'_> {
            if let Some(router) = self.router.get() {
                for _ in &events {
                    let Ok(left) =
                        self.refills
                            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                                left.checked_sub(1)
                            })
                    else {
                        break;
                    };
                    let _ = router.try_send(forwarded(&format!("evt-refill-{left}")));
                }
            }
            Box::pin(async { Ok(()) })
        }

        fn query(&self, _query: EventQuery) -> QueryFuture<'_> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// Events queued on the router for the drain.
    const QUEUED: usize = 8;
    /// What a log of `batch_size: 1` over a stalled store holds: one event in
    /// the write that never answers and four in its intake buffer.
    const HELD_BY_THE_LOG: usize = 5;

    fn forwarded(id: &str) -> ForwardedMemberEvent {
        ForwardedMemberEvent {
            envelope: EventEnvelope {
                event_id: id.to_string(),
                source: "module".to_string(),
                timestamp_ms: 1,
                event: UnifiedEvent::Module(ModuleEvent {
                    module: "intake-test".into(),
                    event_type: "tick".into(),
                    payload: serde_json::Value::Null,
                }),
            },
            alert: None,
            selection: crate::unified_runtime::EventSelection::Launch,
            mob_incarnation: None,
        }
    }

    /// A runtime whose event log (`batch_size: 1`) writes to `store`, with
    /// `drain_window` as its shutdown drain window, and the sender of the
    /// router its drains read.
    async fn runtime_over(
        mob_id: &str,
        store: Box<dyn EventLogStore>,
        drain_window: Duration,
    ) -> (UnifiedRuntime, Sender<ForwardedMemberEvent>) {
        let log = EventLogConfig {
            store,
            filter: None,
            batch_size: 1,
            flush_interval: Duration::from_millis(50),
        };
        runtime_with_log(mob_id, log, drain_window, None).await
    }

    /// A runtime whose event log is `log`, with `drain_window` as its
    /// shutdown drain window and `on_error` as its error hook, and the
    /// sender of the router its drains read.
    async fn runtime_with_log(
        mob_id: &str,
        log: EventLogConfig,
        drain_window: Duration,
        on_error: Option<ErrorHook>,
    ) -> (UnifiedRuntime, Sender<ForwardedMemberEvent>) {
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n"
        ))
        .expect("definition parses");
        let mut builder = UnifiedRuntime::builder()
            .definition(definition)
            .default_llm_client(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            )))
            .event_log(log)
            .drain_timeout(drain_window);
        if let Some(on_error) = on_error {
            builder = builder.on_error(on_error);
        }
        let runtime = builder.build().await.expect("runtime builds");
        let router = runtime.install_test_event_ingress().await;
        (runtime, router)
    }

    /// An event log over `store` that writes only when `batch_size` events
    /// wait or the log ends: an hour lies between its flush ticks.
    fn written_when_full_or_ended(
        store: Box<dyn EventLogStore>,
        batch_size: usize,
    ) -> EventLogConfig {
        EventLogConfig {
            store,
            filter: None,
            batch_size,
            flush_interval: Duration::from_hours(1),
        }
    }

    /// Queue `count` events named `{prefix}-{n}` on the router.
    async fn queue(router: &Sender<ForwardedMemberEvent>, prefix: &str, count: usize) {
        for n in 0..count {
            router
                .send(forwarded(&format!("{prefix}-{n}")))
                .await
                .expect("queue an event for the drain");
        }
    }

    /// The events still queued on the router.
    fn queued(router: &Sender<ForwardedMemberEvent>) -> usize {
        router.max_capacity() - router.capacity()
    }

    /// A runtime over a stalled event log with [`QUEUED`] events on its
    /// router, and that router's sender.
    async fn runtime_over_a_stalled_event_log(
        mob_id: &str,
    ) -> (UnifiedRuntime, Sender<ForwardedMemberEvent>) {
        let (runtime, router) =
            runtime_over(mob_id, Box::new(StalledStore), Duration::from_millis(200)).await;
        queue(&router, "evt-stalled-log", QUEUED).await;
        (runtime, router)
    }

    /// Wait (bounded) until `condition` holds.
    async fn until(what: &str, condition: impl Fn() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(tokio::time::Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Wait (bounded) until a drain has handed the log all it can hold and
    /// waits for room, holding the router, with the rest still queued.
    async fn until_a_drain_waits_for_room(router: &Sender<ForwardedMemberEvent>) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while queued(router) != QUEUED - HELD_BY_THE_LOG {
            assert!(
                tokio::time::Instant::now() < deadline,
                "a drain takes only what the stalled log can hold, then waits for room: \
                 {} of {QUEUED} events still queued",
                queued(router)
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The ids of the test's events among `events`.
    fn intake_ids(events: &[EventEnvelope<UnifiedEvent>]) -> Vec<String> {
        events
            .iter()
            .filter(|envelope| match &envelope.event {
                UnifiedEvent::Module(event) => event.module == "intake-test",
                UnifiedEvent::Agent { .. } => false,
            })
            .map(|envelope| envelope.event_id.clone())
            .collect()
    }

    /// A drain outside the shutdown (here a host's own drain task) waits for
    /// room in the stalled log while it holds the event router. Shutdown
    /// still ends within its drain window: before it takes the router, it
    /// closes the log's intake, which ends that wait. Its report shows the
    /// window ran out with events left behind.
    #[tokio::test(flavor = "multi_thread")]
    async fn shutdown_ends_while_a_drain_waits_on_a_stalled_event_log() {
        let (runtime, router) =
            runtime_over_a_stalled_event_log("event-log-stalled-shutdown").await;
        let runtime = Arc::new(runtime);
        let host_drain = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move { runtime.drain_mob_agent_events().await }
        });
        until_a_drain_waits_for_room(&router).await;

        let report = tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
            .await
            .expect("shutdown ends while a drain waits on the stalled event log");
        assert!(
            report.drain.timed_out,
            "the drain window ran out with events the log could not take: {:?}",
            report.drain
        );
        let drained = tokio::time::timeout(Duration::from_secs(10), host_drain)
            .await
            .expect("the waiting drain ends once shutdown closes the log's intake")
            .expect("the drain task joins");
        assert!(
            drained.is_ok(),
            "the waiting drain ends cleanly: {drained:?}"
        );
    }

    /// `run()`'s own drain waits for room in the stalled log. The drain runs
    /// beside the server, so the server still sees the shutdown signal, and
    /// the shutdown that follows ends within its drain window.
    #[tokio::test(flavor = "multi_thread")]
    async fn run_sees_its_shutdown_signal_while_its_drain_waits_on_a_stalled_event_log() {
        let (runtime, router) = runtime_over_a_stalled_event_log("event-log-stalled-run").await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a loopback listener");
        let decisions = RuntimeDecisionState::local_console(crate::ConsolePolicy::default(), None);
        let (signal, signalled) = tokio::sync::oneshot::channel::<()>();
        let run = tokio::spawn(async move {
            runtime
                .run(listener, decisions, async {
                    let _ = signalled.await;
                })
                .await
        });
        until_a_drain_waits_for_room(&router).await;

        signal.send(()).expect("run() is still serving");
        let report = tokio::time::timeout(Duration::from_secs(30), run)
            .await
            .expect("run() sees its signal while its drain waits on the stalled event log")
            .expect("the run task joins");
        assert!(
            report.serve_result.is_ok(),
            "serving ends cleanly: {:?}",
            report.serve_result
        );
        assert!(
            report.shutdown.drain.timed_out,
            "the drain window ran out with events the log could not take: {:?}",
            report.shutdown.drain
        );
    }

    /// A drain waits for room only for an event it is about to take. Here
    /// the router holds exactly what the stalled log can hold: the
    /// shutdown's drain hands the log all five and then finds nothing
    /// queued, so it returns instead of waiting for room the store never
    /// frees. The drain window does not run out, and the report attests
    /// cleanup.
    #[tokio::test(flavor = "multi_thread")]
    async fn shutdown_attests_cleanup_when_a_stalled_event_log_holds_all_that_was_queued() {
        let (runtime, router) = runtime_over(
            "event-log-stalled-nothing-queued",
            Box::new(StalledStore),
            Duration::from_secs(5),
        )
        .await;
        queue(&router, "evt-held", HELD_BY_THE_LOG).await;

        let report = tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
            .await
            .expect("shutdown ends over the stalled event log");
        assert_eq!(
            intake_ids(&runtime.module_events().await).len(),
            HELD_BY_THE_LOG,
            "the shutdown's drain took every queued event"
        );
        assert!(
            !report.drain.timed_out,
            "with nothing queued, the drain does not wait out its window: {:?}",
            report.drain
        );
        assert!(
            report.cleanup_completed(),
            "shutdown attests cleanup: {report:?}"
        );
    }

    /// Refills a drain may meet in one call; the row only needs more than
    /// the backlog.
    const REFILLS: usize = 32;

    /// One drain call takes the backlog it found on entry. The store puts
    /// an event back on the router for each event it writes, so the router
    /// never empties while the drain runs: a drain that ran until the router
    /// was empty would take every refill too, and against a store slower
    /// than arrivals it would never return.
    #[tokio::test(flavor = "multi_thread")]
    async fn one_drain_call_takes_the_backlog_it_found_while_the_router_refills() {
        let router_slot = Arc::new(OnceLock::new());
        let store = RefillingStore {
            router: Arc::clone(&router_slot),
            refills: AtomicUsize::new(REFILLS),
        };
        let (runtime, router) = runtime_over(
            "event-log-refilled-router",
            Box::new(store),
            Duration::from_millis(200),
        )
        .await;
        assert!(
            router_slot.set(router.clone()).is_ok(),
            "the store gets the router once"
        );
        queue(&router, "evt-backlog", QUEUED).await;

        tokio::time::timeout(Duration::from_secs(10), runtime.drain_mob_agent_events())
            .await
            .expect("one drain call returns while the router refills")
            .expect("the drain");
        let taken = intake_ids(&runtime.module_events().await);
        assert_eq!(
            taken.len(),
            QUEUED,
            "one call takes the backlog it found on entry and no refill: {taken:?}"
        );
        assert!(queued(&router) > 0, "the refills wait for the next call");
        let _ = runtime.shutdown().await;
    }

    /// Serving that ends while a drain is in the middle of an event lets
    /// that event finish, and the drain takes no event after it: the drain
    /// is told to stop and awaited, and stops before its next event. Here
    /// the drain has handed the first of two events to the log and waits for
    /// the module events' lock, which the row holds until serving has ended.
    /// Once the lock is free, the first event reaches the module events too,
    /// and the second stays queued for the shutdown's drains.
    #[tokio::test(flavor = "multi_thread")]
    async fn serving_that_ends_mid_event_lets_the_drain_finish_that_event() {
        let log = RecordingStore::default();
        let (runtime, router) = runtime_over(
            "event-log-serving-ends-mid-event",
            Box::new(log.clone()),
            Duration::from_millis(200),
        )
        .await;
        let runtime = Arc::new(runtime);
        queue(&router, "evt-mid-event", 2).await;
        let modules = Arc::clone(&runtime.module_runtime);
        let held = modules.lock().await;

        let (signal, signalled) = tokio::sync::oneshot::channel::<()>();
        let ended = Arc::new(AtomicBool::new(false));
        let serving = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            let ended = Arc::clone(&ended);
            async move {
                runtime
                    .serve_while_draining(async move {
                        let _ = signalled.await;
                        ended.store(true, Ordering::SeqCst);
                    })
                    .await;
            }
        });
        until(
            "the drain hands the first event to the log, then waits for the module events' lock",
            || log.ids() == ["evt-mid-event-0"],
        )
        .await;
        signal.send(()).expect("still serving");
        until("serving ends", || ended.load(Ordering::SeqCst)).await;
        drop(held);

        tokio::time::timeout(Duration::from_secs(10), serving)
            .await
            .expect("serving returns once its drain has finished the event")
            .expect("the serving task joins");
        let module_ids = intake_ids(&runtime.module_events().await);
        assert_eq!(
            module_ids,
            ["evt-mid-event-0"],
            "the event the drain was in the middle of reaches the module events, \
             and the drain takes no event after it"
        );
        assert_eq!(queued(&router), 1, "the second event stays queued");
        let _ = runtime.shutdown().await;
    }

    /// The forwarder cannot reach a first text waiting behind a full router.
    /// The backlog itself wakes the drain, but a partial batch waits.
    #[tokio::test(flavor = "current_thread")]
    async fn filling_the_router_wakes_the_drain_before_first_text() {
        use crate::unified_runtime::enqueue_forwarded_member_event;

        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let wake = tokio::sync::Notify::new();
        tokio::time::pause();
        enqueue_forwarded_member_event(&tx, &wake, forwarded("before"), false)
            .await
            .expect("admit first");
        assert!(
            tokio::time::timeout(Duration::from_millis(1), wake.notified())
                .await
                .is_err()
        );
        enqueue_forwarded_member_event(&tx, &wake, forwarded("last"), false)
            .await
            .expect("fill router");
        tokio::time::timeout(Duration::from_millis(1), wake.notified())
            .await
            .expect("full backlog wakes the drain");
        assert_eq!(
            rx.try_recv().expect("first event queued").envelope.event_id,
            "before"
        );
        assert_eq!(
            rx.try_recv().expect("last event queued").envelope.event_id,
            "last"
        );
        tokio::time::resume();
    }

    /// The manual drain holds the router at the module lock. Model the
    /// serving drain taking its wake and finding the router held.
    #[tokio::test(flavor = "current_thread")]
    async fn a_request_hands_back_the_wake_for_an_arrival_during_its_drain() {
        let store = RecordingStore::default();
        let (runtime, router) = runtime_over(
            "request-drain-wake",
            Box::new(store.clone()),
            Duration::from_millis(200),
        )
        .await;
        let runtime = Arc::new(runtime);
        queue(&router, "prior", 1).await;
        let held = runtime.module_runtime.lock().await;
        let request = tokio::spawn({
            let runtime = Arc::clone(&runtime);
            async move { runtime.drain_mob_agent_events().await }
        });
        until("the request took its backlog", || queued(&router) == 0).await;
        queue(&router, "later", 1).await;
        runtime.first_text_ready.notify_one();
        runtime.first_text_ready.notified().await;
        assert_eq!(
            runtime
                .drain_mob_agent_events_until(None)
                .await
                .expect("competing drain returns while the router is held"),
            DrainEnd::Done
        );
        drop(held);
        request
            .await
            .expect("request task joins")
            .expect("request drains its original backlog");
        assert_eq!(queued(&router), 1);
        tokio::time::pause();
        tokio::time::timeout(
            Duration::from_millis(1),
            runtime.first_text_ready.notified(),
        )
        .await
        .expect("the request returned the wake");
        tokio::time::resume();
        runtime
            .drain_mob_agent_events()
            .await
            .expect("drain the event that arrived during the request");
        // The log records intake order. The merged view breaks ties on
        // timestamp by event id, and both test events have timestamp 1.
        until("the log received both events", || store.ids().len() >= 2).await;
        assert_eq!(store.ids(), ["prior-0", "later-0"]);
        assert_eq!(
            intake_ids(&runtime.module_events().await),
            ["later-0", "prior-0"]
        );
        let _ = runtime.shutdown().await;
    }

    /// A member's first real text wakes the console before the next tick.
    /// Prior frames still reach it first and subsequent tokens do not wake
    /// the drain separately. Use simulated time so scheduler load is immaterial.
    #[tokio::test(flavor = "current_thread")]
    async fn first_text_wakes_the_console_drain_in_order_once_per_turn() {
        use crate::unified_runtime::{
            ForwardedAgentEvent, TrackedAgentEventStream, attach_member_event_stream,
            forwarded_member_event,
        };
        use futures::stream::{SelectAll, StreamExt};
        use meerkat_core::event::{AgentEvent, EventSourceIdentity};
        use meerkat_mob::{
            AgentIdentity, AgentRuntimeId, AttributedEvent, FenceToken, ProfileName,
            ids::Generation,
        };

        let (runtime, router) = runtime_over(
            "first-text-wake",
            Box::new(RecordingStore::default()),
            Duration::from_millis(200),
        )
        .await;
        let runtime = Arc::new(runtime);
        let console = runtime.console_events();
        console
            .register_runtime_identity("worker:0", "worker")
            .await;
        let mut events = console.subscribe();
        let text = |delta: &str| AgentEvent::TextDelta {
            delta: delta.to_string(),
            assistant_message_id: None,
        };
        let input = [
            text(""),
            text("first"),
            text("second"),
            AgentEvent::TurnStarted {
                turn_number: 2,
                assistant_message_id: None,
            },
            text("next"),
        ];
        let mut streams = SelectAll::new();
        let _attachment = attach_member_event_stream(
            &mut streams,
            TrackedAgentEventStream {
                mob_id: "first-text-wake".to_string(),
                durable_identity: None,
                member_identity: AgentIdentity::from("worker"),
                runtime_id: AgentRuntimeId::new(AgentIdentity::from("worker"), Generation::new(0)),
                fence_token: FenceToken::new(1),
            },
            ProfileName::from("worker"),
            Box::pin(futures::stream::iter((1..).zip(input).map(
                |(seq, payload)| {
                    meerkat_core::event::EventEnvelope::new_with_source(
                        EventSourceIdentity::runtime("test"),
                        seq,
                        None,
                        payload,
                    )
                },
            ))),
            None,
            None,
            None,
        );

        tokio::time::pause();
        let task = Arc::clone(&runtime).spawn_event_drain_task();
        let mut expected_ids = Vec::new();
        for wake in [false, true, false, false, true] {
            let Some(ForwardedAgentEvent::Event(event, context)) = streams.next().await else {
                panic!("missing member event")
            };
            assert_eq!(context.first_text, wake);
            let (source, source_fence_token, role, envelope, _, _) = *event;
            let forwarded = forwarded_member_event(AttributedEvent {
                source,
                source_fence_token,
                role,
                envelope,
            });
            expected_ids.push(forwarded.envelope.event_id.clone());
            context
                .enqueue(&router, &runtime.first_text_ready, forwarded)
                .await
                .expect("queue");
            if wake {
                for id in expected_ids.drain(..) {
                    let frame = tokio::time::timeout(Duration::from_millis(5), events.recv())
                        .await
                        .expect("projected before the 25 ms tick")
                        .expect("frame");
                    assert_eq!(frame.event_id, id);
                }
            } else {
                assert!(
                    tokio::time::timeout(Duration::from_millis(1), events.recv())
                        .await
                        .is_err()
                );
            }
        }
        task.abort();
        let _ = task.await;
        tokio::time::resume();
        let _ = runtime.shutdown().await;
    }

    /// Events a producer streams through the router in the drain task row:
    /// many router loads (the test router holds 16).
    const STREAM: usize = 200;

    /// The drain task drains again at once after a drain that took its whole
    /// backlog and left events queued, not a tick later. A producer streams
    /// many router loads through the router while the task drains it. The
    /// clock is paused, so it moves only while every task waits: the whole
    /// stream is taken within the task's first 25 ms tick, where a tick
    /// between router loads would take a tick per load.
    #[tokio::test(flavor = "current_thread")]
    async fn the_drain_task_takes_a_stream_of_router_loads_without_a_tick_between_them() {
        let (runtime, router) = runtime_over(
            "event-log-drain-task-stream",
            Box::new(RecordingStore::default()),
            Duration::from_millis(200),
        )
        .await;
        let runtime = Arc::new(runtime);
        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let producer = tokio::spawn({
            let router = router.clone();
            async move { queue(&router, "evt-stream", STREAM).await }
        });
        let drain_task = Arc::clone(&runtime).spawn_event_drain_task();
        while intake_ids(&runtime.module_events().await).len() < STREAM {
            assert!(
                started.elapsed() < Duration::from_mins(1),
                "the drain task takes the stream"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let took = started.elapsed();
        drain_task.abort();
        let _ = drain_task.await;
        producer.await.expect("the producer joins");
        tokio::time::resume();
        assert!(
            took < Duration::from_millis(50),
            "the stream is taken within the drain task's first tick, not a tick per \
             router load: {took:?}"
        );
        let _ = runtime.shutdown().await;
    }

    /// A batch the event log holds when the runtime stops is in the store
    /// when `shutdown()` returns. Here three events wait in a log that
    /// writes only when 64 wait or when it ends. The log's last flush used
    /// to run only when the runtime was dropped, after `shutdown()` had
    /// returned and a host may have closed its store's client: the store
    /// held nothing when the call returned.
    #[tokio::test(flavor = "multi_thread")]
    async fn shutdown_returns_with_the_pending_batch_in_the_store() {
        let log = RecordingStore::default();
        let (runtime, router) = runtime_with_log(
            "event-log-last-flush-stored",
            written_when_full_or_ended(Box::new(log.clone()), 64),
            Duration::from_secs(20),
            None,
        )
        .await;
        queue(&router, "evt-pending", 3).await;

        let report = tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
            .await
            .expect("shutdown ends");
        assert_eq!(
            log.ids(),
            ["evt-pending-0", "evt-pending-1", "evt-pending-2"],
            "the batch that waited at the stop is in the store when shutdown returns"
        );
        // The report is what it was: the wait for the last flush adds
        // nothing to it.
        assert!(
            !report.drain.timed_out,
            "the drains did not run out of their window: {:?}",
            report.drain
        );
        assert!(
            report.cleanup_completed(),
            "shutdown attests cleanup: {report:?}"
        );
    }

    /// A flush the store refuses says how many events it keeps for the
    /// retry it promises. Here the log writes when three events wait, and
    /// the store refuses the write. The line used to carry no count.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_flush_says_how_many_events_it_keeps_for_retry() {
        let failures = FlushFailures::default();
        let (runtime, router) = runtime_with_log(
            "event-log-flush-refused",
            written_when_full_or_ended(Box::new(RefusingStore), 3),
            Duration::from_secs(20),
            Some(failures.hook()),
        )
        .await;
        queue(&router, "evt-refused", 3).await;
        runtime
            .drain_mob_agent_events()
            .await
            .expect("the drain hands the log its three events");

        until("the refused flush is reported", || {
            !failures.lines().is_empty()
        })
        .await;
        let lines = failures.lines();
        let line = lines.first().expect("the refused flush's line");
        assert!(
            line.contains("3 events kept for retry") && line.contains("will retry in"),
            "the line says how many events wait for the retry it promises: {line}"
        );
        let _ = runtime.shutdown().await;
    }

    /// A store that refuses the log's last flush costs the events of that
    /// flush, since nothing retries once the log has ended: the line says
    /// how many events are lost and promises no retry, and shutdown returns
    /// without waiting out its drain window. The last flush used to run
    /// after `shutdown()` had returned, and its line promised a retry.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_last_flush_says_how_many_events_are_lost_and_promises_no_retry() {
        const DRAIN_WINDOW: Duration = Duration::from_secs(20);
        let failures = FlushFailures::default();
        let (runtime, router) = runtime_with_log(
            "event-log-last-flush-refused",
            written_when_full_or_ended(Box::new(RefusingStore), 64),
            DRAIN_WINDOW,
            Some(failures.hook()),
        )
        .await;
        queue(&router, "evt-lost", 3).await;

        let started = std::time::Instant::now();
        tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
            .await
            .expect("shutdown ends over a store that refuses the last flush");
        let took = started.elapsed();
        until("the refused last flush is reported", || {
            !failures.lines().is_empty()
        })
        .await;
        let lines = failures.lines();
        let line = lines.first().expect("the refused last flush's line");
        assert!(
            line.contains("3 events lost") && line.contains("no retry"),
            "the line says how many events are lost and that nothing retries them: {line}"
        );
        assert!(
            !line.contains("will retry"),
            "the line promises no retry: {line}"
        );
        assert!(
            took < DRAIN_WINDOW,
            "a refused last flush does not hold shutdown for its drain window: {took:?}"
        );
    }

    /// A store that never answers the log's last flush holds shutdown only
    /// to the end of its event drain window: shutdown stops waiting there,
    /// says that the flush has not ended and how many events the store has
    /// not taken, and returns. The store is asked
    /// for the batch inside the call; it used to be asked only when the
    /// runtime was dropped. The shutdown report is what it was: the line
    /// tells of the last flush, the report does not.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_last_flush_that_never_answers_holds_shutdown_to_the_end_of_its_drain_window() {
        const DRAIN_WINDOW: Duration = Duration::from_secs(3);
        let store = AskedThenStalled::default();
        let failures = FlushFailures::default();
        let (runtime, router) = runtime_with_log(
            "event-log-last-flush-stalled",
            written_when_full_or_ended(Box::new(store.clone()), 64),
            DRAIN_WINDOW,
            Some(failures.hook()),
        )
        .await;
        queue(&router, "evt-stalled", 3).await;

        let started = std::time::Instant::now();
        let report = tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
            .await
            .expect("shutdown ends although the store never answers the last flush");
        let took = started.elapsed();
        assert_eq!(
            store.asked(),
            3,
            "the store was asked for the batch before shutdown returned"
        );
        assert!(
            took >= DRAIN_WINDOW,
            "shutdown waited for the last flush to the end of its drain window: {took:?}"
        );
        until("the unfinished last flush is reported", || {
            !failures.lines().is_empty()
        })
        .await;
        let lines = failures.lines();
        let line = lines.first().expect("the unfinished last flush's line");
        assert!(
            line.contains("did not end within") && line.contains("3 events not yet in the store"),
            "the line says the last flush did not end within the drain window, and how many \
             events the store has not taken: {line}"
        );
        // The report is what it was: the line tells of the last flush, the
        // report does not.
        assert!(
            !report.drain.timed_out && report.cleanup_completed(),
            "the report says nothing of the last flush: {report:?}"
        );
    }

    /// A last flush the store answers late, but within the drain window, is
    /// waited for: shutdown returns once the store has answered, with the
    /// batch stored and no line. The wait is for the store, however long it
    /// takes inside the window.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_last_flush_the_store_answers_within_the_window_is_waited_for() {
        const STORE_ANSWERS_AFTER: Duration = Duration::from_millis(500);
        const DRAIN_WINDOW: Duration = Duration::from_secs(20);
        let store = GatedStore::default();
        let failures = FlushFailures::default();
        let (runtime, router) = runtime_with_log(
            "event-log-last-flush-slow-store",
            written_when_full_or_ended(Box::new(store.clone()), 64),
            DRAIN_WINDOW,
            Some(failures.hook()),
        )
        .await;
        queue(&router, "evt-slow", 3).await;

        let started = std::time::Instant::now();
        let answering = tokio::spawn({
            let store = store.clone();
            async move {
                tokio::time::sleep(STORE_ANSWERS_AFTER).await;
                store.let_it_answer();
            }
        });
        tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
            .await
            .expect("shutdown ends once the store has answered the last flush");
        let took = started.elapsed();
        assert_eq!(
            store.ids(),
            ["evt-slow-0", "evt-slow-1", "evt-slow-2"],
            "the batch is in the store when shutdown returns"
        );
        assert!(
            took >= STORE_ANSWERS_AFTER && took < DRAIN_WINDOW,
            "shutdown waited for the store, and not to the end of its window: {took:?}"
        );
        answering.await.expect("the answering task joins");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            failures.lines().is_empty(),
            "a last flush that ended within the window gives no line: {:?}",
            failures.lines()
        );
    }

    /// The bound is on the wait, not on the flush. A last flush the store
    /// has not answered when the drain window ends is left running: the line
    /// says how many events are not yet in the store, and they reach the
    /// store when it answers, as long as the process lives.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_last_flush_left_running_at_the_end_of_the_window_lands_when_the_store_answers() {
        const DRAIN_WINDOW: Duration = Duration::from_secs(3);
        let store = GatedStore::default();
        let failures = FlushFailures::default();
        let (runtime, router) = runtime_with_log(
            "event-log-last-flush-left-running",
            written_when_full_or_ended(Box::new(store.clone()), 64),
            DRAIN_WINDOW,
            Some(failures.hook()),
        )
        .await;
        queue(&router, "evt-late", 3).await;

        tokio::time::timeout(Duration::from_secs(30), runtime.shutdown())
            .await
            .expect("shutdown ends at the end of its drain window");
        assert_eq!(store.asked(), 3, "the store was asked for the batch");
        assert!(store.ids().is_empty(), "and has not answered");
        until("the unfinished last flush is reported", || {
            !failures.lines().is_empty()
        })
        .await;
        let lines = failures.lines();
        let line = lines.first().expect("the unfinished last flush's line");
        assert!(
            line.contains("3 events not yet in the store"),
            "the line counts the events the store has not taken: {line}"
        );

        store.let_it_answer();
        until("the last flush, left running, reaches the store", || {
            store.ids().len() == 3
        })
        .await;
        assert_eq!(store.ids(), ["evt-late-0", "evt-late-1", "evt-late-2"]);
    }
}

/// `app`, recording on every request it serves the hosts `listener`
/// serves ([`ServedHosts`](crate::gateway_composition::ServedHosts)), and
/// refusing a request whose JSON body uses a key the JSON layer reserves
/// for itself before any route runs, as a gateway's listener does
/// ([`crate::reserved_json_keys`]).
fn served_by(listener: &tokio::net::TcpListener, app: axum::Router) -> axum::Router {
    let app = crate::reserved_json_keys::refusing_reserved_json_keys(app);
    match listener.local_addr() {
        Ok(addr) => app.layer(axum::Extension(
            crate::gateway_composition::ServedHosts::new(addr, None),
        )),
        Err(_) => app,
    }
}
