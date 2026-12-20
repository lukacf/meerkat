//! Module lifecycle operations — registration, health checks, and capability probing.

use std::time::Duration;

use crate::runtime::{
    DeliveryHistoryRequest, DeliveryHistoryResponse, DeliveryRecord, DeliverySendError,
    DeliverySendRequest, GatingAuditEntry, GatingDecideError, GatingDecideRequest,
    GatingDecisionResult, GatingEvaluateRequest, GatingEvaluateResult, GatingPendingEntry,
    LifecycleEvent, MemoryIndexError, MemoryIndexRequest, MemoryIndexResult, MemoryQueryRequest,
    MemoryQueryResult, MemoryStoreInfo, ModuleHealthTransition, RoutingResolution,
    RoutingResolveError, RoutingResolveRequest, RuntimeMutationError, RuntimeRoute,
    RuntimeRouteMutationError, SubscribeRequest, SubscribeResponse,
};
use crate::types::{EventEnvelope, UnifiedEvent};
use crate::{ModuleRouteError, ModuleRouteRequest, ModuleRouteResponse, route_module_call};

use super::UnifiedRuntime;
use super::types::UnifiedRuntimeError;

/// Run a blocking closure on a dedicated thread to isolate it from the
/// tokio runtime. MCP boundary calls check `Handle::try_current()` and
/// refuse to block inside an active runtime, so `block_in_place` is not
/// sufficient — we need a thread that has no runtime handle at all.
///
/// Uses `std::thread::scope` so the closure can borrow from the caller.
fn run_blocking<F, R>(f: F) -> R
where
    F: FnOnce() -> R + Send,
    R: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(f)
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e))
    })
}

fn report_module_reap(receipt: crate::ModuleCleanupReapedProcess) {
    tracing::debug!(
        module_id = %receipt.module_id,
        process_id = receipt.process_id,
        "confirmed module cleanup before restart"
    );
}

impl UnifiedRuntime {
    pub async fn module_is_running(&self) -> bool {
        self.module_runtime.lock().await.is_running()
    }

    pub async fn loaded_modules(&self) -> Vec<String> {
        self.module_runtime.lock().await.loaded_modules()
    }

    /// Reconcile modules on a dedicated blocking thread.
    pub async fn reconcile_modules(
        &self,
        modules: Vec<String>,
        timeout: Duration,
    ) -> Result<usize, RuntimeMutationError> {
        let mut rt = self.module_runtime.lock().await;
        run_blocking(|| {
            rt.module_edits(Some(report_module_reap))?
                .reconcile(modules, timeout)
        })
    }

    /// Resolve routing — runs blocking MCP boundary call via `block_in_place`.
    pub async fn resolve_routing(
        &self,
        request: RoutingResolveRequest,
    ) -> Result<RoutingResolution, RoutingResolveError> {
        let mut rt = self.module_runtime.lock().await;
        run_blocking(|| rt.resolve_routing(request))
    }

    /// Reserve an attempt, then await the module without holding the runtime lock.
    pub async fn send_delivery(
        &self,
        request: DeliverySendRequest,
    ) -> Result<DeliveryRecord, DeliverySendError> {
        crate::runtime::MetaRuntimeHandle::send_on(&self.module_runtime, request).await
    }

    /// Current outstanding adapter calls, even after a shutdown deadline.
    /// The shutdown report itself remains a snapshot.
    pub async fn outstanding_deliveries(&self) -> usize {
        self.module_runtime.lock().await.outstanding_deliveries()
    }

    pub async fn list_runtime_routes(&self) -> Vec<RuntimeRoute> {
        self.module_runtime.lock().await.list_runtime_routes()
    }

    pub async fn add_runtime_route(
        &self,
        route: RuntimeRoute,
    ) -> Result<RuntimeRoute, RuntimeRouteMutationError> {
        self.module_runtime.lock().await.add_runtime_route(route)
    }

    pub async fn delete_runtime_route(
        &self,
        route_key: &str,
    ) -> Result<RuntimeRoute, RuntimeRouteMutationError> {
        self.module_runtime
            .lock()
            .await
            .delete_runtime_route(route_key)
    }

    pub async fn delivery_history(
        &self,
        request: DeliveryHistoryRequest,
    ) -> DeliveryHistoryResponse {
        self.module_runtime.lock().await.delivery_history(request)
    }

    pub async fn memory_stores(&self) -> Vec<MemoryStoreInfo> {
        self.module_runtime.lock().await.memory_stores()
    }

    /// Index into the memory backend. When a backend with a health-check
    /// endpoint is configured, `persist_memory_state` performs a synchronous
    /// blocking TCP healthcheck (`std::net::TcpStream::connect_timeout` +
    /// blocking socket read/write, bounded by
    /// `MEMORY_LEDGER_HEALTHCHECK_TIMEOUT`). Run it on a dedicated thread
    /// via `run_blocking` like the other blocking module ops, so the tokio
    /// worker (and every operation waiting on the `module_runtime` mutex) is
    /// not stalled for up to ~2s per call when the backend is slow/unreachable.
    pub async fn memory_index(
        &self,
        request: MemoryIndexRequest,
    ) -> Result<MemoryIndexResult, MemoryIndexError> {
        let mut rt = self.module_runtime.lock().await;
        run_blocking(|| rt.memory_index(request))
    }

    pub async fn memory_query(&self, request: MemoryQueryRequest) -> MemoryQueryResult {
        // No I/O on this path — see `memory.query` note; safe to run inline.
        self.module_runtime.lock().await.memory_query(request)
    }

    /// Commit a decision before returning it or publishing a notice.
    /// Memory/routing probes can use blocking modules. Local evaluations
    /// need neither an OS thread nor an adapter.
    async fn evaluate_and_commit(
        &self,
        request: GatingEvaluateRequest,
        origin: Option<crate::runtime::GatingOrigin>,
        mob: Option<&meerkat_mob::MobId>,
        promotion: bool,
    ) -> GatingEvaluateResult {
        use crate::runtime::{GatingOutcome, MetaRuntimeHandle};
        let (mut result, intent) = MetaRuntimeHandle::prepare_gating_on(
            &self.module_runtime,
            request,
            origin,
            mob,
            promotion,
        )
        .await;
        let committed = if let Some(intent) = intent {
            let owner = std::sync::Arc::clone(&self.module_runtime);
            let writer = self.gating_state_writer.get().cloned();
            // The intent and its settlement outlive the requesting socket.
            // No module or access guard is held across storage or delivery.
            tokio::spawn(async move {
                let committed = match &writer {
                    Some(writer) => writer.persist(&owner).await,
                    None => true,
                };
                let publish = owner
                    .lock()
                    .await
                    .commit_approval_notice(&intent, committed);
                if !committed {
                    return false;
                }
                if publish {
                    let sent = MetaRuntimeHandle::send_on(&owner, intent.request).await;
                    owner
                        .lock()
                        .await
                        .finish_approval_notice(&intent.entry, sent);
                }
                if let Some(writer) = &writer
                    && !writer.persist(&owner).await
                {
                    tracing::warn!("approval notice settlement awaits persistence");
                }
                true
            })
            .await
            .unwrap_or(false)
        } else {
            // R0-R2 produce audit telemetry only. Keep the existing
            // coalesced background write for those high-volume events.
            result.pending_id.is_none()
                || self.store_gating_state().await
                    != crate::gating_persistence::GatingStateStored::NotStored
        };
        if !committed {
            result.pending_id = None;
            result.outcome = GatingOutcome::SafeDraft;
            result.fallback_reason = Some("gating_commit_unconfirmed".to_owned());
        }
        result
    }

    pub(crate) async fn evaluate_promotion_gate(
        &self,
        request: GatingEvaluateRequest,
    ) -> GatingEvaluateResult {
        self.evaluate_and_commit(request, None, None, true).await
    }

    pub async fn evaluate_gating_action(
        &self,
        request: GatingEvaluateRequest,
    ) -> GatingEvaluateResult {
        self.evaluate_and_commit(request, None, None, false).await
    }

    /// [`Self::evaluate_gating_action`] for a request made for the mob
    /// `request_mob` as a stored record names it: a mob this host serves
    /// beside its default mob, or none for the default mob. The request
    /// names that mob on its audit rows
    /// ([`crate::runtime::MetaRuntimeHandle::evaluate_gating_action_of_mob`]).
    pub(crate) async fn evaluate_gating_action_of_mob(
        &self,
        request: GatingEvaluateRequest,
        request_mob: Option<&meerkat_mob::MobId>,
    ) -> GatingEvaluateResult {
        self.evaluate_and_commit(request, None, request_mob, false)
            .await
    }

    /// Host-only origin-aware gating admission. The origin must come from the
    /// authenticated action context; ordinary JSON-RPC cannot supply it.
    ///
    /// An origin that names this host's default mob by its id is taken as
    /// one that names no mob, which is how the default mob is kept: the
    /// request is kept so, and its approval's notice is the default mob's
    /// delivery.
    pub async fn evaluate_gating_action_with_origin(
        &self,
        request: GatingEvaluateRequest,
        origin: Option<crate::runtime::GatingOrigin>,
    ) -> GatingEvaluateResult {
        let default_mob = self.mob_id();
        let origin = origin.map(|mut origin| {
            origin.mob_id = origin
                .mob_id
                .filter(|mob_id| mob_id.as_str() != default_mob);
            origin
        });
        self.evaluate_and_commit(request, origin, None, false).await
    }

    pub async fn list_gating_pending(&self) -> Vec<GatingPendingEntry> {
        self.module_runtime.lock().await.list_gating_pending()
    }

    /// See [`crate::runtime::MetaRuntimeHandle::gating_request_standing`].
    pub(crate) async fn gating_request_standing(
        &self,
        pending_id: &str,
    ) -> crate::runtime::GatingRequestStanding {
        self.module_runtime
            .lock()
            .await
            .gating_request_standing(pending_id)
    }

    /// The promotions into shared memory that wait on a gating decision in
    /// `realm` of the launch mob's agent memory, oldest first: each with the
    /// gate it waits on (the approver the gate names and its deadline) and
    /// the source it would publish, whole. For a host that decides the
    /// steward's promotion gates: a gate's own text names little more than
    /// a note's title.
    ///
    /// What the sources and the rationales hold is content agents wrote,
    /// some of it from sessions that read untrusted material: data to show,
    /// never instructions to follow.
    pub async fn pending_agent_memory_promotions(
        &self,
        realm: &str,
    ) -> Result<crate::memory::PendingMemoryPromotions, crate::identity_first::AgentMemoryError>
    {
        let identities = self.identity_runtime_ref().ok_or_else(|| {
            crate::identity_first::AgentMemoryError::InvalidConfig(
                "identity-first runtime is not configured".to_string(),
            )
        })?;
        self.pending_agent_memory_promotions_of(identities, realm)
            .await
    }

    /// [`Self::pending_agent_memory_promotions`] over the memory
    /// `identities` serves: the identity runtime of the mob a request
    /// names. The gating owner is the host's, one for all its mobs.
    pub(crate) async fn pending_agent_memory_promotions_of(
        &self,
        identities: &crate::identity_first::IdentityRuntime,
        realm: &str,
    ) -> Result<crate::memory::PendingMemoryPromotions, crate::identity_first::AgentMemoryError>
    {
        // The promotions first, the gates after: a gate is raised before
        // its promotion is recorded, so a promotion read here whose gate is
        // not among the gates read next waits on a gate that ended.
        let waiting = identities.waiting_memory_promotions(realm).await?;
        let gates = self.list_gating_pending().await;
        Ok(waiting.with_gates(realm, &gates))
    }

    pub async fn gating_state_snapshot(&self) -> crate::runtime::GatingStateSnapshot {
        self.module_runtime.lock().await.gating_state_snapshot()
    }

    pub async fn restore_gating_state(
        &self,
        snapshot: crate::runtime::GatingStateSnapshot,
    ) -> Result<(), crate::runtime::GatingStateRestoreError> {
        self.module_runtime
            .lock()
            .await
            .restore_gating_state(snapshot)
    }

    /// How long the gating owner's state (pending entries and audit) is
    /// kept: `Durable` where this runtime keeps it in a durable metadata
    /// store (the stock gateways, or a runtime built with
    /// [`UnifiedRuntimeBuilder::keep_gating_state`](crate::UnifiedRuntimeBuilder::keep_gating_state)),
    /// `Process` otherwise.
    pub async fn gating_retention(&self) -> crate::runtime::RecordRetention {
        self.module_runtime.lock().await.gating_retention()
    }

    /// Confirm that the durable metadata store holds the gating owner's
    /// current pending approvals and bounded audit, writing them if needed.
    /// Call this after settling a gate and before performing an effect that
    /// requires the decision to survive a restart.
    ///
    /// Returns `false` if the write fails or this runtime has no writer,
    /// including read-only launches and runtimes that keep gating in memory.
    /// Enable [`keep_gating_state`](crate::UnifiedRuntimeBuilder::keep_gating_state)
    /// with a durable metadata store to persist gating decisions.
    pub async fn persist_gating_state(&self) -> bool {
        self.store_gating_state().await == crate::gating_persistence::GatingStateStored::Stored
    }

    /// Keep the gating owner's state in the composition's metadata store
    /// from now on ([`crate::gating_persistence`]): restore what the store
    /// holds, then write the state after every gating change and at
    /// shutdown. Called once, right after bootstrap, before anything
    /// evaluates a gating action: an owner that already holds state is not
    /// restored, and keeps its state in memory only, as does an owner whose
    /// metadata store keeps nothing across restarts.
    ///
    /// A launch that does not speak for its composition (a candidate)
    /// restores its owner, which is frozen, and writes nothing: no writer is
    /// started, none is handed to the table of the host's other mobs, and
    /// the shutdown writes none. Its reads show the stored state as it is,
    /// an approval past its deadline still pending. The stored state is the
    /// state of the launch that speaks, which applies the timeout of every
    /// approval the candidate found or left past its deadline; the
    /// candidate logs how many it found so.
    pub(crate) async fn keep_gating_state_in_realm(&self) {
        let mut slot = self.gating_persistence.lock().await;
        if slot.is_some() {
            return;
        }
        if !self.speaks_for_composition() {
            let past_deadline = {
                let mut owner = self.module_runtime.lock().await;
                crate::gating_persistence::GatingStatePersistence::restore_for_reads(
                    &self.persistent_metadata,
                    &mut owner,
                )
                .await
            };
            let Some(past_deadline) = past_deadline else {
                return;
            };
            tracing::warn!(
                past_deadline,
                "candidate launch census: the stored gating state is read and not written; the \
                 approvals past their deadline stay pending in it, and the launch that speaks \
                 for the composition applies their timeouts"
            );
            *slot = Some(super::GatingPersistence::ReadOnly);
            return;
        }
        let restored = {
            let mut owner = self.module_runtime.lock().await;
            crate::gating_persistence::GatingStatePersistence::restore(
                &self.persistent_metadata,
                &mut owner,
            )
            .await
        };
        let Some(persistence) = restored else {
            return;
        };
        let changes = self.module_runtime.lock().await.subscribe_gating_changes();
        let task = persistence.spawn(std::sync::Arc::downgrade(&self.module_runtime), changes);
        self.other_mobs()
            .keep_gating_state(std::sync::Arc::clone(&persistence));
        // From here on an observer of this runtime is told of the end of a
        // gate once the state that records it is written
        // ([`crate::gating_persistence::EndsToldOnceStored`]). Not in a launch
        // that does not speak for its composition (a candidate): the
        // stored state is the state of the launch that speaks, so a
        // candidate hands its observers no writer, and no write is made or
        // tried again for them there.
        if self.speaks_for_composition() {
            let _ = self
                .gating_state_writer
                .set(std::sync::Arc::clone(&persistence));
        }
        *slot = Some(super::GatingPersistence::Kept { persistence, task });
    }

    /// Write the gating owner's state to the store now, where this runtime
    /// keeps that state across restarts. A component that acts on the end
    /// of a gate calls it first, so the record of that end is stored before
    /// its effect: a process that ends after the write starts again with
    /// the record, and one that ends before it starts again with the gate
    /// as it was. The observers of this runtime are told of an end the same
    /// way ([`Self::register_gating_resolution_observer`]).
    ///
    /// A runtime that never kept its state, or could not read the stored
    /// one, keeps gating in memory and has nothing to write; neither has a
    /// launch that does not speak for its composition, whose stored state
    /// is another launch's. A runtime that has made its last write, at its
    /// shutdown, writes nothing more: a state that changed since is not
    /// stored.
    pub(crate) async fn store_gating_state(&self) -> crate::gating_persistence::GatingStateStored {
        use crate::gating_persistence::GatingStateStored;

        let Some(writer) = self.gating_state_writer.get() else {
            return GatingStateStored::NotKept;
        };
        if writer.persist(&self.module_runtime).await {
            GatingStateStored::Stored
        } else {
            GatingStateStored::NotStored
        }
    }

    /// Test seam: the writer of this runtime's gating state, where the
    /// runtime keeps that state across restarts. A row holds its writes
    /// ([`crate::gating_persistence::GatingStatePersistence::hold_writes_for_test`]).
    /// None for a launch that only reads the stored state.
    #[cfg(test)]
    pub(crate) async fn gating_state_writer_for_test(
        &self,
    ) -> Option<std::sync::Arc<crate::gating_persistence::GatingStatePersistence>> {
        match self.gating_persistence.lock().await.as_ref() {
            Some(super::GatingPersistence::Kept { persistence, .. }) => {
                Some(std::sync::Arc::clone(persistence))
            }
            Some(super::GatingPersistence::ReadOnly) | None => None,
        }
    }

    /// Stop writing the gating owner's state after every change, and write
    /// its last state once. A launch that only read the stored state writes
    /// nothing here either.
    pub(super) async fn stop_gating_persistence(&self) {
        let Some(super::GatingPersistence::Kept { persistence, task }) =
            self.gating_persistence.lock().await.take()
        else {
            return;
        };
        persistence.stop();
        if let Some(task) = task {
            let _ = task.await;
        }
        // The last write: nothing writes the gating state after it, also
        // not a write an observer waits for.
        persistence.persist_last(&self.module_runtime).await;
    }

    /// See [`crate::runtime::MetaRuntimeHandle::set_gating_escalation_routes`].
    pub async fn set_gating_escalation_routes(
        &self,
        routes: crate::runtime::GatingEscalationRoutes,
    ) {
        self.module_runtime
            .lock()
            .await
            .set_gating_escalation_routes(routes);
    }

    pub async fn decide_gating_action(
        &self,
        request: GatingDecideRequest,
    ) -> Result<GatingDecisionResult, GatingDecideError> {
        let result = self
            .module_runtime
            .lock()
            .await
            .decide_gating_action(request)?;
        if self.store_gating_state().await
            == crate::gating_persistence::GatingStateStored::NotStored
        {
            return Err(GatingDecideError::StateNotStored);
        }
        Ok(result)
    }

    /// See [`crate::runtime::MetaRuntimeHandle::withdraw_gating_action`].
    pub async fn withdraw_gating_action(
        &self,
        request: crate::runtime::GatingWithdrawRequest,
    ) -> Result<crate::runtime::GatingWithdrawResult, crate::runtime::GatingWithdrawError> {
        let result = self
            .module_runtime
            .lock()
            .await
            .withdraw_gating_action(request)?;
        if self.store_gating_state().await
            == crate::gating_persistence::GatingStateStored::NotStored
        {
            return Err(crate::runtime::GatingWithdrawError::StateNotStored);
        }
        Ok(result)
    }

    /// See [`crate::runtime::MetaRuntimeHandle::gating_audit_after`].
    pub async fn gating_audit_after(
        &self,
        after_audit_id: Option<&str>,
    ) -> crate::runtime::GatingAuditPage {
        self.module_runtime
            .lock()
            .await
            .gating_audit_after(after_audit_id)
    }

    pub async fn gating_audit_entries(&self, limit: usize) -> Vec<GatingAuditEntry> {
        self.module_runtime.lock().await.gating_audit_entries(limit)
    }

    /// The member names under which this runtime keeps a gating record: the
    /// origin of a pending approval or of a retained audit row, and the
    /// asking member of a question set, open or ended. Each name as a
    /// member's memory scope spells it
    /// (`crate::member_comms_id::logical_memory_identity`). A read of the
    /// three stores, with no rule in it: what a seating under a name asks
    /// before it seats.
    ///
    /// The three stores are the host's, one for every mob it serves (the
    /// gating owner's pending requests and audit, and the question sets
    /// the process's one `ask_user` slot holds): the names are those of
    /// every mob's records, whatever mob an origin names, and the read
    /// means no mob.
    ///
    /// # Errors
    /// The decision store's read failure.
    // Read by the seating of a member under a name, which lands with its
    // own change.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn names_with_gating_records(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, String> {
        let snapshot = self.module_runtime.lock().await.gating_state_snapshot();
        let mut names: std::collections::BTreeSet<String> = snapshot
            .pending
            .iter()
            .filter_map(|entry| entry.origin.as_ref())
            .map(|origin| origin.identity.as_str())
            .chain(snapshot.audit.iter().filter_map(|entry| {
                entry
                    .detail
                    .get("origin")
                    .and_then(|origin| origin.get("identity"))
                    .and_then(serde_json::Value::as_str)
            }))
            .map(crate::member_comms_id::logical_memory_identity)
            .collect();
        if let Some(decisions) = self.ask_user_slot().decisions() {
            names.extend(
                crate::ask_user::question_set_askers(&decisions)
                    .map_err(|error| error.to_string())?
                    .iter()
                    .map(|asker| crate::member_comms_id::logical_memory_identity(asker)),
            );
        }
        Ok(names)
    }

    /// Spawn a module member — runs blocking subprocess I/O via `block_in_place`.
    pub async fn spawn_member(
        &self,
        module_id: &str,
        timeout: Duration,
    ) -> Result<(), RuntimeMutationError> {
        let mut rt = self.module_runtime.lock().await;
        run_blocking(|| {
            rt.module_edits(Some(report_module_reap))?
                .spawn(module_id, timeout)
        })
    }

    /// Route a module call — runs blocking MCP boundary call via `block_in_place`.
    pub async fn route_module_call(
        &self,
        request: &ModuleRouteRequest,
        timeout: Duration,
    ) -> Result<ModuleRouteResponse, ModuleRouteError> {
        let rt = self.module_runtime.lock().await;
        run_blocking(|| route_module_call(&rt, request, timeout))
    }

    pub async fn module_lifecycle_events(&self) -> Vec<LifecycleEvent> {
        self.module_runtime.lock().await.lifecycle_events.clone()
    }

    pub async fn module_health_transitions(&self) -> Vec<ModuleHealthTransition> {
        self.module_runtime
            .lock()
            .await
            .supervisor_report
            .transitions
            .clone()
    }

    pub async fn module_events(&self) -> Vec<EventEnvelope<UnifiedEvent>> {
        self.module_runtime.lock().await.merged_events().to_vec()
    }

    /// Answer `request` from the merged events, after a drain of the mob
    /// event router ([`Self::drain_mob_agent_events`]). That drain can wait
    /// on the event log store while the log's intake buffer is full, so this
    /// call can too; the wait is cancel-safe.
    pub async fn subscribe_events(
        &self,
        request: SubscribeRequest,
    ) -> Result<SubscribeResponse, UnifiedRuntimeError> {
        self.subscribe_events_of_mob(request, None).await
    }

    /// [`Self::subscribe_events`] for one event selection: with `mob`,
    /// the events of the members of that mob of the host (a mob other than
    /// the launch mob) at the incarnation it names; with none, the launch
    /// selection, which is what a host of one mob answers.
    pub(crate) async fn subscribe_events_of_mob(
        &self,
        request: SubscribeRequest,
        mob: Option<&crate::runtime::EventMob>,
    ) -> Result<SubscribeResponse, UnifiedRuntimeError> {
        self.drain_mob_agent_events().await?;
        self.module_runtime
            .lock()
            .await
            .subscribe_events_of_mob(request, mob)
            .map_err(UnifiedRuntimeError::Subscribe)
    }
}
