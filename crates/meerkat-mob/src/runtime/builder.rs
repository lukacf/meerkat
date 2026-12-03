use super::*;
use crate::machines::mob_machine as mob_dsl;
use crate::store::authority_validating_mob_run_store;
use crate::store::private::MobEventStoreSealed as _;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use meerkat_core::comms::{
    CommsTrustMutation, CommsTrustMutationAuthority, CommsTrustMutationResult, PeerId, SendError,
    TrustedPeerDescriptor,
};
#[cfg(feature = "runtime-adapter")]
use std::collections::HashSet;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

const MOB_COMMAND_CHANNEL_CAPACITY: usize = 4096;

/// How long a resume waits for the answer to the first attempt at a
/// recovered Stop or Complete before it hands the mob back anyway. The
/// attempt then finishes, or is retried, in the background: a Stop held on
/// a member or a placed completion can take up to its own hang guards, and
/// a host that must see the phase such a slow Stop leaves waits for it
/// itself (its `MobStopped` in the mob's event stream).
pub(super) const RECOVERED_PHASE_INTENT_FIRST_ATTEMPT_WAIT: std::time::Duration =
    std::time::Duration::from_secs(5);

#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
type RuntimeStartFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<MobHandle, MobError>> + Send + 'static>,
>;
#[cfg(all(feature = "runtime-adapter", target_arch = "wasm32"))]
type RuntimeStartFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<MobHandle, MobError>> + 'static>>;

#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
type RuntimeActorFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>;
#[cfg(all(feature = "runtime-adapter", target_arch = "wasm32"))]
type RuntimeActorFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'static>>;

// Erase the actor loop before passing it to the executor. Constructing the
// concrete actor future in an already-large runtime-bootstrap poll frame can
// otherwise exhaust a production-size worker stack before Tokio owns it.
#[cfg(feature = "runtime-adapter")]
#[inline(never)]
fn runtime_actor_future(
    actor: MobActor,
    command_rx: mpsc::Receiver<super::scope_gate::RoutedMobCommand>,
) -> RuntimeActorFuture {
    Box::pin(actor.run(command_rx))
}

/// Publishes how the actor task ended: `Returned` once the actor future
/// returned, `Lost` when the task ends any other way (a panic or an abort
/// drops this guard without the future returning).
///
/// A lost task closes the mob's admission first (D67,
/// `MobAdmissionCloseReason::ActorLost`): the actor closes it on its own
/// exits, but a lost task never reaches them. The guard shares the mob's
/// ownership state (the `Arc` every handle holds) and a clone of the
/// actor's admission sender, so the close is decided under the same lock as
/// owner acquisition and published on the same channel. The clone drops with
/// the guard, so the channel still closes when the task ends.
struct ActorTaskEndGuard {
    observations: Option<Arc<super::MemberLifecycleObservations>>,
    ownership: Arc<super::admission_close::MobOwnership>,
    admission_closed_tx:
        tokio::sync::watch::Sender<Option<super::admission_close::MobAdmissionCloseReason>>,
}

impl ActorTaskEndGuard {
    /// The actor future returned.
    fn returned(mut self) {
        if let Some(observations) = self.observations.take() {
            observations.record_actor_task_end(super::ActorTaskEnd::Returned);
        }
    }

    /// Close admission for a task that ended without its future returning,
    /// keeping an earlier close's reason.
    fn close_admission_for_lost_task(&self) {
        use super::admission_close::{
            CloseDecision, CloseRequest, MobAdmissionCloseReason, MobBusy,
        };
        if let CloseDecision::Closed { reason, .. } = self.ownership.decide(
            CloseRequest::Unconditional(MobAdmissionCloseReason::ActorLost),
            MobBusy::default,
        ) {
            self.admission_closed_tx.send_replace(Some(reason));
        }
    }
}

impl Drop for ActorTaskEndGuard {
    fn drop(&mut self) {
        if let Some(observations) = self.observations.take() {
            // Closed before `Lost` is published, so whoever observes the
            // lost task also observes the close.
            self.close_admission_for_lost_task();
            observations.record_actor_task_end(super::ActorTaskEnd::Lost);
        }
    }
}

fn placed_orchestrator_resume_notification_is_non_gating(error: &MobError) -> bool {
    // This turn is informational and runs before the restored controller has
    // re-probed placed hosts. Any well-formed terminal response from the
    // remote host (including a stale-incarnation refusal) is therefore an
    // observation for later reconciliation, not a reason to suppress the
    // controller actor. Local validation/corruption and uncertain trust
    // rollback remain outside this allowlist and fail recovery closed.
    match error {
        MobError::BridgeRequestTimedOut { .. }
        | MobError::BridgeCommandRejected { .. }
        | MobError::BridgeDeliveryRejected { .. } => true,
        MobError::CommsError(error) => matches!(
            error,
            SendError::PeerNotFound(_)
                | SendError::PeerOffline
                | SendError::Transport(_)
                | SendError::AmbiguousDelivery { .. }
        ),
        _ => false,
    }
}

fn settle_placed_orchestrator_resume_notification(
    member_id: &AgentIdentity,
    result: Result<(), MobError>,
) -> Result<(), MobError> {
    match result {
        Ok(()) => Ok(()),
        Err(error) if placed_orchestrator_resume_notification_is_non_gating(&error) => {
            tracing::warn!(
                %member_id,
                error = %error,
                "placed orchestrator resume notification was unavailable; continuing recovery"
            );
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Realize the informational turn promised by
/// `notify_orchestrator_on_resume` after the caller has durably resumed the
/// mob and restored its live member material. Placement is machine-owned;
/// local AutonomousHost and TurnDriven realizations retain their existing
/// delivery semantics.
pub(super) struct OrchestratorResumeNotification {
    member_id: AgentIdentity,
    runtime_mode: crate::MobRuntimeMode,
    bridge_session_id: meerkat_core::SessionId,
    turn_member_ref: crate::event::MemberRef,
    message: String,
    placed_turn_context: Option<super::provisioner::PlacedTurnDeliveryContext>,
}

pub(super) fn plan_orchestrator_resume_notification(
    definition: &MobDefinition,
    orchestrator_entry: &RosterEntry,
    dsl_authority: &crate::machines::mob_machine::MobMachineAuthority,
) -> Result<Option<OrchestratorResumeNotification>, MobError> {
    let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(
        &orchestrator_entry.agent_identity,
    );
    if dsl_authority
        .state()
        .member_restore_failures
        .contains_key(&dsl_identity)
    {
        tracing::warn!(
            member_id = %orchestrator_entry.agent_identity,
            "Skipping orchestrator resume notification because the orchestrator is Broken"
        );
        return Ok(None);
    }

    let active_count = dsl_authority
        .state()
        .identity_to_runtime
        .values()
        .filter(|runtime_id| {
            dsl_authority.state().live_runtime_ids.contains(*runtime_id)
                && dsl_authority.state().member_state_markers.get(*runtime_id)
                    != Some(&crate::machines::mob_machine::MobMemberState::Retiring)
        })
        .count();
    let wired_edges = dsl_authority.state().wiring_edges.len();
    let machine_session_id = dsl_authority
        .state()
        .member_session_bindings
        .get(&dsl_identity)
        .ok_or_else(|| {
            MobError::Internal("orchestrator entry missing MobMachine session binding".to_string())
        })?;
    let bridge_session_id =
        meerkat_core::types::SessionId::parse(&machine_session_id.0).map_err(|error| {
            MobError::Internal(format!(
                "orchestrator entry has invalid MobMachine session binding '{}': {error}",
                machine_session_id.0
            ))
        })?;
    let resume_message = format!(
        "Mob '{}' resumed with {} active meerkats and {} wiring links. Reconcile worker state and continue orchestration.",
        definition.id, active_count, wired_edges
    );
    let placed_turn_context = if let Some(host_id) = dsl_authority
        .state()
        .member_placement
        .get(&dsl_identity)
        .cloned()
    {
        let state = dsl_authority.state();
        if state.host_bind_phase.get(&host_id).copied()
            != Some(crate::machines::mob_machine::HostBindPhase::Bound)
        {
            return Err(MobError::Internal(format!(
                "orchestrator resume placement host '{}' is not bound",
                host_id.0
            )));
        }
        let generation = state
            .identity_runtime_generations
            .get(&dsl_identity)
            .copied()
            .ok_or_else(|| {
                MobError::Internal("orchestrator resume missing machine generation".to_string())
            })?;
        let fence_token = state
            .identity_runtime_fence_tokens
            .get(&dsl_identity)
            .copied()
            .ok_or_else(|| {
                MobError::Internal("orchestrator resume missing machine fence token".to_string())
            })?;
        let host_binding_generation = state
            .current_placed_spawn_host_binding_generations
            .get(&dsl_identity)
            .copied()
            .ok_or_else(|| {
                MobError::Internal(
                    "orchestrator resume missing carrier host binding generation".to_string(),
                )
            })?;
        if state.host_binding_generations.get(&host_id).copied() != Some(host_binding_generation) {
            return Err(MobError::Internal(format!(
                "orchestrator resume carrier binding generation {host_binding_generation} is stale against host '{}'",
                host_id.0
            )));
        }
        let crate::event::MemberRef::BackendPeer {
            session_id: route_session_id,
            ..
        } = &orchestrator_entry.member_ref
        else {
            return Err(MobError::Internal(
                "placed orchestrator resume has no remote-session peer route".to_string(),
            ));
        };
        if route_session_id
            .as_ref()
            .is_some_and(|session_id| session_id != &bridge_session_id)
        {
            return Err(MobError::Internal(
                "placed orchestrator resume route is stale against machine session".to_string(),
            ));
        }
        Some(super::provisioner::PlacedTurnDeliveryContext {
            input_id: meerkat_core::time_compat::new_uuid_v7().to_string(),
            transcript_interaction_id: None,
            expected_member: meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation {
                mob_id: definition.id.to_string(),
                agent_identity: orchestrator_entry.agent_identity.to_string(),
                host_id: host_id.0,
                binding_generation: host_binding_generation,
                member_session_id: bridge_session_id.to_string(),
                generation: generation.0,
                fence_token: fence_token.0,
            },
            outcome_tracking: None,
            bounded_result_spec: None,
        })
    } else {
        None
    };
    let turn_member_ref = match (&orchestrator_entry.member_ref, &placed_turn_context) {
        (
            crate::event::MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                ..
            },
            Some(_),
        ) => crate::event::MemberRef::BackendPeer {
            peer_id: peer_id.clone(),
            address: address.clone(),
            pubkey: *pubkey,
            bootstrap_token: bootstrap_token.clone(),
            session_id: Some(bridge_session_id.clone()),
        },
        _ => orchestrator_entry.member_ref.clone(),
    };
    Ok(Some(OrchestratorResumeNotification {
        member_id: orchestrator_entry.agent_identity.clone(),
        runtime_mode: orchestrator_entry.runtime_mode,
        bridge_session_id,
        turn_member_ref,
        message: resume_message,
        placed_turn_context,
    }))
}

pub(super) async fn realize_planned_orchestrator_resume_notification(
    plan: OrchestratorResumeNotification,
    session_service: &dyn MobSessionService,
    provisioner: &dyn MobProvisioner,
) -> Result<(), MobError> {
    let OrchestratorResumeNotification {
        member_id,
        runtime_mode,
        bridge_session_id,
        turn_member_ref,
        message: resume_message,
        placed_turn_context,
    } = plan;
    if placed_turn_context.is_some() {
        // Placement selects the owner before runtime mode. A placed
        // AutonomousHost session belongs to the member host just like a
        // placed TurnDriven one; never use this controller's injector.
        let notification = provisioner
            .start_turn_with_correlation(
                &turn_member_ref,
                meerkat_core::service::StartTurnRequest {
                    injected_context: Vec::new(),
                    prompt: resume_message.into(),
                    system_prompt: None,
                    event_tx: None,
                    runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
                },
                placed_turn_context,
            )
            .await
            .map(|_| ());
        settle_placed_orchestrator_resume_notification(&member_id, notification)?;
    } else {
        match runtime_mode {
            crate::MobRuntimeMode::AutonomousHost => {
                let injector = session_service
                    .interaction_event_injector(&bridge_session_id)
                    .await
                    .ok_or_else(|| MobError::MissingMemberCapability {
                        member_id: member_id.clone(),
                        capability: crate::error::MobMemberCapability::InteractionEventInjector,
                        context: "orchestrator resume notification",
                    })?;
                injector
                    .inject(
                        resume_message.into(),
                        meerkat_core::PlainEventSource::Rpc,
                        meerkat_core::types::HandlingMode::Queue,
                        None,
                    )
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "orchestrator resume inject failed for '{member_id}': {error}"
                        ))
                    })?;
            }
            crate::MobRuntimeMode::TurnDriven => {
                provisioner
                    .start_turn_with_correlation(
                        &turn_member_ref,
                        meerkat_core::service::StartTurnRequest {
                            injected_context: Vec::new(),
                            prompt: resume_message.into(),
                            system_prompt: None,
                            event_tx: None,
                            runtime: meerkat_core::service::StartTurnRuntimeSemantics::default(),
                        },
                        None,
                    )
                    .await?;
            }
        }
    }
    Ok(())
}

impl OrchestratorResumeNotification {
    /// Whether realizing this notification completes without waiting on the
    /// orchestrator's turn: a local AutonomousHost notification is a queued
    /// injection. A local TurnDriven or placed notification runs the
    /// orchestrator's whole turn.
    pub(super) fn realizes_without_a_turn(&self) -> bool {
        self.placed_turn_context.is_none()
            && self.runtime_mode == crate::MobRuntimeMode::AutonomousHost
    }

    /// The orchestrator's session the notification is injected into or run
    /// on.
    pub(super) fn session_id(&self) -> &meerkat_core::SessionId {
        &self.bridge_session_id
    }
}

/// A resume notification that runs the orchestrator's turn, as the actor's
/// lifecycle owner holds it (`MobActor::lifecycle_tasks`): no resume awaits
/// it, since its model and tool work may need the very restore that resume
/// is part of (a mob tool that spawns, wires, lists or restores). The owner
/// joins it and surfaces its typed failure like every other orchestrator
/// lifecycle delivery. A delivery failure is also recorded as a mob event
/// naming the planned target, so a host observes it through the ordinary
/// event channel after the resume has returned. The realization ends at the
/// notification input's terminal, so the event is recorded once, after the
/// runtime's bounded retries, and never for a notification a retry delivers.
/// The cold resume and the explicit resume (the lift) both hand their turn
/// notifications here.
pub(super) async fn realize_orchestrator_resume_notification_turn(
    plan: OrchestratorResumeNotification,
    session_service: Arc<dyn MobSessionService>,
    provisioner: Arc<dyn MobProvisioner>,
    emitter: super::events::MobEventEmitter,
) -> Result<(), MobError> {
    let member_id = plan.member_id.clone();
    let session_id = plan.bridge_session_id.clone();
    let outcome = realize_planned_orchestrator_resume_notification(
        plan,
        session_service.as_ref(),
        provisioner.as_ref(),
    )
    .await;
    if let Err(error) = &outcome
        && let Err(record_error) = emitter
            .orchestrator_resume_notification_failed(
                member_id.clone(),
                session_id,
                error.to_string(),
            )
            .await
    {
        tracing::warn!(
            member_id = %member_id,
            error = %error,
            record_error = %record_error,
            "orchestrator resume notification failure could not be recorded"
        );
    }
    outcome
}

#[cfg(feature = "runtime-adapter")]
pub(super) async fn drive_recovered_placed_lifecycle_intent(
    handle: MobHandle,
    intent: mob_dsl::PlacedCompletionLifecycleIntentKind,
    mut first_attempt_answered: Option<tokio::sync::oneshot::Sender<()>>,
) {
    #[cfg(test)]
    {
        let hold = RECOVERED_LIFECYCLE_DRIVER_HOLDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(handle.mob_id().as_str())
            .cloned();
        if let Some(hold) = hold {
            hold.notified().await;
        }
    }
    let mut retry_delay = std::time::Duration::from_millis(25);
    loop {
        if handle.command_tx.is_closed() {
            return;
        }
        let result = match intent {
            mob_dsl::PlacedCompletionLifecycleIntentKind::Stop => handle.stop().await.map(|_| ()),
            mob_dsl::PlacedCompletionLifecycleIntentKind::Reset => handle.reset().await,
            mob_dsl::PlacedCompletionLifecycleIntentKind::Complete => handle.complete().await,
            mob_dsl::PlacedCompletionLifecycleIntentKind::RetireAll => handle.retire_all().await,
            mob_dsl::PlacedCompletionLifecycleIntentKind::Destroy => handle
                .destroy()
                .await
                .map(|_| ())
                .map_err(|error| MobError::Internal(error.to_string())),
        };
        // The resume waiting on the first attempt returns once it is
        // answered, whatever the answer; later attempts run unwatched.
        if let Some(answered) = first_attempt_answered.take() {
            let _ = answered.send(());
        }
        match result {
            Ok(()) => return,
            // The actor has exited, or it refuses the intent for the rest of
            // its life: a Reset is in the Closing set, so once admission is
            // closed (a failed Shutdown, a stand-down) no retry can run it.
            // The durable intent stays recorded, and the next start drives
            // it again.
            Err(MobError::ActorCommandChannelClosed | MobError::AdmissionClosed { .. }) => return,
            Err(error) => {
                tracing::warn!(
                    mob_id = %handle.mob_id(),
                    ?intent,
                    error = %error,
                    retry_delay_ms = retry_delay.as_millis(),
                    "automatic recovery of typed placed lifecycle intent remains incomplete"
                );
                tokio::time::sleep(retry_delay).await;
                retry_delay = retry_delay
                    .saturating_mul(2)
                    .min(std::time::Duration::from_secs(2));
            }
        }
    }
}

#[cfg(test)]
static NEXT_TEST_ACTOR_RUNTIME_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);
/// Test seam: the recovery driver of a mob named here waits for the notify
/// before its first attempt, as a Stop whose answer does not come.
#[cfg(test)]
pub(super) static RECOVERED_LIFECYCLE_DRIVER_HOLDS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, Arc<tokio::sync::Notify>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));
#[cfg(test)]
static LATEST_TEST_ACTOR_RUNTIME_BY_MOB: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, u64>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));
#[cfg(test)]
static ACTOR_OWNED_STARTUP_WORKERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<u64, usize>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));

#[cfg(test)]
struct ActorOwnedStartupWorkerGuard {
    actor_runtime_id: u64,
}

#[cfg(test)]
impl ActorOwnedStartupWorkerGuard {
    fn new(actor_runtime_id: u64) -> Self {
        let mut workers = ACTOR_OWNED_STARTUP_WORKERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *workers.entry(actor_runtime_id).or_default() += 1;
        Self { actor_runtime_id }
    }
}

#[cfg(test)]
impl Drop for ActorOwnedStartupWorkerGuard {
    fn drop(&mut self) {
        let mut workers = ACTOR_OWNED_STARTUP_WORKERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let std::collections::btree_map::Entry::Occupied(mut entry) =
            workers.entry(self.actor_runtime_id)
        {
            if *entry.get() > 1 {
                *entry.get_mut() -= 1;
            } else {
                entry.remove();
            }
        }
    }
}

#[cfg(test)]
fn register_actor_runtime_for_test(mob_id: &MobId) -> u64 {
    let actor_runtime_id =
        NEXT_TEST_ACTOR_RUNTIME_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    LATEST_TEST_ACTOR_RUNTIME_BY_MOB
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(mob_id.to_string(), actor_runtime_id);
    actor_runtime_id
}

#[cfg(test)]
pub(super) fn latest_actor_owned_startup_worker_count_for_test(mob_id: &MobId) -> usize {
    let actor_runtime_id = LATEST_TEST_ACTOR_RUNTIME_BY_MOB
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(mob_id.as_str())
        .copied();
    let Some(actor_runtime_id) = actor_runtime_id else {
        return 0;
    };
    ACTOR_OWNED_STARTUP_WORKERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&actor_runtime_id)
        .copied()
        .unwrap_or(0)
}

/// Test seam: the journal cursors each later read of a mob's start handed
/// its consumers, by mob and by read, in the order the reads ran.
#[cfg(test)]
static START_LOG_READS_FOR_TEST: std::sync::LazyLock<
    std::sync::Mutex<std::collections::BTreeMap<String, Vec<(&'static str, Vec<u64>)>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::BTreeMap::new()));

#[cfg(test)]
fn record_start_log_read_for_test<'a>(
    mob_id: &MobId,
    read: &'static str,
    events: impl Iterator<Item = &'a crate::event::MobEvent>,
) {
    START_LOG_READS_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(mob_id.to_string())
        .or_default()
        .push((read, events.map(|event| event.cursor).collect()));
}

/// The reads [`record_start_log_read_for_test`] recorded for `mob_id` since
/// the last take.
#[cfg(test)]
pub(super) fn take_start_log_reads_for_test(mob_id: &MobId) -> Vec<(&'static str, Vec<u64>)> {
    START_LOG_READS_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(mob_id.as_str())
        .unwrap_or_default()
}

/// What a read of the journal past an event already read found.
///
/// The journal is append-only and its cursors only grow, so the journal
/// now is the events read before followed by the events after the last of
/// them. A reader that holds that last event reads from it on, and takes
/// what follows as the tail only when the store answers that event first,
/// unchanged. A store that does not (its journal was cleared, and a journal
/// written since may reuse its cursors) is read whole.
pub(super) enum LaterLogRead {
    /// The events appended after the last event read before, of every mob,
    /// in cursor order.
    Appended(Vec<crate::event::MobEvent>),
    /// The whole journal: nothing was read before, or the store no longer
    /// answers the last event read before where it was read.
    Whole(Vec<crate::event::MobEvent>),
}

impl LaterLogRead {
    const PAGE: usize = 256;

    /// Read what `store` holds past `last`, the last journal event a reader
    /// read before (`None`: it read none): the events from `last` on, in
    /// pages, or the whole journal when `last` does not come back first.
    pub(super) async fn after(
        store: &dyn MobEventStore,
        last: Option<&crate::event::MobEvent>,
    ) -> Result<Self, crate::store::MobStoreError> {
        let Some(last) = last else {
            return Ok(Self::Whole(store.replay_all().await?));
        };
        // A poll answers the events after a cursor, so the cursor before
        // the last event's reads that event back first.
        let mut after_cursor = last.cursor.saturating_sub(1);
        let mut anchored = false;
        let mut appended = Vec::new();
        loop {
            let page = store.poll(after_cursor, Self::PAGE).await?;
            let complete = page.len() < Self::PAGE;
            let mut page = page.into_iter();
            if !anchored {
                match page.next() {
                    Some(first) if super::delivery_scope::same_journal_event(&first, last) => {
                        anchored = true;
                        after_cursor = first.cursor;
                    }
                    _ => return Ok(Self::Whole(store.replay_all().await?)),
                }
            }
            for event in page {
                after_cursor = event.cursor;
                appended.push(event);
            }
            if complete {
                return Ok(Self::Appended(appended));
            }
        }
    }
}

/// The mob's event log as a resume's first read decoded it, kept so that
/// the later reads of the same start decode only the events appended since
/// ([`LaterLogRead`]) instead of the whole log again.
#[cfg(feature = "runtime-adapter")]
pub(super) struct ResumeEventLog {
    /// The last event of the first read, of any mob (`None`: an empty log).
    last: Option<crate::event::MobEvent>,
    /// The other mobs' events of the first read, in cursor order. The
    /// resume keeps its own mob's events itself.
    other_mobs: Vec<crate::event::MobEvent>,
}

#[cfg(feature = "runtime-adapter")]
impl ResumeEventLog {
    /// Split `first_read`, the whole log in cursor order, into this record
    /// and `mob_id`'s own events.
    pub(super) fn of_first_read(
        first_read: Vec<crate::event::MobEvent>,
        mob_id: &MobId,
    ) -> (Self, Vec<crate::event::MobEvent>) {
        let last = first_read.last().cloned();
        let (mob_events, other_mobs) = first_read
            .into_iter()
            .partition(|event| event.mob_id == *mob_id);
        (Self { last, other_mobs }, mob_events)
    }

    /// Read what the store holds past the first read.
    pub(super) async fn read_later(
        &self,
        store: &dyn MobEventStore,
    ) -> Result<LaterLogRead, crate::store::MobStoreError> {
        LaterLogRead::after(store, self.last.as_ref()).await
    }

    /// The part of `mob_events` (the resume's own vector, in cursor order)
    /// that the first read decoded: the events up to the first read's last
    /// cursor. What the resume appended since lies past it and is read back
    /// from the store with everything else appended since.
    fn first_read_part<'a>(
        &self,
        mob_events: &'a [crate::event::MobEvent],
    ) -> &'a [crate::event::MobEvent] {
        let last_cursor = self.last.as_ref().map_or(0, |last| last.cursor);
        &mob_events[..mob_events.partition_point(|event| event.cursor <= last_cursor)]
    }

    /// `mob_id`'s events of the log as `later` read it, in cursor order: a
    /// whole replay filtered to the mob, without decoding the first read's
    /// events again.
    pub(super) fn mob_events_now<'a>(
        &self,
        mob_events: &'a [crate::event::MobEvent],
        later: &'a LaterLogRead,
        mob_id: &MobId,
    ) -> Vec<&'a crate::event::MobEvent> {
        let (first, rest) = match later {
            LaterLogRead::Appended(appended) => {
                (self.first_read_part(mob_events), appended.as_slice())
            }
            LaterLogRead::Whole(whole) => (&[][..], whole.as_slice()),
        };
        first
            .iter()
            .chain(rest.iter().filter(|event| event.mob_id == *mob_id))
            .collect()
    }

    /// The whole log as `later` read it, of every mob, in cursor order: what
    /// a whole replay answers, without decoding the first read's events
    /// again.
    pub(super) fn whole_log_now(
        self,
        mut mob_events: Vec<crate::event::MobEvent>,
        later: LaterLogRead,
    ) -> Vec<crate::event::MobEvent> {
        match later {
            LaterLogRead::Whole(whole) => whole,
            LaterLogRead::Appended(appended) => {
                let first_read_len = self.first_read_part(&mob_events).len();
                mob_events.truncate(first_read_len);
                if !self.other_mobs.is_empty() {
                    mob_events.extend(self.other_mobs);
                    mob_events.sort_by_key(|event| event.cursor);
                }
                mob_events.extend(appended);
                mob_events
            }
        }
    }
}

pub(super) struct ResumeTrustMutation {
    pub(super) comms: Arc<dyn CoreCommsRuntime>,
    pub(super) operation: ResumeTrustMutationOperation,
    pub(super) authority: CommsTrustMutationAuthority,
}

pub(super) enum ResumeTrustMutationOperation {
    Add(TrustedPeerDescriptor),
    Remove(String),
}

pub(super) fn recovered_endpoint_runtime_is_retiring(
    state: &crate::machines::mob_machine::MobMachineState,
    identity: &crate::machines::mob_machine::AgentIdentity,
) -> bool {
    let Some(runtime_id) = state.identity_to_runtime.get(identity) else {
        return false;
    };
    state.member_state_markers.get(runtime_id)
        == Some(&crate::machines::mob_machine::MobMemberState::Retiring)
}

pub(super) fn recovered_member_edge_allows_trust_repair(
    state: &crate::machines::mob_machine::MobMachineState,
    edge: &crate::machines::mob_machine::WiringEdge,
) -> bool {
    !recovered_endpoint_runtime_is_retiring(state, &edge.a)
        && !recovered_endpoint_runtime_is_retiring(state, &edge.b)
}

pub(super) fn recovered_peer_only_overlay_allows_trust_reconcile(
    state: &crate::machines::mob_machine::MobMachineState,
    member_edges: &std::collections::BTreeSet<crate::machines::mob_machine::WiringEdge>,
    identity: &crate::machines::mob_machine::AgentIdentity,
) -> bool {
    !recovered_endpoint_runtime_is_retiring(state, identity)
        && member_edges.iter().all(|edge| {
            (edge.a != *identity && edge.b != *identity)
                || recovered_member_edge_allows_trust_repair(state, edge)
        })
}

// ---------------------------------------------------------------------------
// MobBuilder
// ---------------------------------------------------------------------------

/// Host binding hook called once during create or cold resume, before members
/// can execute. The read-only handle exposes no actor commands. Use the hook
/// to bind host services; an error aborts startup.
///
/// A later bootstrap failure is not proof that the mob never ran: keep a
/// binding unless that mob's non-activation is positively proven (a restore
/// gate that held or tore it down before any actor existed, or a refusal
/// reported before its actor started). A resume error or a failed destroy
/// does not prove it. No hook runs unless one was explicitly installed with
/// [`MobBuilder::before_activation`].
#[cfg(not(target_arch = "wasm32"))]
pub type MobBeforeActivation = Arc<
    dyn Fn(
            super::MobReadHandle,
        )
            -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), MobError>> + Send>>
        + Send
        + Sync,
>;
/// Host binding hook called before member execution on create or cold resume.
#[cfg(target_arch = "wasm32")]
pub type MobBeforeActivation = Arc<
    dyn Fn(
            super::MobReadHandle,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), MobError>>>>
        + Send
        + Sync,
>;

/// The caller's custody of a destroy admitted before start (see
/// [`MobBuilder::admit_destroy_before_start`]). While it is held, the
/// resumed actor does not start its automatic destroy retry, so the caller's
/// own destroy is the only one in flight. Dropping it on any path (success,
/// error or cancellation) hands any remaining cleanup to that retry.
#[doc(hidden)]
pub struct StartAdmittedDestroyCustody {
    _release: tokio::sync::oneshot::Sender<()>,
}

/// The actor-side end of a [`StartAdmittedDestroyCustody`].
#[doc(hidden)]
pub struct StartAdmittedDestroyCustodyWatch {
    released: tokio::sync::oneshot::Receiver<()>,
}

/// A custody pair for [`MobBuilder::admit_destroy_before_start`].
#[doc(hidden)]
pub fn start_admitted_destroy_custody() -> (
    StartAdmittedDestroyCustody,
    StartAdmittedDestroyCustodyWatch,
) {
    let (release, released) = tokio::sync::oneshot::channel();
    (
        StartAdmittedDestroyCustody { _release: release },
        StartAdmittedDestroyCustodyWatch { released },
    )
}

/// Builder for creating or resuming a mob.
pub struct MobBuilder {
    mode: BuilderMode,
    before_activation: Option<MobBeforeActivation>,
    storage: MobStorage,
    session_service: Option<Arc<dyn MobSessionService>>,
    #[cfg(feature = "runtime-adapter")]
    runtime_adapter: RuntimeAdapterOption,
    #[cfg(feature = "runtime-adapter")]
    member_runtime_registration_hook: Option<Arc<dyn super::MemberRuntimeRegistrationHook>>,
    #[cfg(feature = "runtime-adapter")]
    durable_resume_gate: Option<Arc<dyn super::DurableResumeGate>>,
    workgraph_service: Option<meerkat::WorkGraphService>,
    allow_ephemeral_sessions: bool,
    notify_orchestrator_on_resume: bool,
    tool_bundles: BTreeMap<String, Arc<dyn AgentToolDispatcher>>,
    default_llm_client: Option<Arc<dyn LlmClient>>,
    tool_consequence_policy_registry: Option<Arc<meerkat_core::ToolConsequencePolicyRegistry>>,
    default_external_tools_provider: Option<crate::ExternalToolsProvider>,
    identity_local_external_tools_provider:
        Option<Arc<dyn super::IdentityLocalExternalToolsProvider>>,
    spawn_base_prompt_source: Option<Arc<dyn super::spec_compiler::SpawnBasePromptSource>>,
    spawn_member_customizer: Option<Arc<dyn super::SpawnMemberCustomizer>>,
    owner_bridge_session_create_authority: Option<OwnerBridgeSessionCreateAuthority>,
    /// Optional realtime session factory injected for mob-provisioned
    /// members that open a realtime channel (W2-E / issue #264).
    ///
    /// Today this field is a carrier: tests can set it via
    /// [`MobBuilder::with_realtime_session_factory`] and retrieve it from
    /// [`MobHandle::realtime_session_factory`] to wire into a
    /// `RealtimeWsHost` bound to the same runtime. Follow-up work lands a
    /// direct mob→host plumbing path so `RealtimeAttached` cells in the
    /// W1-C coverage matrix can be exercised end-to-end without per-test
    /// TCP orchestration.
    realtime_session_factory: Option<Arc<dyn meerkat_client::RealtimeSessionFactory>>,
    /// Host policy for the activation rows a durable fork child of this
    /// mob's members inherits ([`MobBuilder::with_fork_instruction_policy`]).
    fork_instruction_policy: meerkat_core::ForkInstructionPolicy,
    /// Controlling-side reverse-lane acceptor composition (ADJ-P4-2).
    /// `None` means mixed-host routes that need a local reverse lane fail
    /// closed instead of publishing the member's process-local endpoint.
    controlling_acceptor: Option<ControllingAcceptorConfig>,
    /// Phase 6b (ADJ-P6B-1/-16): the LOCAL-branch live gateway for the
    /// identity-addressed `member_live_*` verbs — the session-id-addressed
    /// entry to THE ONE extracted live pipeline
    /// (`meerkat_runtime::member_live::MemberLiveHost`). Production wiring:
    /// live-capable surfaces (rkat-rpc's live composition; `rkat mob host`
    /// for its own mobs) pass their `ServiceMemberLiveHost` through this
    /// knob. `None` (the default) = local members' live verbs typed-reject
    /// `LiveTransportUnavailable` — honest degradation, zero cost.
    member_live_host: Option<Arc<dyn meerkat_runtime::member_live::MemberLiveHost>>,
    /// Run-start holds restored members' registrations apply (#1500), by
    /// identity; see [`MobBuilder::hold_restored_member_run_starts`].
    restored_member_run_start_holds: BTreeMap<
        AgentIdentity,
        std::collections::BTreeSet<super::stop_report::HostRunStartHoldReason>,
    >,
    /// Admit the resumed mob's destroy before any restored work starts; see
    /// [`MobBuilder::admit_destroy_before_start`].
    start_destroy_admission: Option<(
        crate::control_policy::CommandAuthority,
        StartAdmittedDestroyCustodyWatch,
    )>,
    /// The verifier of the created mob's callback claim token; see
    /// [`MobBuilder::with_callback_claim_verifier`].
    callback_claim_verifier: Option<crate::MobClaimVerifier>,
    /// Who creates the mob; see [`MobBuilder::with_provenance`].
    provenance: Option<crate::MobProvenance>,
    /// How many members a resume restores at once; see
    /// [`MobBuilder::with_resume_restore_concurrency`].
    #[cfg(feature = "runtime-adapter")]
    resume_restore_concurrency: usize,
    /// The host's member-residency inputs, the same on both start paths; see
    /// [`MobBuilder::with_member_restore_policy`].
    member_residency: super::boot_plan::MemberResidencyConfig,
}

enum BuilderMode {
    Create(Arc<MobDefinition>),
    Resume {
        expected_definition: Option<crate::storage::MobDefinitionSnapshot>,
    },
}

#[derive(Clone)]
struct OwnerBridgeSessionCreateAuthority {
    bridge_session_id: SessionId,
    destroy_on_owner_archive: bool,
    implicit_delegation_mob: bool,
}

/// Reverse-lane registration material for one local session-backed member
/// (multi-host §10.4, ADJ-P4-2): the Ed25519 signing keypair + inbox sender
/// the controlling-side `HostAcceptor` demux needs to serve inbound
/// envelopes addressed to the member from a remote member host (acks are
/// signed by the ADDRESSED identity's keypair).
pub struct MemberAcceptorRegistration {
    pub pubkey: meerkat_comms::PubKey,
    pub keypair: Arc<meerkat_comms::Keypair>,
    pub inbox_sender: meerkat_comms::InboxSender,
}

/// Source of controlling-side acceptor registration material for local
/// members. The COMPOSING host implements this where it can reach the
/// concrete member comms runtime (the factory/session substrate); the mob
/// runtime itself only ever holds the trait-erased `CoreCommsRuntime`,
/// whose TYPED surface exposes no signing material — the default source
/// decodes the runtime's opaque
/// `host_acceptor_registration_payload()` instead. Returning `None` for a
/// session means that member's cross-host descriptor keeps its
/// machine-recorded canonical endpoint (in-process routing still works via
/// the process-global inproc registry; a real remote process fails closed
/// at the transport until material is supplied).
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait LocalMemberAcceptorMaterialSource: Send + Sync {
    async fn registration_for(&self, session_id: &SessionId) -> Option<MemberAcceptorRegistration>;
}

/// Default [`LocalMemberAcceptorMaterialSource`]: resolve the member
/// session's live comms runtime through the mob session service and decode
/// the concrete runtime's opaque acceptor-registration payload
/// ([`meerkat_comms::HostAcceptorRegistrationMaterial`]). A session without
/// a live runtime, or a runtime that exposes no payload, yields `None` —
/// fail closed, the reverse lane simply stays uncomposed for that member.
#[cfg(not(target_arch = "wasm32"))]
struct SessionServiceAcceptorMaterialSource {
    service: Arc<dyn MobSessionService>,
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl LocalMemberAcceptorMaterialSource for SessionServiceAcceptorMaterialSource {
    async fn registration_for(&self, session_id: &SessionId) -> Option<MemberAcceptorRegistration> {
        let runtime = self.service.comms_runtime(session_id).await?;
        let payload = runtime.host_acceptor_registration_payload()?;
        let material = payload
            .downcast::<meerkat_comms::HostAcceptorRegistrationMaterial>()
            .ok()?;
        Some(MemberAcceptorRegistration {
            pubkey: material.pubkey,
            keypair: Arc::clone(&material.keypair),
            inbox_sender: material.inbox_sender.clone(),
        })
    }
}

/// Process-scoped controlling-side reverse-lane acceptor. One instance is
/// shared by every mob runtime hosted in the process (D1); actors hold only a
/// registration capability and never create their own listeners.
#[cfg(not(target_arch = "wasm32"))]
struct SharedControllingAcceptor {
    listen_tcp: std::net::SocketAddr,
    advertise_address: Option<String>,
    bounds: meerkat_comms::HostAcceptorBounds,
    live: Arc<tokio::sync::Mutex<Option<SharedControllingAcceptorLive>>>,
}

#[cfg(not(target_arch = "wasm32"))]
struct SharedControllingAcceptorLive {
    registry: Arc<meerkat_comms::HostAcceptorIdentityRegistry>,
    owner: Arc<dyn std::any::Any + Send + Sync>,
    advertised_address: String,
    leases: BTreeMap<String, SharedControllingAcceptorRegistration>,
    _handle: meerkat_comms::HostAcceptorHandle,
}

#[cfg(not(target_arch = "wasm32"))]
struct SharedControllingAcceptorRegistration {
    logical_owner: String,
    token: Arc<()>,
}

/// Exact registration incarnation. Compare-remove prevents an old mob actor
/// from deleting the replacement inbox for the same durable signing key.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ControllingAcceptorRegistrationLease {
    pub(super) pubkey: meerkat_comms::PubKey,
    pub(super) advertised_address: String,
    key: String,
    pub(super) token: Arc<()>,
    inbox_sender: meerkat_comms::InboxSender,
}

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Debug for ControllingAcceptorRegistrationLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ControllingAcceptorRegistrationLease")
            .field("pubkey", &self.pubkey)
            .field("advertised_address", &self.advertised_address)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// Prepared exact replacement of one controlling-acceptor identity.
///
/// The owned `live` guard excludes lease-map mutation across the enclosing
/// supervisor transaction. The comms reservation keeps the old identity as
/// the sole resolvable TCP route until synchronous commit; dropping this value
/// leaves both registry and lease map untouched.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct PreparedControllingAcceptorReplacement {
    registry_reservation: Option<meerkat_comms::HostAcceptorIdentityReplacementReservation>,
    // Declared after the registry reservation so ordinary Drop clears the
    // reservation before releasing the live-map guard to another task.
    live: tokio::sync::OwnedMutexGuard<Option<SharedControllingAcceptorLive>>,
    current_key: String,
    current_token: Arc<()>,
    logical_owner: String,
    registration: Option<MemberAcceptorRegistration>,
    replacement_key: String,
    replacement_token: Arc<()>,
    advertised_address: String,
}

#[cfg(not(target_arch = "wasm32"))]
impl PreparedControllingAcceptorReplacement {
    pub(super) fn advertised_address(&self) -> &str {
        &self.advertised_address
    }

    /// Atomically fence the old registry route, install the new one, and then
    /// swap the exact lease-map generation while the shared live guard remains
    /// held. Reservation made every invariant fallible before this point.
    pub(super) fn commit(mut self) -> ControllingAcceptorRegistrationLease {
        let Some(registration) = self.registration.take() else {
            std::process::abort();
        };
        let Some(registry_reservation) = self.registry_reservation.take() else {
            std::process::abort();
        };
        let Some(live) = self.live.as_mut() else {
            std::process::abort();
        };
        let current_is_exact = live.leases.get(&self.current_key).is_some_and(|current| {
            current.logical_owner == self.logical_owner
                && Arc::ptr_eq(&current.token, &self.current_token)
        });
        if !current_is_exact
            || (self.replacement_key != self.current_key
                && live.leases.contains_key(&self.replacement_key))
        {
            std::process::abort();
        }

        registry_reservation.commit(registration.inbox_sender.clone());
        live.leases.remove(&self.current_key);
        live.leases.insert(
            self.replacement_key.clone(),
            SharedControllingAcceptorRegistration {
                logical_owner: self.logical_owner,
                token: Arc::clone(&self.replacement_token),
            },
        );
        ControllingAcceptorRegistrationLease {
            pubkey: registration.pubkey,
            advertised_address: self.advertised_address.clone(),
            key: self.replacement_key,
            token: self.replacement_token,
            inbox_sender: registration.inbox_sender,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SharedControllingAcceptor {
    fn new(
        listen_tcp: std::net::SocketAddr,
        advertise_address: Option<String>,
        bounds: meerkat_comms::HostAcceptorBounds,
    ) -> Self {
        Self {
            listen_tcp,
            advertise_address,
            bounds,
            live: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    async fn register(
        &self,
        logical_owner: String,
        registration: MemberAcceptorRegistration,
    ) -> Result<ControllingAcceptorRegistrationLease, MobError> {
        let mut live = self.live.lock().await;
        if live.is_none() {
            let registry = Arc::new(meerkat_comms::HostAcceptorIdentityRegistry::new());
            let owner: Arc<dyn std::any::Any + Send + Sync> = Arc::new(());
            registry
                .install_owner(Arc::clone(&owner))
                .map_err(|error| {
                    MobError::WiringError(format!(
                        "controlling acceptor owner install failed: {error}"
                    ))
                })?;
            let handle = meerkat_comms::spawn_host_acceptor(meerkat_comms::HostAcceptorConfig {
                listen_tcp: self.listen_tcp,
                advertise_address: self.advertise_address.clone(),
                registry: Arc::clone(&registry),
                pairing: None,
                bounds: self.bounds,
            })
            .await
            .map_err(|error| {
                MobError::WiringError(format!("controlling acceptor bind failed: {error}"))
            })?;
            let advertised_address = handle.advertised_address().to_string();
            *live = Some(SharedControllingAcceptorLive {
                registry,
                owner,
                advertised_address,
                leases: BTreeMap::new(),
                _handle: handle,
            });
        }
        let live = live
            .as_mut()
            .expect("controlling acceptor initialized above");
        let key = registration.pubkey.to_pubkey_string();
        let lease_inbox_sender = registration.inbox_sender.clone();
        if let Some(existing) = live.leases.get(&key)
            && existing.logical_owner != logical_owner
        {
            return Err(MobError::WiringError(format!(
                "controlling acceptor identity '{key}' is already owned by a different mob member"
            )));
        }
        match live.registry.register_identity(
            &live.owner,
            registration.pubkey,
            Arc::clone(&registration.keypair),
            registration.inbox_sender.clone(),
        ) {
            Ok(()) => {}
            Err(meerkat_comms::HostAcceptorError::IdentityAlreadyRegistered { .. }) => {
                // A durable session key can survive an actor replacement while
                // its inbox cannot. Refresh the stale projection under the
                // process acceptor capability; a lookup in the narrow
                // remove/register handoff may reject and be retried.
                live.registry
                    .remove_identity(&live.owner, &registration.pubkey)
                    .and_then(|_| {
                        live.registry.register_identity(
                            &live.owner,
                            registration.pubkey,
                            registration.keypair,
                            registration.inbox_sender,
                        )
                    })
                    .map_err(|error| {
                        MobError::WiringError(format!(
                            "controlling acceptor identity replacement failed: {error}"
                        ))
                    })?;
            }
            Err(error) => {
                return Err(MobError::WiringError(format!(
                    "controlling acceptor identity registration failed: {error}"
                )));
            }
        }
        let token = Arc::new(());
        live.leases.insert(
            key.clone(),
            SharedControllingAcceptorRegistration {
                logical_owner,
                token: Arc::clone(&token),
            },
        );
        Ok(ControllingAcceptorRegistrationLease {
            pubkey: registration.pubkey,
            advertised_address: live.advertised_address.clone(),
            key,
            token,
            inbox_sender: lease_inbox_sender,
        })
    }

    async fn prepare_replacement(
        self: &Arc<Self>,
        current: &ControllingAcceptorRegistrationLease,
        logical_owner: String,
        registration: MemberAcceptorRegistration,
    ) -> Result<PreparedControllingAcceptorReplacement, MobError> {
        let mut live_guard = Arc::clone(&self.live).lock_owned().await;
        let Some(live) = live_guard.as_mut() else {
            return Err(MobError::WiringError(
                "controlling acceptor is not running while preparing identity replacement"
                    .to_string(),
            ));
        };
        let current_is_exact = live.leases.get(&current.key).is_some_and(|installed| {
            installed.logical_owner == logical_owner
                && Arc::ptr_eq(&installed.token, &current.token)
        });
        if !current_is_exact {
            return Err(MobError::WiringError(
                "controlling acceptor replacement lost its exact current lease".to_string(),
            ));
        }
        let replacement_key = registration.pubkey.to_pubkey_string();
        if replacement_key != current.key && live.leases.contains_key(&replacement_key) {
            return Err(MobError::WiringError(format!(
                "controlling acceptor identity '{replacement_key}' is already registered"
            )));
        }
        let registry_reservation = live
            .registry
            .reserve_identity_replacement(
                Arc::clone(&live.owner),
                current.pubkey,
                &current.inbox_sender,
                registration.pubkey,
                Arc::clone(&registration.keypair),
            )
            .map_err(|error| {
                MobError::WiringError(format!(
                    "controlling acceptor identity replacement reservation failed: {error}"
                ))
            })?;
        let advertised_address = live.advertised_address.clone();
        Ok(PreparedControllingAcceptorReplacement {
            live: live_guard,
            registry_reservation: Some(registry_reservation),
            current_key: current.key.clone(),
            current_token: Arc::clone(&current.token),
            logical_owner,
            registration: Some(registration),
            replacement_key,
            replacement_token: Arc::new(()),
            advertised_address,
        })
    }

    async fn remove(&self, lease: &ControllingAcceptorRegistrationLease) -> Result<(), MobError> {
        let mut live = self.live.lock().await;
        let Some(live) = live.as_mut() else {
            return Ok(());
        };
        let Some(current) = live.leases.get(&lease.key) else {
            return Ok(());
        };
        if !Arc::ptr_eq(&current.token, &lease.token) {
            return Ok(());
        }
        live.registry
            .remove_identity(&live.owner, &lease.pubkey)
            .map_err(|error| {
                MobError::WiringError(format!(
                    "controlling acceptor identity removal failed: {error}"
                ))
            })?;
        live.leases.remove(&lease.key);
        Ok(())
    }
}

/// Controlling-side reverse-lane composition input (ADJ-P4-2): a shared
/// host-process listener plus the local session material source. Clone this
/// value into every [`MobBuilder`] in one process so all mobs use one ingress.
#[derive(Clone)]
pub struct ControllingAcceptorConfig {
    /// Registration material source for local members.
    pub material: Arc<dyn LocalMemberAcceptorMaterialSource>,
    #[cfg(not(target_arch = "wasm32"))]
    shared: Arc<SharedControllingAcceptor>,
}

impl ControllingAcceptorConfig {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(
        listen_tcp: std::net::SocketAddr,
        advertise_address: Option<String>,
        material: Arc<dyn LocalMemberAcceptorMaterialSource>,
    ) -> Self {
        Self {
            material,
            shared: Arc::new(SharedControllingAcceptor::new(
                listen_tcp,
                advertise_address,
                meerkat_comms::HostAcceptorBounds::default(),
            )),
        }
    }

    /// Build the ordinary process acceptor from the same session substrate
    /// that owns local mob member runtimes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn for_session_service(
        listen_tcp: std::net::SocketAddr,
        advertise_address: Option<String>,
        service: Arc<dyn MobSessionService>,
    ) -> Self {
        Self::new(
            listen_tcp,
            advertise_address,
            Arc::new(SessionServiceAcceptorMaterialSource { service }),
        )
    }

    /// Resolve the process host-ingress composition from effective config.
    /// The same `[mob_host]` listener facts serve both a dedicated member-host
    /// daemon and a controlling process. In the controlling process the one
    /// shared listener carries supervisor request callbacks immediately, then
    /// any local-member reverse lanes registered by cross-host wiring.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_mob_host_config(
        config: &meerkat_core::config::MobHostConfig,
        service: Arc<dyn MobSessionService>,
    ) -> Result<Option<Self>, String> {
        let Some(listen) = config.listen_tcp.as_deref() else {
            if config.advertise_tcp.is_some() {
                return Err(
                    "[mob_host].advertise_tcp requires [mob_host].listen_tcp for host-process ingress"
                        .to_string(),
                );
            }
            return Ok(None);
        };
        let listen_tcp = listen
            .parse::<std::net::SocketAddr>()
            .map_err(|error| format!("invalid [mob_host].listen_tcp '{listen}': {error}"))?;
        let mut bounds = meerkat_comms::HostAcceptorBounds::default();
        if let Some(max_connections) = config.max_connections {
            if max_connections == 0 {
                return Err("[mob_host].max_connections must be greater than zero".to_string());
            }
            bounds.max_connections = max_connections;
        }
        if let Some(read_deadline_ms) = config.read_deadline_ms {
            if read_deadline_ms == 0 {
                return Err("[mob_host].read_deadline_ms must be greater than zero".to_string());
            }
            bounds.read_deadline = std::time::Duration::from_millis(read_deadline_ms);
        }
        if let Some(pairing_rate) = config.pairing_rate {
            if pairing_rate == 0 {
                return Err("[mob_host].pairing_rate must be greater than zero".to_string());
            }
            bounds.pairing_rate = meerkat_comms::PairingRateLimit {
                max_attempts: pairing_rate,
                window: std::time::Duration::from_mins(1),
            };
        }
        Ok(Some(Self {
            material: Arc::new(SessionServiceAcceptorMaterialSource { service }),
            shared: Arc::new(SharedControllingAcceptor::new(
                listen_tcp,
                config.advertise_tcp.clone(),
                bounds,
            )),
        }))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn register(
        &self,
        logical_owner: String,
        registration: MemberAcceptorRegistration,
    ) -> Result<ControllingAcceptorRegistrationLease, MobError> {
        self.shared.register(logical_owner, registration).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn remove(
        &self,
        lease: &ControllingAcceptorRegistrationLease,
    ) -> Result<(), MobError> {
        self.shared.remove(lease).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn prepare_replacement(
        &self,
        current: &ControllingAcceptorRegistrationLease,
        logical_owner: String,
        registration: MemberAcceptorRegistration,
    ) -> Result<PreparedControllingAcceptorReplacement, MobError> {
        self.shared
            .prepare_replacement(current, logical_owner, registration)
            .await
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) async fn registration_count_for_test(&self) -> usize {
        self.shared
            .live
            .lock()
            .await
            .as_ref()
            .map_or(0, |live| live.leases.len())
    }
}

fn seed_mob_authority() -> crate::machines::mob_machine::MobMachineAuthority {
    crate::machines::mob_machine::MobMachineAuthority::new()
}

fn apply_seeded_mob_input_transition(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    input: crate::machines::mob_machine::MobMachineInput,
    context: &'static str,
) -> Result<crate::machines::mob_machine::MobMachineTransition, MobError> {
    use crate::machines::mob_machine as mob_dsl;

    let input_debug = format!("{input:?}");
    let transition = mob_dsl::MobMachineMutator::apply(authority, input).map_err(|error| {
        MobError::Internal(format!(
            "MobMachine seeded authority ({context}) rejected {input_debug}: {error}"
        ))
    })?;
    Ok(transition)
}

fn apply_seeded_mob_input(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    input: crate::machines::mob_machine::MobMachineInput,
    context: &'static str,
) -> Result<(), MobError> {
    let _ = apply_seeded_mob_input_transition(authority, input, context)?;
    Ok(())
}

/// Record a fork-derived member's fork lineage root for operator
/// instructions again, from the spawn row that stores it
/// (`RecordMemberInstructionLineage`), right after the replay seated the
/// row's member.
///
/// A refusal never fails the resume. MobMachine refuses the record for a
/// member whose session already recorded a snapshot under this seat, which
/// a replay can meet where the live mob could not: a second row of one
/// incarnation whose seat replays through an arm that keeps what the first
/// row's seat recorded. When MobMachine already holds this root for the
/// member (an earlier row of the same seat recorded it) nothing is lost. A
/// refused record that leaves the member without its root is logged: the
/// member is then not under the records written for that root and its
/// forks until it is seated as a fork again. (The live seat's own record is
/// different: a refusal there stops the actor.)
fn recover_member_instruction_lineage(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &AgentIdentity,
    root: &AgentIdentity,
    context: &'static str,
) {
    use crate::machines::mob_machine as mob_dsl;

    let member = mob_dsl::AgentIdentity::from_domain(agent_identity);
    let root_identity = mob_dsl::AgentIdentity::from_domain(root);
    let Err(error) = apply_seeded_mob_input(
        authority,
        mob_dsl::MobMachineInput::RecordMemberInstructionLineage {
            agent_identity: member.clone(),
            root_identity: root_identity.clone(),
        },
        context,
    ) else {
        return;
    };
    if authority.state().member_instruction_lineage.get(&member) == Some(&root_identity) {
        tracing::debug!(
            agent_identity = %agent_identity,
            root = %root,
            context,
            "a spawn row's operator instruction lineage root was already recorded for its member"
        );
    } else {
        tracing::warn!(
            agent_identity = %agent_identity,
            root = %root,
            context,
            %error,
            "the replay could not record a member's operator instruction lineage root again; the member is not under the records written for that root and its forks until it is seated as a fork again"
        );
    }
}

fn bind_owner_bridge_session_authority_for_create(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    binding: &OwnerBridgeSessionCreateAuthority,
    context: &'static str,
) -> Result<Option<MobEventKind>, MobError> {
    use crate::machines::mob_machine as mob_dsl;

    let transition = apply_seeded_mob_input_transition(
        authority,
        mob_dsl::MobMachineInput::BindOwnerBridgeSession {
            bridge_session_id: mob_dsl::SessionId::from_domain(&binding.bridge_session_id),
            destroy_on_owner_archive: binding.destroy_on_owner_archive,
            implicit_delegation_mob: binding.implicit_delegation_mob,
        },
        context,
    )?;
    let mut generated = None;
    for effect in transition.effects() {
        if let mob_dsl::MobMachineEffect::OwnerBridgeSessionBound {
            bridge_session_id,
            destroy_on_owner_archive,
            implicit_delegation_mob,
        } = effect
        {
            if generated.is_some() {
                return Err(MobError::Internal(format!(
                    "MobMachine seeded authority ({context}) emitted multiple owner bridge-session bindings"
                )));
            }
            let bridge_session_id =
                SessionId::parse(&bridge_session_id.0).map_err(|error| {
                    MobError::Internal(format!(
                        "MobMachine seeded authority ({context}) emitted invalid owner bridge session id: {error}"
                    ))
                })?;
            generated = Some(MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id,
                destroy_on_owner_archive: *destroy_on_owner_archive,
                implicit_delegation_mob: *implicit_delegation_mob,
            });
        }
    }
    if generated.is_none() {
        return Err(MobError::Internal(format!(
            "MobMachine seeded authority ({context}) emitted no owner bridge-session binding"
        )));
    }
    Ok(generated)
}

pub(super) fn register_seeded_member_peer(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &crate::ids::AgentIdentity,
    agent_runtime_id: &crate::ids::AgentRuntimeId,
    generation: crate::ids::Generation,
    fence_token: crate::ids::FenceToken,
    peer_descriptor: &meerkat_core::comms::TrustedPeerDescriptor,
    context: &'static str,
) -> Result<(), MobError> {
    let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(agent_identity);
    let candidate = crate::machines::mob_machine::MemberPeerEndpoint::from(peer_descriptor);
    if let Some(existing) = authority.state().member_peer_endpoints.get(&dsl_identity) {
        if existing != &candidate {
            return Err(MobError::WiringError(format!(
                "{context}: live endpoint for '{agent_identity}' disagrees with its durable generation binding"
            )));
        }
    }
    // Always enter generated authority, even for an idempotent endpoint. The
    // exact runtime/generation/fence tuple must still be admitted; matching an
    // identity-keyed descriptor alone cannot validate incarnation authority.
    apply_seeded_mob_input(
        authority,
        crate::machines::mob_machine::MobMachineInput::RegisterMemberPeer {
            agent_identity: dsl_identity,
            agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                agent_runtime_id,
            ),
            generation: crate::machines::mob_machine::Generation::from_domain(generation),
            fence_token: crate::machines::mob_machine::FenceToken::from_domain(fence_token),
            peer_endpoint: candidate,
        },
        context,
    )
}

/// The member, other than `agent_identity`, whose current or prior endpoint
/// in `state` carries the peer id of `endpoint`. MobMachine admits a peer id
/// for one identity (`peer_id_available_for_identity`), so while that member
/// holds it, it refuses this endpoint for `agent_identity`.
pub(super) fn member_endpoint_key_holder(
    state: &crate::machines::mob_machine::MobMachineState,
    agent_identity: &crate::machines::mob_machine::AgentIdentity,
    endpoint: &crate::machines::mob_machine::MemberPeerEndpoint,
) -> Option<AgentIdentity> {
    let current = state
        .member_peer_endpoints
        .iter()
        .find(|(other, held)| *other != agent_identity && held.peer_id == endpoint.peer_id)
        .map(|(other, _)| other);
    let prior = || {
        state
            .member_prior_peer_endpoints
            .iter()
            .find(|(other, held)| {
                *other != agent_identity && held.iter().any(|held| held.peer_id == endpoint.peer_id)
            })
            .map(|(other, _)| other)
    };
    current
        .or_else(prior)
        .map(|other| AgentIdentity::from(other.0.as_str()))
}

/// The refusal of a member whose comms endpoint carries the transport key
/// another member of the mob holds, as its caller reads it. It names the
/// refused member alone: the caller may not be allowed to see the key's
/// holder, which is named in the log ([`warn_member_endpoint_key_held`]).
pub(super) fn member_endpoint_key_held_refusal(
    mob_id: &MobId,
    agent_identity: &AgentIdentity,
) -> String {
    format!(
        "member '{agent_identity}' cannot join mob '{mob_id}': another member of its mob already holds its comms key, and a mob admits a comms key for one member"
    )
}

/// The restore failure of a member whose recorded or live endpoint carries
/// the transport key another member of the mob holds: what it is and the way
/// out, as a caller or a sender to the member reads it. It names the broken
/// member alone, as [`member_endpoint_key_held_refusal`] does.
pub(super) fn member_endpoint_key_held_reason(agent_identity: &AgentIdentity) -> String {
    format!(
        "member '{agent_identity}' cannot run: another member of its mob already holds its comms key, so it holds no endpoint; retire '{agent_identity}' to remove it"
    )
}

/// Name the holder of a transport key in the log, where the refusal and the
/// restore failure name only the member they refuse.
pub(super) fn warn_member_endpoint_key_held(
    mob_id: &MobId,
    agent_identity: &AgentIdentity,
    holder: &AgentIdentity,
    peer_id: &str,
    outcome: &'static str,
) {
    tracing::warn!(
        mob_id = %mob_id,
        agent_identity = %agent_identity,
        holder = %holder,
        peer_id,
        outcome,
        "a member's comms endpoint carries the transport key another member holds"
    );
}

/// A member whose `MemberSpawned` row carries an endpoint MobMachine refused
/// at the replay because another member holds its transport key: the replay
/// recorded the member a restore failure instead of failing.
pub(super) struct ReplayedEndpointKeyHeld {
    pub(super) agent_identity: AgentIdentity,
    pub(super) agent_runtime_id: AgentRuntimeId,
    pub(super) holder: AgentIdentity,
    pub(super) peer_id: String,
    pub(super) reason: String,
}

/// Typed reason for a restored member whose comms endpoint cannot be
/// published. Both resume paths (cold boot and explicit Resume) record it the
/// same way, so a host reads one reason naming the defect and the repair.
pub(super) fn member_endpoint_broken_reason(
    agent_identity: &AgentIdentity,
    detail: &str,
) -> String {
    format!(
        "restored member '{agent_identity}' cannot publish its comms endpoint: {detail}; respawn the member to mint a new endpoint"
    )
}

/// Detail for a live endpoint that disagrees with the member's durable
/// generation endpoint (a lost identity store, a changed advertise address).
pub(super) fn member_endpoint_mismatch_detail(
    live: &crate::machines::mob_machine::MemberPeerEndpoint,
    durable: &crate::machines::mob_machine::MemberPeerEndpoint,
) -> String {
    format!(
        "live endpoint (peer '{}' at '{}') disagrees with its durable generation endpoint (peer '{}' at '{}')",
        live.peer_id.0, live.address.0, durable.peer_id.0, durable.address.0
    )
}

/// Why an observed member endpoint cannot be published against the member's
/// durable generation endpoint, or `None` when they agree. A missing durable
/// endpoint is itself a defect (`missing` names it): nothing durable vouches
/// for the observed endpoint.
pub(super) fn member_endpoint_defect(
    durable: Option<&crate::machines::mob_machine::MemberPeerEndpoint>,
    observed: &crate::machines::mob_machine::MemberPeerEndpoint,
    missing: &str,
) -> Option<String> {
    match durable {
        Some(durable) if durable == observed => None,
        Some(durable) => Some(member_endpoint_mismatch_detail(observed, durable)),
        None => Some(missing.to_string()),
    }
}

/// The first registration of a member's endpoint at a start: a member that
/// owes its endpoint (a seat on network comms whose first wake did not record
/// it) registers the live one here. It is journaled, as a wake journals it,
/// so every later start restores it from the journal, whatever wiring the
/// member has by then. A journal refusal falls back to the spawned
/// incarnation's endpoint recovery, which also admits a wired member. The
/// error names why neither took the endpoint: the caller breaks this member
/// alone.
async fn record_first_seeded_member_endpoint(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    roster: &mut Roster,
    tool_handle: &MobHandle,
    mob_id: &MobId,
    entry: &RosterEntry,
    spec: &TrustedPeerDescriptor,
) -> Result<(), String> {
    let journaled = match entry.member_ref.bridge_session_id() {
        Some(bridge_session_id) => append_recovered_session_binding(
            authority,
            &tool_handle.events,
            mob_id,
            entry,
            bridge_session_id,
            Some(spec.clone()),
            "resume_record_first_member_peer_endpoint",
        )
        .await
        .map_err(|error| error.to_string()),
        None => Err("the member is not session-backed".to_string()),
    };
    let journal_error = match journaled {
        Ok(event) => {
            roster.apply(&event);
            tool_handle.roster.write().await.apply_event(&event);
            return Ok(());
        }
        Err(error) => error,
    };
    apply_seeded_mob_signal(
        authority,
        crate::machines::mob_machine::MobMachineSignal::RecoverSpawnedMemberPeerEndpoint {
            agent_identity: crate::machines::mob_machine::AgentIdentity::from_domain(
                &entry.agent_identity,
            ),
            agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                &entry.agent_runtime_id,
            ),
            fence_token: crate::machines::mob_machine::FenceToken::from_domain(entry.fence_token),
            generation: crate::machines::mob_machine::Generation::from_domain(entry.generation),
            peer_endpoint: crate::machines::mob_machine::MemberPeerEndpoint::from(spec),
        },
        "resume_register_spawned_member_peer_endpoint",
    )
    .map_err(|spawned_error| {
        format!(
            "its first endpoint could not be recorded ({journal_error}) nor registered on its spawned incarnation ({spawned_error})"
        )
    })
}

/// The restore failure of a member whose live endpoint MobMachine refused to
/// register at a start. An endpoint whose transport key another member
/// holds is answered with the reason of that case (retire the member; a
/// respawn would load the same key) and the holder is named in the log;
/// every other refusal is the endpoint-broken reason with `detail`.
fn seeded_member_endpoint_refused_reason(
    state: &crate::machines::mob_machine::MobMachineState,
    mob_id: &MobId,
    entry: &RosterEntry,
    refused: &TrustedPeerDescriptor,
    detail: &str,
) -> String {
    seeded_member_endpoint_key_held_reason(state, mob_id, &entry.agent_identity, refused)
        .unwrap_or_else(|| member_endpoint_broken_reason(&entry.agent_identity, detail))
}

/// The restore failure of `agent_identity` when another member holds the
/// transport key of `refused`, the endpoint MobMachine refused to register
/// for it at a start, with that holder named in the log; `None` when no
/// other member holds the key. A start breaks such a member alone; without
/// a holder the refusal is not this case, and the caller keeps its own
/// answer.
fn seeded_member_endpoint_key_held_reason(
    state: &crate::machines::mob_machine::MobMachineState,
    mob_id: &MobId,
    agent_identity: &AgentIdentity,
    refused: &TrustedPeerDescriptor,
) -> Option<String> {
    let endpoint = crate::machines::mob_machine::MemberPeerEndpoint::from(refused);
    let holder = member_endpoint_key_holder(
        state,
        &crate::machines::mob_machine::AgentIdentity::from_domain(agent_identity),
        &endpoint,
    )?;
    warn_member_endpoint_key_held(
        mob_id,
        agent_identity,
        &holder,
        &endpoint.peer_id.0,
        "its live endpoint is not registered; the member is listed broken until it is retired",
    );
    Some(member_endpoint_key_held_reason(agent_identity))
}

/// Cold-boot twin of explicit Resume's per-member endpoint isolation: record
/// only this member Broken (typed MobMachine restore failure plus the handle
/// diagnostic) with `reason`, clear its projection, and let the rest of the
/// mob boot.
async fn record_seeded_member_endpoint_broken(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    roster: &mut Roster,
    restore_diagnostics: &RwLock<HashMap<AgentIdentity, super::handle::RestoreFailureDiagnostic>>,
    entry: &RosterEntry,
    reason: String,
) -> Result<(), MobError> {
    apply_seeded_mob_signal(
        authority,
        crate::machines::mob_machine::MobMachineSignal::RecoverMemberRestoreFailure {
            agent_identity: crate::machines::mob_machine::AgentIdentity::from_domain(
                &entry.agent_identity,
            ),
            reason: reason.clone(),
        },
        "resume_seeded_member_endpoint_broken",
    )?;
    let _ = roster.set_comms_identity(&entry.agent_identity, None, None);
    tracing::error!(
        agent_identity = %entry.agent_identity,
        reason = %reason,
        "restored member endpoint is unusable; marked member broken"
    );
    restore_diagnostics.write().await.insert(
        entry.agent_identity.clone(),
        super::handle::RestoreFailureDiagnostic {
            bridge_session_id: entry.member_ref.bridge_session_id().cloned(),
            reason,
            hold: None,
            cause_data: None,
            registration_refusal: None,
        },
    );
    Ok(())
}

/// Each identity's latest incarnation in a journal: its generation and the
/// continuity intent it was spawned with.
pub(super) type RecordedContinuity =
    HashMap<AgentIdentity, (crate::ids::Generation, super::handle::SpawnContinuityIntent)>;

/// The continuity intent each identity's latest incarnation in `events` was
/// spawned with, with that incarnation's generation: its own spawn, carried
/// across a `MemberReset`, which keeps the incarnation under a new
/// generation. The roster is projected from the same journal, so every entry
/// of the current epoch finds its own incarnation's spawn here.
pub(super) fn recorded_continuity_intents(events: &[crate::event::MobEvent]) -> RecordedContinuity {
    let mut recorded: RecordedContinuity = HashMap::new();
    for event in events {
        match &event.kind {
            MobEventKind::MemberSpawned(spawned) => {
                recorded.insert(
                    spawned.agent_identity.clone(),
                    (spawned.generation, spawned.continuity_intent.clone()),
                );
            }
            MobEventKind::MemberReset {
                agent_identity,
                previous_generation,
                new_generation,
                ..
            } => {
                if let Some((generation, _)) = recorded.get_mut(agent_identity)
                    && *generation == *previous_generation
                {
                    *generation = *new_generation;
                }
            }
            _ => {}
        }
    }
    recorded
}

/// The continuity intent `entry`'s incarnation was spawned with (its own
/// spawn, carried across `MemberReset`): what its restore, explicit resume or
/// warm revival provisions it as. A rebuild refuses an entry whose own spawn
/// is missing from `recorded` (the roster's projection from the same journal
/// rules that out) instead of rebuilding a possibly durable worker without
/// its resume gate; the refusal is traced as the broken invariant it is.
pub(super) fn entry_continuity_intent(
    recorded: &RecordedContinuity,
    entry: &RosterEntry,
) -> Result<super::handle::SpawnContinuityIntent, String> {
    recorded
        .get(&entry.agent_identity)
        .filter(|(generation, _)| *generation == entry.generation)
        .map(|(_, intent)| intent.clone())
        .ok_or_else(|| {
            tracing::error!(
                agent_identity = %entry.agent_identity,
                generation = %entry.generation,
                "a restored member's own spawn is missing from its journal epoch"
            );
            format!(
                "the journal holds no spawn of member '{}' at generation {}, so its continuity intent is unknown",
                entry.agent_identity, entry.generation
            )
        })
}

fn recovered_session_bindings_without_endpoint(
    events: &[crate::event::MobEvent],
) -> HashMap<AgentIdentity, (AgentRuntimeId, SessionId)> {
    let mut recovered = HashMap::new();
    for event in events {
        match &event.kind {
            MobEventKind::MemberSpawned(member_spawned) => {
                recovered.remove(&member_spawned.agent_identity);
            }
            // The adoption of a legacy member as an identity entry carries
            // the member's binding unchanged: it moves no binding.
            MobEventKind::MemberSessionBindingRecovered(binding)
                if binding.identity_entry().is_some() => {}
            MobEventKind::MemberSessionBindingRecovered(binding) => {
                if let Some(bridge_session_id) = binding.bridge_session_id() {
                    if binding.member_peer_endpoint().is_none() {
                        recovered.insert(
                            binding.agent_identity.clone(),
                            (binding.agent_runtime_id.clone(), bridge_session_id.clone()),
                        );
                    } else {
                        recovered.remove(&binding.agent_identity);
                    }
                }
            }
            MobEventKind::MemberReset { agent_identity, .. }
            | MobEventKind::MemberRetired { agent_identity, .. } => {
                recovered.remove(agent_identity);
            }
            _ => {}
        }
    }
    recovered
}

pub(super) async fn append_recovered_session_binding(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &Arc<dyn MobEventStore>,
    mob_id: &MobId,
    entry: &RosterEntry,
    bridge_session_id: &SessionId,
    member_peer_endpoint: Option<TrustedPeerDescriptor>,
    context: &'static str,
) -> Result<crate::event::MobEvent, MobError> {
    let dsl_identity =
        crate::machines::mob_machine::AgentIdentity::from_domain(&entry.agent_identity);
    let dsl_runtime_id =
        crate::machines::mob_machine::AgentRuntimeId::from_domain(&entry.agent_runtime_id);
    let dsl_session_id = crate::machines::mob_machine::SessionId::from_domain(bridge_session_id);
    if authority.state().identity_to_runtime.get(&dsl_identity) != Some(&dsl_runtime_id) {
        return Err(MobError::WiringError(format!(
            "{context}: recovered binding for '{}' does not match the current runtime incarnation",
            entry.agent_identity
        )));
    }

    // One write-ahead transaction: stage BOTH the replacement session binding
    // and its optional exact endpoint on a detached authority. Endpoint drift
    // or event-store failure must leave the actor's live machine projection on
    // the old binding. The durable public event is the replay authority, so
    // publish the staged machine only after append succeeds.
    let mut prepared = authority.prepare_authority();
    let replacing = prepared
        .state()
        .member_session_bindings
        .get(&dsl_identity)
        .cloned();
    prepared
        .apply_signal(
            crate::machines::mob_machine::MobMachineSignal::RecoverMemberSessionBinding {
                agent_identity: dsl_identity.clone(),
                agent_runtime_id: dsl_runtime_id.clone(),
                bridge_session_id: dsl_session_id.clone(),
                replacing,
            },
        )
        .map_err(|error| {
            MobError::Internal(format!(
                "MobMachine prepared authority ({context}) rejected recovered binding for '{}': {error}",
                entry.agent_identity
            ))
        })?;
    if let Some(endpoint) = member_peer_endpoint.as_ref() {
        prepared
            .apply_signal(
                crate::machines::mob_machine::MobMachineSignal::RecoverMemberPeerEndpoint {
                agent_identity: dsl_identity,
                agent_runtime_id: dsl_runtime_id,
                bridge_session_id: dsl_session_id,
                peer_endpoint: crate::machines::mob_machine::MemberPeerEndpoint::from(endpoint),
                },
            )
            .map_err(|error| {
                MobError::Internal(format!(
                    "MobMachine prepared authority ({context}) rejected recovered endpoint for '{}': {error}",
                    entry.agent_identity
                ))
            })?;
    }

    let event = events
        .append(crate::event::NewMobEvent {
            mob_id: mob_id.clone(),
            timestamp: None,
            kind: MobEventKind::MemberSessionBindingRecovered(
                crate::event::MemberSessionBindingRecoveredEvent::new(
                    entry.agent_identity.clone(),
                    entry.agent_runtime_id.clone(),
                    bridge_session_id.clone(),
                )
                .with_member_peer_endpoint(member_peer_endpoint),
            ),
        })
        .await?;
    authority
        .commit_prepared_authority(prepared)
        .map_err(|error| {
            MobError::Internal(format!(
                "{context}: recovered binding authority changed before commit for '{}': {error}",
                entry.agent_identity
            ))
        })?;
    Ok(event)
}

fn member_peer_rebind_endpoint_from_transition(
    transition: &crate::machines::mob_machine::MobMachineTransition,
    agent_identity: &crate::machines::mob_machine::AgentIdentity,
    context: &'static str,
) -> Result<crate::machines::mob_machine::MemberPeerEndpoint, MobError> {
    let mut authorized = None;
    for effect in transition.effects() {
        if let crate::machines::mob_machine::MobMachineEffect::MemberPeerRebindAuthorized {
            agent_identity: effect_identity,
            peer_endpoint,
            ..
        } = effect
        {
            if effect_identity != agent_identity {
                continue;
            }
            if authorized.replace(peer_endpoint.clone()).is_some() {
                return Err(MobError::WiringError(format!(
                    "{context} produced duplicate generated member peer rebind authority for '{}'",
                    agent_identity.0
                )));
            }
        }
    }
    authorized.ok_or_else(|| {
        MobError::WiringError(format!(
            "{context} produced no generated member peer rebind authority for '{}'",
            agent_identity.0
        ))
    })
}

pub(super) fn authorize_seeded_member_peer_rebind(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &crate::ids::AgentIdentity,
    context: &'static str,
) -> Result<TrustedPeerDescriptor, MobError> {
    let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(agent_identity);
    let expected_peer_endpoint = authority
        .state()
        .member_peer_endpoints
        .get(&dsl_identity)
        .cloned()
        .ok_or_else(|| {
            MobError::WiringError(format!(
                "{context}: peer-only rebind for '{agent_identity}' requires MobMachine member peer endpoint authority"
            ))
        })?;
    let transition = apply_seeded_mob_input_collect_transition(
        authority,
        crate::machines::mob_machine::MobMachineInput::AuthorizeMemberPeerRebind {
            agent_identity: dsl_identity.clone(),
            expected_peer_endpoint,
        },
        context,
    )?;
    let endpoint =
        member_peer_rebind_endpoint_from_transition(&transition, &dsl_identity, context)?;
    trusted_peer_descriptor_from_dsl_member_endpoint(&endpoint)
}

pub(super) fn apply_seeded_mob_input_collect_transition(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    input: crate::machines::mob_machine::MobMachineInput,
    context: &'static str,
) -> Result<crate::machines::mob_machine::MobMachineTransition, MobError> {
    use crate::machines::mob_machine as mob_dsl;

    let input_debug = format!("{input:?}");
    let transition = mob_dsl::MobMachineMutator::apply(authority, input).map_err(|error| {
        MobError::Internal(format!(
            "MobMachine seeded authority ({context}) rejected {input_debug}: {error}"
        ))
    })?;
    Ok(transition)
}

/// Map a typed wire bridge rejection cause onto the MobMachine observation
/// enum. The wire cause is `#[non_exhaustive]`; any future variant the mob does
/// not yet understand maps to `Internal`, which MobMachine classifies as
/// `FatalBubbleUp` — failing closed (no recovery) on an unrecognized cause.
fn seeded_mob_bridge_rejection_cause(
    cause: super::bridge_protocol::BridgeRejectionCause,
) -> crate::machines::mob_machine::MobBridgeRejectionCause {
    use super::bridge_protocol::BridgeRejectionCause as Wire;
    use crate::machines::mob_machine::MobBridgeRejectionCause as Mob;
    match cause {
        Wire::NotBound => Mob::NotBound,
        Wire::StaleSupervisor => Mob::StaleSupervisor,
        Wire::SenderMismatch => Mob::SenderMismatch,
        Wire::AlreadyBound => Mob::AlreadyBound,
        Wire::InvalidBootstrapToken => Mob::InvalidBootstrapToken,
        Wire::UnsupportedProtocolVersion => Mob::UnsupportedProtocolVersion,
        Wire::InvalidSupervisorSpec => Mob::InvalidSupervisorSpec,
        Wire::InvalidPeerSpec => Mob::InvalidPeerSpec,
        Wire::AddressMismatch => Mob::AddressMismatch,
        Wire::Unsupported => Mob::Unsupported,
        Wire::Internal => Mob::Internal,
        _ => Mob::Internal,
    }
}

/// Mirror MobMachine's bridge-rejection recovery verdict for a typed wire
/// rejection cause, using the resume builder's seeded `dsl_authority`.
///
/// The resume builder owns the MobMachine authority during reconciliation. When
/// `reconcile_peer_only_trust` returns a rejection observation, the builder —
/// not the provisioner — classifies the carried cause here. Returns `true` only
/// for `RebindRecover`; fails closed (returns an error) if the machine emits no
/// verdict.
pub(super) fn classify_seeded_bridge_rejection_recovery(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    cause: super::bridge_protocol::BridgeRejectionCause,
    context: &'static str,
) -> Result<bool, MobError> {
    use crate::machines::mob_machine as mob_dsl;

    let rejection_cause = seeded_mob_bridge_rejection_cause(cause);
    let transition = apply_seeded_mob_input_collect_transition(
        authority,
        mob_dsl::MobMachineInput::ClassifyBridgeRejectionRecovery { rejection_cause },
        context,
    )?;
    let (effect_cause, recovery) = transition
        .effects()
        .iter()
        .find_map(|effect| match effect {
            mob_dsl::MobMachineEffect::BridgeRejectionRecoveryClassified {
                rejection_cause,
                recovery,
            } => Some((*rejection_cause, *recovery)),
            _ => None,
        })
        .ok_or_else(|| {
            MobError::Internal(
                "MobMachine accepted bridge rejection cause but emitted no recovery verdict".into(),
            )
        })?;
    if effect_cause != rejection_cause {
        return Err(MobError::Internal(format!(
            "MobMachine bridge-rejection recovery drift: input={rejection_cause:?}, effect={effect_cause:?}"
        )));
    }
    Ok(matches!(
        recovery,
        mob_dsl::MobBridgeRejectionRecovery::RebindRecover
    ))
}

fn seeded_mob_topology_freshness_authority<P>(
    authority: &crate::machines::mob_machine::MobMachineAuthority,
    topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
) -> P
where
    P: SeededMobTopologyFreshness,
{
    topology_epoch.store(
        authority.state().topology_epoch,
        std::sync::atomic::Ordering::Release,
    );
    P::from_live_seeded_topology_epoch(
        Arc::clone(topology_epoch),
        authority.generated_authority_owner_token(),
    )
}

trait SeededMobTopologyFreshness {
    fn from_live_seeded_topology_epoch(
        topology_epoch: Arc<std::sync::atomic::AtomicU64>,
        source_owner_token: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self;
}

impl SeededMobTopologyFreshness
    for crate::generated::protocol_mob_member_trust_wiring::MobTopologyFreshnessAuthority
{
    fn from_live_seeded_topology_epoch(
        topology_epoch: Arc<std::sync::atomic::AtomicU64>,
        source_owner_token: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self::from_live_topology_epoch(topology_epoch, source_owner_token)
    }
}

impl SeededMobTopologyFreshness
    for crate::generated::protocol_mob_member_trust_unwiring::MobTopologyFreshnessAuthority
{
    fn from_live_seeded_topology_epoch(
        topology_epoch: Arc<std::sync::atomic::AtomicU64>,
        source_owner_token: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self::from_live_topology_epoch(topology_epoch, source_owner_token)
    }
}

impl SeededMobTopologyFreshness
    for crate::generated::protocol_mob_member_peer_overlay::MobTopologyFreshnessAuthority
{
    fn from_live_seeded_topology_epoch(
        topology_epoch: Arc<std::sync::atomic::AtomicU64>,
        source_owner_token: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self::from_live_topology_epoch(topology_epoch, source_owner_token)
    }
}

impl SeededMobTopologyFreshness
    for crate::generated::protocol_mob_external_peer_trust_repair::MobTopologyFreshnessAuthority
{
    fn from_live_seeded_topology_epoch(
        topology_epoch: Arc<std::sync::atomic::AtomicU64>,
        source_owner_token: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self::from_live_topology_epoch(topology_epoch, source_owner_token)
    }
}

pub(super) fn apply_seeded_mob_signal(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    signal: crate::machines::mob_machine::MobMachineSignal,
    context: &'static str,
) -> Result<(), MobError> {
    let _ = apply_seeded_mob_signal_transition(authority, signal, context)?;
    Ok(())
}

fn apply_seeded_mob_signal_transition(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    signal: crate::machines::mob_machine::MobMachineSignal,
    context: &'static str,
) -> Result<crate::machines::mob_machine::MobMachineTransition, MobError> {
    let signal_debug = format!("{signal:?}");
    let transition = authority.apply_signal(signal).map_err(|error| {
        MobError::Internal(format!(
            "MobMachine seeded authority ({context}) rejected {signal_debug}: {error}"
        ))
    })?;
    Ok(transition)
}

fn seeded_effects_include_wiring_graph_change(
    effects: &[crate::machines::mob_machine::MobMachineEffect],
) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect,
            crate::machines::mob_machine::MobMachineEffect::WiringGraphChanged { .. }
        )
    })
}

pub(super) fn resume_member_repair_authority_from_transition(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
    transition: &crate::machines::mob_machine::MobMachineTransition,
    edge: &crate::machines::mob_machine::WiringEdge,
    peer_id: &str,
    context: &'static str,
) -> Result<CommsTrustMutationAuthority, MobError> {
    let effects = transition.effects();
    let graph_changed = seeded_effects_include_wiring_graph_change(effects);
    let repair_requested = effects.iter().any(|effect| {
        matches!(
            effect,
            crate::machines::mob_machine::MobMachineEffect::WiringTrustRepairRequested {
                edge: effect_edge
            } if *effect_edge == *edge
        )
    });
    if !repair_requested || graph_changed {
        return Err(MobError::WiringError(format!(
            "{context} produced no generated member trust repair authority for peer '{peer_id}'"
        )));
    }

    let handoff_transition = apply_seeded_mob_input_collect_transition(
        authority,
        crate::machines::mob_machine::MobMachineInput::AuthorizeMemberTrustWiring {
            edge: edge.clone(),
            a_identity: edge.a.clone(),
            b_identity: edge.b.clone(),
        },
        context,
    )?;
    crate::generated::protocol_mob_member_trust_wiring::extract_obligations_with_freshness(
        &handoff_transition,
        seeded_mob_topology_freshness_authority(authority, topology_epoch),
    )
    .into_iter()
    .find_map(|obligation| {
        if obligation.edge() != edge
            || (obligation.a_peer_id().0 != peer_id && obligation.b_peer_id().0 != peer_id)
        {
            return None;
        }
        let identity = if obligation.a_peer_id().0 == peer_id {
            edge.a.0.as_str()
        } else {
            edge.b.0.as_str()
        };
        crate::generated::protocol_mob_member_trust_wiring::repair_authority_for_identity_with_live_authority(
            &obligation,
            identity,
            peer_id,
            authority,
        )
        .ok()
    })
    .ok_or_else(|| {
        MobError::WiringError(format!(
            "{context} produced no generated member trust handoff for peer '{peer_id}'"
        ))
    })
}

pub(super) fn resume_external_repair_authority_from_transition(
    authority: &crate::machines::mob_machine::MobMachineAuthority,
    topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
    transition: &crate::machines::mob_machine::MobMachineTransition,
    edge: &crate::machines::mob_machine::ExternalPeerEdge,
    peer_id: &str,
    context: &'static str,
) -> Result<CommsTrustMutationAuthority, MobError> {
    let effects = transition.effects();
    let graph_changed = seeded_effects_include_wiring_graph_change(effects);
    let repair_obligation =
        crate::generated::protocol_mob_external_peer_trust_repair::extract_obligations_with_freshness(
            transition,
            seeded_mob_topology_freshness_authority(authority, topology_epoch),
        )
        .into_iter()
        .find(|obligation| obligation.edge() == edge);
    if let Some(obligation) = repair_obligation
        && !graph_changed
    {
        return crate::generated::protocol_mob_external_peer_trust_repair::repair_authority_for_peer(
            &obligation,
            peer_id,
        )
        .map_err(MobError::WiringError);
    }
    Err(MobError::WiringError(format!(
        "{context} produced no generated external trust repair authority"
    )))
}

fn unexpected_resume_trust_mutation_result(
    operation: &'static str,
    result: CommsTrustMutationResult,
) -> SendError {
    SendError::Internal(format!(
        "{operation} returned unexpected trust mutation result: {result:?}"
    ))
}

pub(super) async fn preflight_resume_trust_mutations(
    mutations: &[ResumeTrustMutation],
    mob_owner_token: &Arc<dyn std::any::Any + Send + Sync>,
) -> Result<(), SendError> {
    for (index, mutation) in mutations.iter().enumerate() {
        if mutation.authority.is_mob_machine_source() {
            mutation
                .comms
                .validate_recovered_generated_mob_trust_owner(Arc::clone(mob_owner_token))
                .await?;
        }
        match &mutation.operation {
            ResumeTrustMutationOperation::Add(peer) => {
                for prior in &mutations[..index] {
                    let ResumeTrustMutationOperation::Add(prior_peer) = &prior.operation else {
                        continue;
                    };
                    if Arc::ptr_eq(&mutation.comms, &prior.comms)
                        && prior_peer.peer_id == peer.peer_id
                        && prior_peer != peer
                    {
                        return Err(SendError::Validation(format!(
                            "resume trust repair carries conflicting descriptors for peer {} on the same runtime",
                            peer.peer_id
                        )));
                    }
                }
                mutation
                    .authority
                    .preflight_public_add(mutation.comms.peer_id(), peer)
                    .map_err(SendError::Validation)?;
                TrustedPeerDescriptor::validate_pubkey_for_peer_id(peer.peer_id, &peer.pubkey)
                    .map_err(SendError::Validation)?;
                if let Some(existing) = mutation
                    .comms
                    .peers()
                    .await
                    .into_iter()
                    .find(|existing| existing.peer_id == peer.peer_id)
                    && (existing.name != peer.name || existing.address != peer.address)
                {
                    return Err(SendError::Validation(format!(
                        "resume trust repair for peer {} conflicts with aggregate live descriptor name='{}' address='{}'",
                        peer.peer_id, existing.name, existing.address
                    )));
                }
                let owned_rows = mutation
                    .comms
                    .trusted_peer_projection_snapshot_for_source(
                        mutation.authority.trust_row_owner_kind(),
                    )
                    .await
                    .map_err(|error| SendError::Unsupported(error.to_string()))?;
                if let Some(existing) = owned_rows
                    .iter()
                    .find(|existing| existing.peer_id == peer.peer_id)
                    && existing != peer
                {
                    return Err(SendError::Validation(format!(
                        "resume trust repair for peer {} would rewrite existing generated {:?} trust material",
                        peer.peer_id,
                        mutation.authority.trust_row_owner_kind()
                    )));
                }
            }
            ResumeTrustMutationOperation::Remove(peer_id) => {
                let parsed_peer_id = PeerId::parse(peer_id)
                    .map_err(|error| SendError::Validation(error.to_string()))?;
                mutation
                    .authority
                    .preflight_public_remove(mutation.comms.peer_id(), parsed_peer_id)
                    .map_err(SendError::Validation)?;
            }
        }
    }
    Ok(())
}

pub(super) async fn bind_resume_trust_mutation_owners(
    mutations: &[ResumeTrustMutation],
    mob_owner_token: &Arc<dyn std::any::Any + Send + Sync>,
) -> Result<(), SendError> {
    for mutation in mutations {
        if mutation.authority.is_mob_machine_source() {
            mutation
                .comms
                .install_recovered_generated_mob_trust_owner(Arc::clone(mob_owner_token))
                .await?;
        }
    }
    Ok(())
}

pub(super) async fn apply_resume_trust_mutation(
    mutation: ResumeTrustMutation,
) -> Result<(), SendError> {
    match mutation.operation {
        ResumeTrustMutationOperation::Add(peer) => match mutation
            .comms
            .apply_trust_mutation(CommsTrustMutation::AddTrustedPeer {
                peer,
                authority: mutation.authority,
            })
            .await?
        {
            CommsTrustMutationResult::Added { .. } => Ok(()),
            result => Err(unexpected_resume_trust_mutation_result(
                "resume add trusted peer",
                result,
            )),
        },
        ResumeTrustMutationOperation::Remove(peer_id) => match mutation
            .comms
            .apply_trust_mutation(CommsTrustMutation::RemoveTrustedPeer {
                peer_id,
                authority: mutation.authority,
            })
            .await?
        {
            CommsTrustMutationResult::Removed { .. } => Ok(()),
            result => Err(unexpected_resume_trust_mutation_result(
                "resume remove trusted peer",
                result,
            )),
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resume_member_observed_cleanup_authority(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
    edge: &crate::machines::mob_machine::WiringEdge,
    local_identity: &crate::ids::AgentIdentity,
    local_peer_id: &PeerId,
    peer_identity: &crate::ids::AgentIdentity,
    peer_id: &PeerId,
    context: &'static str,
) -> Result<CommsTrustMutationAuthority, MobError> {
    let local_dsl = crate::machines::mob_machine::AgentIdentity::from_domain(local_identity);
    let peer_dsl = crate::machines::mob_machine::AgentIdentity::from_domain(peer_identity);
    let (a_peer_id, b_peer_id) = if edge.a == local_dsl && edge.b == peer_dsl {
        (
            crate::machines::mob_machine::PeerId::from(local_peer_id.to_string()),
            crate::machines::mob_machine::PeerId::from(peer_id.to_string()),
        )
    } else if edge.a == peer_dsl && edge.b == local_dsl {
        (
            crate::machines::mob_machine::PeerId::from(peer_id.to_string()),
            crate::machines::mob_machine::PeerId::from(local_peer_id.to_string()),
        )
    } else {
        return Err(MobError::WiringError(format!(
            "{context} edge does not connect '{local_identity}' and '{peer_identity}'"
        )));
    };
    let transition = apply_seeded_mob_input_collect_transition(
        authority,
        crate::machines::mob_machine::MobMachineInput::AuthorizeMemberTrustCleanupObserved {
            edge: edge.clone(),
            a_identity: edge.a.clone(),
            a_peer_id,
            b_identity: edge.b.clone(),
            b_peer_id,
        },
        context,
    )?;
    crate::generated::protocol_mob_member_trust_unwiring::extract_obligations_with_freshness(
        &transition,
        seeded_mob_topology_freshness_authority(authority, topology_epoch),
    )
    .into_iter()
    .find_map(|obligation| {
        if obligation.edge() != edge {
            return None;
        }
        crate::generated::protocol_mob_member_trust_unwiring::unwiring_authority_for_identity(
            &obligation,
            peer_identity.as_str(),
            &peer_id.to_string(),
        )
        .ok()
    })
    .ok_or_else(|| {
        MobError::WiringError(format!(
            "{context} produced no generated observed cleanup authority for peer '{peer_id}'"
        ))
    })
}

pub(super) fn resume_member_endpoint_migration_cleanup_authority(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
    edge: &crate::machines::mob_machine::WiringEdge,
    migrated_identity: &crate::ids::AgentIdentity,
    migrated_runtime_id: &AgentRuntimeId,
    retained_peer_endpoint: &crate::machines::mob_machine::MemberPeerEndpoint,
    context: &'static str,
) -> Result<CommsTrustMutationAuthority, MobError> {
    let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(migrated_identity);
    let transition = apply_seeded_mob_input_collect_transition(
        authority,
        crate::machines::mob_machine::MobMachineInput::AuthorizeMemberEndpointMigrationTrustCleanup {
            edge: edge.clone(),
            agent_identity: dsl_identity,
            agent_runtime_id:
                crate::machines::mob_machine::AgentRuntimeId::from_domain(migrated_runtime_id),
            retained_peer_endpoint: retained_peer_endpoint.clone(),
        },
        context,
    )?;
    let retained_peer_id = retained_peer_endpoint.peer_id.0.as_str();
    crate::generated::protocol_mob_member_trust_unwiring::extract_obligations_with_freshness(
        &transition,
        seeded_mob_topology_freshness_authority(authority, topology_epoch),
    )
    .into_iter()
    .find_map(|obligation| {
        if obligation.edge() != edge {
            return None;
        }
        crate::generated::protocol_mob_member_trust_unwiring::unwiring_authority_for_identity(
            &obligation,
            migrated_identity.as_str(),
            retained_peer_id,
        )
        .ok()
    })
    .ok_or_else(|| {
        MobError::WiringError(format!(
            "{context} produced no generated endpoint-migration cleanup authority for historical peer '{retained_peer_id}'"
        ))
    })
}

pub(super) fn peer_only_trust_overlay_from_mob_machine(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
    agent_identity: &crate::ids::AgentIdentity,
    context: &'static str,
) -> Result<super::provisioner::PeerOnlyTrustOverlay, MobError> {
    let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(agent_identity);
    let expected_peer_endpoint = authority
        .state()
        .member_peer_endpoints
        .get(&dsl_identity)
        .cloned()
        .ok_or_else(|| {
            MobError::WiringError(format!(
                "{context}: peer-only trust overlay for '{agent_identity}' requires MobMachine member peer endpoint authority"
            ))
        })?;
    let transition = apply_seeded_mob_input_collect_transition(
        authority,
        crate::machines::mob_machine::MobMachineInput::AuthorizeMemberPeerOverlay {
            agent_identity: dsl_identity.clone(),
            expected_peer_endpoint,
        },
        context,
    )?;
    let obligation =
        crate::generated::protocol_mob_member_peer_overlay::extract_obligations_with_freshness(
            &transition,
            seeded_mob_topology_freshness_authority(authority, topology_epoch),
        )
        .into_iter()
        .find(|obligation| obligation.agent_identity() == &dsl_identity)
        .ok_or_else(|| {
            MobError::WiringError(format!(
                "{context} produced no generated MobMachine peer overlay handoff for '{agent_identity}'"
            ))
    })?;
    super::provisioner::PeerOnlyTrustOverlay::from_generated_mob_member_peer_overlay(&obligation)
}

/// Reconcile machine-owned trust topology after resume materializes the live
/// member incarnations. This is the single resume seam for peer-only rebind,
/// local trust mutation, and peer-only trust projection.
///
/// Startup entry point: the builder still owns the seeded authority because no
/// actor loop exists yet, so every machine decision is applied inline. The
/// workflow itself is shared with explicit Resume, which routes those same
/// decisions to the running actor.
#[cfg(feature = "runtime-adapter")]
#[allow(clippy::too_many_arguments)]
pub(super) async fn reconcile_resume_topology(
    definition: &Arc<MobDefinition>,
    roster: &mut Roster,
    provisioner: &dyn MobProvisioner,
    supervisor_bridge: &Arc<MobSupervisorBridge>,
    runtime_metadata: &Arc<dyn crate::store::MobRuntimeMetadataStore>,
    dsl_authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
    restore_diagnostics: &RwLock<HashMap<AgentIdentity, super::handle::RestoreFailureDiagnostic>>,
) -> Result<(), MobError> {
    use super::actor::resume_topology;

    let io = resume_topology::ResumeTopologyIo {
        definition: definition.as_ref(),
        provisioner,
        supervisor_bridge: supervisor_bridge.as_ref(),
        runtime_metadata,
    };
    // Boot owns this ledger for the duration of the call: there is no actor
    // loop yet, so no concurrent membership control can observe the mob while
    // these effects run. An unsettled effect is reported to the caller instead
    // of being handed to an owner that does not exist.
    let mut custody = resume_topology::ResumeTopologyEffectCustodyLedger::default();
    let mut restore_failures = Vec::new();
    let mut router = resume_topology::DirectResumeTopologyAuthority::new(
        resume_topology::ResumeTopologyAuthorityContext {
            mob_id: &definition.id,
            authority: dsl_authority,
            roster,
            topology_epoch,
            custody: &mut custody,
            restore_failures: &mut restore_failures,
        },
    );
    let outcome = resume_topology::reconcile_resume_topology_workflow(&io, &mut router).await;
    if !restore_failures.is_empty() {
        restore_diagnostics.write().await.extend(restore_failures);
    }
    match outcome {
        resume_topology::ResumeTopologyOutcome::Settled(result) => result,
        resume_topology::ResumeTopologyOutcome::Unsettled(effect) => {
            Err(MobError::ExternalMemberCleanupUncertain {
                reason: effect.uncertainty_reason(),
            })
        }
        resume_topology::ResumeTopologyOutcome::OwnerLost(reason) => {
            Err(MobError::Internal(reason))
        }
    }
}

pub(super) fn apply_seeded_member_session_binding(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &crate::ids::AgentIdentity,
    agent_runtime_id: &crate::ids::AgentRuntimeId,
    bridge_session_id: &meerkat_core::types::SessionId,
    context: &'static str,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    let dsl_identity = mob_dsl::AgentIdentity::from_domain(agent_identity);
    let replacing = authority
        .state()
        .member_session_bindings
        .get(&dsl_identity)
        .cloned();
    apply_seeded_mob_signal(
        authority,
        mob_dsl::MobMachineSignal::RecoverMemberSessionBinding {
            agent_identity: dsl_identity,
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
            bridge_session_id: mob_dsl::SessionId::from_domain(bridge_session_id),
            replacing,
        },
        context,
    )
}

/// The open wake attempt of a Waking member: the attempt every resolution
/// of its materialization is fenced by.
pub(super) fn open_member_wake_attempt(
    state: &crate::machines::mob_machine::MobMachineState,
    identity: &crate::machines::mob_machine::AgentIdentity,
) -> Result<u64, MobError> {
    state
        .member_wake_attempts
        .get(identity)
        .copied()
        .ok_or_else(|| {
            MobError::Internal(format!(
                "MobMachine holds no open wake attempt for '{}', whose materialization is being resolved",
                identity.0
            ))
        })
}

/// Resolve a restored member's open wake attempt as bound (the first step):
/// the member stays Waking, and its routed runtime binding is requested.
/// `ResolveMemberRevivalSucceeded` (Waking -> Live) follows once the member's
/// readiness and topology settled.
async fn resolve_seeded_member_runtime_restoration(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &AgentIdentity,
    composition_binding: &super::composition::MobCompositionBinding,
) -> Result<(), MobError> {
    // The body is built in a frame of its own: a caller holds this
    // function's arguments and a pointer, not the body's whole future.
    meerkat_runtime::stack_relief::box_in_own_frame(|| {
        resolve_seeded_member_runtime_restoration_body(
            authority,
            agent_identity,
            composition_binding,
        )
    })
    .await
}

/// [`resolve_seeded_member_runtime_restoration`]'s body, built in a frame of its own.
async fn resolve_seeded_member_runtime_restoration_body(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &AgentIdentity,
    composition_binding: &super::composition::MobCompositionBinding,
) -> Result<(), MobError> {
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(agent_identity);
    let attempt = open_member_wake_attempt(authority.state(), &dsl_identity)?;
    let transition = apply_seeded_mob_signal_transition(
        authority,
        mob_dsl::MobMachineSignal::ResolveMemberRevivalBound {
            agent_identity: dsl_identity.clone(),
            attempt,
        },
        "resume_resolve_member_materialization_bound",
    )?;
    if !super::boot_plan::wake_feedback_applied(transition.effects(), &dsl_identity, attempt) {
        return Err(MobError::Internal(format!(
            "the wake attempt {attempt} of '{agent_identity}' closed before its restored runtime was bound"
        )));
    }
    for effect in transition.effects().iter().cloned() {
        if let Some(effect) = super::composition::MobSeamEffect::routed(effect) {
            super::composition::dispatch_routed_effect(composition_binding, effect)
                .await
                .map_err(super::composition::dispatch_refusal_to_mob_error)?;
        }
    }
    Ok(())
}

/// Resolve a restored member's open wake attempt as bound, as
/// [`resolve_seeded_member_runtime_restoration`] does, unless the member's
/// seat named a session no build had created: the session it was just
/// restored on is then that session, created by an earlier attempt whose
/// born row was lost, and it resolves through that creation
/// ([`resolve_member_seat_session_created`]).
#[cfg(feature = "runtime-adapter")]
async fn resolve_restored_member_bound(
    commit: &mut MemberRestoreCommit<'_>,
    entry: &RosterEntry,
    session_id: &SessionId,
) -> Result<(), MobError> {
    if super::boot_plan::domain_member_seat_session_unborn(
        commit.authority.state(),
        &entry.agent_identity,
    ) {
        return resolve_member_seat_session_created(commit, entry, session_id).await;
    }
    resolve_seeded_member_runtime_restoration(
        commit.authority,
        &entry.agent_identity,
        commit.composition_binding,
    )
    .await
}

/// Resolve the open wake attempt of a member whose seat named `session_id`
/// and no build had created it, now that it exists: the bound step of the
/// attempt (its routed runtime binding is requested, the member stays
/// Waking), and the member's seat session is born. MobMachine decides on a
/// prepared authority; its born row is journaled before that authority is
/// committed (nothing is journaled when the authority moved), so once the
/// session exists it stays born across a restart, even if this wake then
/// fails and its rollback archives the session.
#[cfg(feature = "runtime-adapter")]
async fn resolve_member_seat_session_created(
    commit: &mut MemberRestoreCommit<'_>,
    entry: &RosterEntry,
    session_id: &SessionId,
) -> Result<(), MobError> {
    // The body is built in a frame of its own: a caller holds this
    // function's arguments and a pointer, not the body's whole future.
    meerkat_runtime::stack_relief::box_in_own_frame(|| {
        resolve_member_seat_session_created_body(commit, entry, session_id)
    })
    .await
}

/// [`resolve_member_seat_session_created`]'s body, built in a frame of its own.
#[cfg(feature = "runtime-adapter")]
async fn resolve_member_seat_session_created_body(
    commit: &mut MemberRestoreCommit<'_>,
    entry: &RosterEntry,
    session_id: &SessionId,
) -> Result<(), MobError> {
    let dsl_identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
    let attempt = open_member_wake_attempt(commit.authority.state(), &dsl_identity)?;
    let mut prepared = commit.authority.prepare_authority();
    let transition = prepared
        .apply_signal(
            mob_dsl::MobMachineSignal::ResolveMemberRevivalSessionCreated {
                agent_identity: dsl_identity.clone(),
                attempt,
            },
        )
        .map_err(|error| {
            MobError::Internal(format!(
                "MobMachine refused the creation of the seat session '{session_id}' of '{}': {error}",
                entry.agent_identity
            ))
        })?;
    if !super::boot_plan::wake_feedback_applied(transition.effects(), &dsl_identity, attempt) {
        return Err(MobError::Internal(format!(
            "the wake attempt {attempt} of '{}' closed before its seat session was created",
            entry.agent_identity
        )));
    }
    // The born row realizes the transition's persistence effect: it names
    // exactly the member, runtime and session that effect names.
    let dsl_runtime_id = mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id);
    let dsl_session_id = mob_dsl::SessionId::from_domain(session_id);
    let born_effects = transition
        .effects()
        .iter()
        .filter(|effect| {
            matches!(
                effect,
                mob_dsl::MobMachineEffect::PersistMemberSeatSessionBorn { .. }
            )
        })
        .collect::<Vec<_>>();
    let [
        mob_dsl::MobMachineEffect::PersistMemberSeatSessionBorn {
            agent_identity: born_identity,
            agent_runtime_id: born_runtime_id,
            session_id: born_session_id,
        },
    ] = born_effects.as_slice()
    else {
        return Err(MobError::Internal(format!(
            "MobMachine created the seat session of '{}' without exactly one born row to persist",
            entry.agent_identity
        )));
    };
    if born_identity != &dsl_identity
        || born_runtime_id != &dsl_runtime_id
        || born_session_id != &dsl_session_id
    {
        return Err(MobError::Internal(format!(
            "MobMachine named another member, runtime or session for the born seat session '{session_id}' of '{}'",
            entry.agent_identity
        )));
    }
    let events = Arc::clone(&commit.tool_handle.events);
    let born = crate::event::NewMobEvent {
        mob_id: commit.tool_handle.mob_id().clone(),
        timestamp: None,
        kind: MobEventKind::MemberSessionBindingRecovered(
            crate::event::MemberSessionBindingRecoveredEvent::seat_session_born(
                entry.agent_identity.clone(),
                entry.agent_runtime_id.clone(),
                session_id.clone(),
            ),
        ),
    };
    let born = commit
        .authority
        .commit_prepared_authority_after(prepared, || async move {
            events.append(born).await.map_err(MobError::from)
        })
        .await
        .map_err(|error| match error {
            mob_dsl::MobMachinePreparedCommitEffectError::Commit(error) => {
                MobError::Internal(format!(
                    "the authority changed before the seat session of '{}' was committed born: {error}",
                    entry.agent_identity
                ))
            }
            mob_dsl::MobMachinePreparedCommitEffectError::Effect(error) => error,
        })?;
    // The roster takes the born row as a replay does: the seat's build
    // inputs are dropped with it.
    commit.roster.apply(&born).await;
    for effect in transition.effects().iter().cloned() {
        if let Some(effect) = super::composition::MobSeamEffect::routed(effect) {
            super::composition::dispatch_routed_effect(commit.composition_binding, effect)
                .await
                .map_err(super::composition::dispatch_refusal_to_mob_error)?;
        }
    }
    Ok(())
}

/// One realm session's member-identity facts, read once through the
/// metadata-only seam.
struct PersistedMemberSessionCandidate {
    session_id: meerkat_core::types::SessionId,
    updated_at: meerkat_core::time_compat::SystemTime,
    metadata: PersistedMemberSessionCandidateMetadata,
}

/// Outcome of one candidate's metadata read during the shared scan.
enum PersistedMemberSessionCandidateMetadata {
    Read(Option<meerkat_core::SessionMetadata>),
    /// The read failed. The failure belongs only to a member search that
    /// actually considers this candidate: a member's own rejected session
    /// must not abort every other member's search (or the whole resume).
    /// A considering search re-reads it to surface the typed error.
    ReadFailed,
}

/// Realm-wide successor-search index (#1250).
///
/// A resume that must find a replacement session for several members scans
/// the realm ONCE: each listed session's typed member-identity facts are read
/// through the metadata-only seam (which never decodes a WholeBlob
/// transcript), and every member's successor match then runs over this
/// in-memory index. Rescanning the realm per member made cold boot
/// O(members x sessions) full-document reads.
pub(super) struct PersistedMemberSessionIndex {
    candidates: Vec<PersistedMemberSessionCandidate>,
}

impl PersistedMemberSessionIndex {
    /// Read the metadata of every listed session exactly once.
    ///
    /// `on_session_scanned` runs after each session read, so a caller with a
    /// progress watchdog can report that the scan is advancing.
    ///
    /// `member_bound_sessions` are sessions currently bound to members of the
    /// resume. They are owned by their members and are never another
    /// member's successor, so they are not read at all: a member's own
    /// rejected or unreadable session cannot abort any search (#1250).
    pub(super) async fn scan(
        session_service: &dyn MobSessionService,
        listed_sessions: &[meerkat_core::service::SessionSummary],
        member_bound_sessions: &std::collections::HashSet<meerkat_core::types::SessionId>,
        mut on_session_scanned: impl FnMut(),
    ) -> Result<Self, MobError> {
        let mut candidates = Vec::with_capacity(listed_sessions.len());
        for summary in listed_sessions {
            if member_bound_sessions.contains(&summary.session_id) {
                continue;
            }
            let read = session_service
                .load_persisted_session_metadata(&summary.session_id)
                .await;
            on_session_scanned();
            let metadata = match read {
                Ok(Some(view)) => {
                    PersistedMemberSessionCandidateMetadata::Read(view.session_metadata)
                }
                Ok(None) => continue,
                Err(error) => {
                    tracing::debug!(
                        session_id = %summary.session_id,
                        %error,
                        "successor scan could not read session metadata; deferring to searches that consider it"
                    );
                    PersistedMemberSessionCandidateMetadata::ReadFailed
                }
            };
            candidates.push(PersistedMemberSessionCandidate {
                session_id: summary.session_id.clone(),
                updated_at: summary.updated_at,
                metadata,
            });
        }
        Ok(Self { candidates })
    }

    /// Scan once into `slot` and return the index.
    pub(super) async fn scan_once<'a>(
        slot: &'a mut Option<Self>,
        session_service: &dyn MobSessionService,
        listed_sessions: &[meerkat_core::service::SessionSummary],
        member_bound_sessions: &std::collections::HashSet<meerkat_core::types::SessionId>,
        on_session_scanned: impl FnMut(),
    ) -> Result<&'a Self, MobError> {
        if slot.is_none() {
            *slot = Some(
                Self::scan(
                    session_service,
                    listed_sessions,
                    member_bound_sessions,
                    on_session_scanned,
                )
                .await?,
            );
        }
        slot.as_ref().ok_or_else(|| {
            MobError::Internal("persisted member session index was not retained".to_string())
        })
    }

    /// Select the canonical persisted successor for one member and
    /// operationally prepare only that winner.
    pub(super) async fn latest_for_member(
        &self,
        session_service: &dyn MobSessionService,
        missing_session_id: &meerkat_core::types::SessionId,
        mob_id: &crate::ids::MobId,
        role: &crate::ids::ProfileName,
        agent_identity: &crate::ids::AgentIdentity,
        resume_from_role: Option<&crate::ids::ProfileName>,
    ) -> Result<
        Option<(
            meerkat_core::types::SessionId,
            super::session_service::AuthorizedSessionResume,
        )>,
        MobError,
    > {
        let Some(winner_session_id) = self
            .best_successor_for_member(
                session_service,
                missing_session_id,
                mob_id,
                role,
                agent_identity,
                resume_from_role,
            )
            .await?
        else {
            return Ok(None);
        };
        // Operationally prepare and full-load ONLY the winner. A winner that
        // vanishes between the metadata match and materialization reads as
        // "no replacement" (`Ok(None)`): the caller records the member's
        // restore failure exactly as if no candidate had matched.
        let authorized = match session_service
            .materialize_session_resume_verdict(&winner_session_id)
            .await?
        {
            verdict @ super::session_service::SessionResumeVerdict::ResumeAuthorized { .. } => {
                verdict.into_authorized().expect("authorized verdict")
            }
            super::session_service::SessionResumeVerdict::Rejected(rejection)
                if rejection.kind == super::session_service::ResumeRejectionKind::Absent =>
            {
                return Ok(None);
            }
            super::session_service::SessionResumeVerdict::Rejected(rejection) => {
                return Err(rejection.into_mob_error());
            }
        };
        Ok(Some((winner_session_id, authorized)))
    }

    /// Select the canonical persisted successor for one member from the
    /// index alone: read-only, it prepares, loads and claims nothing. A
    /// candidate whose metadata read failed during the scan is read again
    /// here, as the search considers it.
    pub(super) async fn best_successor_for_member(
        &self,
        session_service: &dyn MobSessionService,
        missing_session_id: &meerkat_core::types::SessionId,
        mob_id: &crate::ids::MobId,
        role: &crate::ids::ProfileName,
        agent_identity: &crate::ids::AgentIdentity,
        resume_from_role: Option<&crate::ids::ProfileName>,
    ) -> Result<Option<meerkat_core::types::SessionId>, MobError> {
        let canonical_comms_name = super::actor::render_member_comms_name(
            mob_id.as_str(),
            role.as_str(),
            agent_identity.as_str(),
        )?;
        let predecessor_comms_name = resume_from_role
            .map(|predecessor_role| {
                super::actor::render_member_comms_name(
                    mob_id.as_str(),
                    predecessor_role.as_str(),
                    agent_identity.as_str(),
                )
            })
            .transpose()?;

        let mut best: Option<(
            u8,
            meerkat_core::time_compat::SystemTime,
            &meerkat_core::types::SessionId,
        )> = None;
        for candidate in &self.candidates {
            if &candidate.session_id == missing_session_id {
                continue;
            }
            let reread;
            let session_metadata = match &candidate.metadata {
                PersistedMemberSessionCandidateMetadata::Read(metadata) => metadata.as_ref(),
                PersistedMemberSessionCandidateMetadata::ReadFailed => {
                    // Considered by this search: surface its typed read
                    // failure exactly as a per-member scan did.
                    reread = session_service
                        .load_persisted_session_metadata(&candidate.session_id)
                        .await?;
                    match reread.as_ref() {
                        Some(view) => view.session_metadata.as_ref(),
                        None => continue,
                    }
                }
            };
            let Some(match_rank) = persisted_session_member_match_rank(
                session_metadata,
                mob_id,
                role,
                agent_identity,
                &canonical_comms_name,
                resume_from_role,
                predecessor_comms_name.as_deref(),
            ) else {
                continue;
            };
            let replace = best.as_ref().is_none_or(|(best_rank, updated_at, _)| {
                match_rank > *best_rank
                    || (match_rank == *best_rank && candidate.updated_at > *updated_at)
            });
            if replace {
                best = Some((match_rank, candidate.updated_at, &candidate.session_id));
            }
        }

        let Some((_, _, winner_session_id)) = best else {
            return Ok(None);
        };
        Ok(Some(winner_session_id.clone()))
    }
}

fn persisted_session_member_match_rank(
    metadata: Option<&meerkat_core::SessionMetadata>,
    mob_id: &crate::ids::MobId,
    role: &crate::ids::ProfileName,
    agent_identity: &crate::ids::AgentIdentity,
    canonical_comms_name: &str,
    resume_from_role: Option<&crate::ids::ProfileName>,
    predecessor_comms_name: Option<&str>,
) -> Option<u8> {
    let Some(metadata) = metadata else {
        return None;
    };
    if let Some(binding) = metadata.mob_member_binding.as_ref() {
        // Typed durable ownership is authoritative. The comms-name fallback
        // exists only for journals written before MobMemberBinding; it must
        // never override a present but contradictory typed identity.
        if binding.mob_id != mob_id.as_str() || binding.member != agent_identity.as_str() {
            return None;
        }
        if binding.role == role.as_str() {
            return Some(2);
        }
        return resume_from_role
            .is_some_and(|predecessor| binding.role == predecessor.as_str())
            .then_some(1);
    }
    let comms_name = metadata.comms_name.as_deref()?;
    if crate::build::resumed_comms_name_matches_current_or_legacy(canonical_comms_name, comms_name)
    {
        return Some(2);
    }
    predecessor_comms_name
        .is_some_and(|predecessor| {
            crate::build::resumed_comms_name_matches_current_or_legacy(predecessor, comms_name)
        })
        .then_some(1)
}

fn authorize_seeded_session_provision_operation_owner(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &crate::ids::AgentIdentity,
    agent_runtime_id: &crate::ids::AgentRuntimeId,
    bridge_session_id: &meerkat_core::types::SessionId,
    context: &'static str,
) -> Result<meerkat_core::types::SessionId, MobError> {
    use crate::machines::mob_machine as mob_dsl;

    let dsl_identity = mob_dsl::AgentIdentity::from_domain(agent_identity);
    let dsl_session_id = mob_dsl::SessionId::from_domain(bridge_session_id);
    let replacing = authority
        .state()
        .member_session_bindings
        .get(&dsl_identity)
        .cloned();
    let transition = apply_seeded_mob_signal_transition(
        authority,
        mob_dsl::MobMachineSignal::RecoverMemberSessionBinding {
            agent_identity: dsl_identity.clone(),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
            bridge_session_id: dsl_session_id.clone(),
            replacing,
        },
        context,
    )?;
    let authorized = transition.effects().iter().any(|effect| {
        matches!(
            effect,
            mob_dsl::MobMachineEffect::SessionProvisionOperationOwnerAuthorized {
                agent_identity: effect_identity,
                session_id,
            } if effect_identity == &dsl_identity && session_id == &dsl_session_id
        )
    });
    if !authorized {
        return Err(MobError::Internal(format!(
            "MobMachine seeded authority ({context}) produced no session provision operation owner for '{agent_identity}'"
        )));
    }
    Ok(bridge_session_id.clone())
}

#[cfg(feature = "runtime-adapter")]
async fn bind_seeded_session_operation_owner_context(
    provisioner: &dyn super::provisioner::MobProvisioner,
    runtime_adapter: &meerkat_runtime::MeerkatMachine,
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    entry: &RosterEntry,
    bridge_session_id: &meerkat_core::types::SessionId,
    context: &'static str,
) -> Result<(), MobError> {
    let generated_owner_session_id = authorize_seeded_session_provision_operation_owner(
        authority,
        &entry.agent_identity,
        &entry.agent_runtime_id,
        bridge_session_id,
        context,
    )?;
    if &generated_owner_session_id != bridge_session_id {
        return Err(MobError::Internal(format!(
            "MobMachine seeded authority ({context}) authorized operation owner '{generated_owner_session_id}' for '{}' but restore bridge session is '{bridge_session_id}'",
            entry.agent_identity
        )));
    }
    let bindings = runtime_adapter
        .prepare_local_session_bindings(generated_owner_session_id.clone())
        .await
        .map_err(|error| {
            MobError::Internal(format!(
                "failed to prepare MeerkatMachine restore operation bindings for '{}': {error}",
                entry.agent_identity
            ))
        })?;
    if bindings.session_id() != bridge_session_id {
        return Err(MobError::Internal(format!(
            "MeerkatMachine restore operation bindings for '{}' returned session '{}' but expected '{bridge_session_id}'",
            entry.agent_identity,
            bindings.session_id()
        )));
    }
    if !meerkat_runtime::session_runtime_bindings_have_machine_authority(&bindings) {
        return Err(MobError::Internal(format!(
            "MeerkatMachine restore operation bindings for '{}' lacked machine authority",
            entry.agent_identity
        )));
    }
    provisioner
        .bind_member_owner_context(
            &entry.member_ref,
            generated_owner_session_id,
            Arc::clone(bindings.ops_lifecycle()),
        )
        .await
}

#[allow(clippy::too_many_arguments)]
fn apply_seeded_member_addressability(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &crate::ids::AgentIdentity,
    agent_runtime_id: &crate::ids::AgentRuntimeId,
    fence_token: crate::ids::FenceToken,
    profile_name: &crate::ids::ProfileName,
    runtime_mode: crate::MobRuntimeMode,
    external_addressable: bool,
    context: &'static str,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    apply_seeded_mob_signal(
        authority,
        mob_dsl::MobMachineSignal::RecoverRosterMember {
            agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
            fence_token: mob_dsl::FenceToken::from_domain(fence_token),
            generation: mob_dsl::Generation::from_domain(agent_runtime_id.generation),
            profile_name: profile_name.as_str().to_string(),
            runtime_mode: mob_dsl::SpawnPolicyRuntimeMode::from(runtime_mode),
            external_addressable,
        },
        context,
    )
}

fn finish_seeded_mob_authority_phase(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    target_phase: MobState,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    if matches!(
        target_phase,
        MobState::Stopped | MobState::Completed | MobState::Destroyed
    ) {
        let desired_intent = match target_phase {
            MobState::Stopped => mob_dsl::PlacedCompletionLifecycleIntentKind::Stop,
            MobState::Completed => mob_dsl::PlacedCompletionLifecycleIntentKind::Complete,
            MobState::Destroyed => mob_dsl::PlacedCompletionLifecycleIntentKind::Destroy,
            MobState::Creating | MobState::Running => return Ok(()),
        };
        if authority.state().placed_completion_lifecycle_intent != Some(desired_intent) {
            apply_seeded_mob_input(
                authority,
                mob_dsl::MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                    intent: desired_intent,
                },
                "seed_phase_completion_quiesce",
            )?;
        }
    }
    match target_phase {
        MobState::Creating | MobState::Running => Ok(()),
        MobState::Stopped => {
            apply_seeded_mob_input(authority, mob_dsl::MobMachineInput::Stop, "seed_phase_stop")
        }
        MobState::Completed => {
            let state = authority.state();
            let cleanup_custody = !state.pending_remote_turn_outcomes.is_empty()
                || !state.committed_remote_turn_outcomes.is_empty()
                || !state.resolved_remote_turn_outcomes.is_empty()
                || !state.pending_placed_completion_outcomes.is_empty()
                || !state.resolved_placed_completion_outcomes.is_empty()
                || !state.pending_placed_kickoff_outcomes.is_empty()
                || !state.resolved_placed_kickoff_outcomes.is_empty();
            if cleanup_custody {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverCompletedWithCleanupCustody,
                    "seed_phase_completed_with_cleanup_custody",
                )
            } else {
                apply_seeded_mob_input(
                    authority,
                    mob_dsl::MobMachineInput::Complete,
                    "seed_phase_complete",
                )
            }
        }
        MobState::Destroyed => apply_seeded_mob_input(
            authority,
            mob_dsl::MobMachineInput::Destroy,
            "seed_phase_destroy",
        ),
    }
}

fn seed_mob_definition_spawn_policy(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    definition: &MobDefinition,
    context: &'static str,
) -> Result<(), MobError> {
    if !super::spawn_policy::definition_config_has_policy_fact(definition.spawn_policy.as_ref()) {
        return Ok(());
    }

    apply_seeded_mob_input(
        authority,
        crate::machines::mob_machine::MobMachineInput::SetSpawnPolicy {
            enabled: super::spawn_policy::definition_config_enables_policy(
                definition.spawn_policy.as_ref(),
            ),
        },
        context,
    )
}

fn seeded_mob_public_phase(state: &crate::machines::mob_machine::MobMachineState) -> MobState {
    use crate::machines::mob_machine::MobPhase;

    if state.destroy_admitted {
        return MobState::Destroyed;
    }
    match state.lifecycle_phase {
        MobPhase::Running => MobState::Running,
        MobPhase::Stopped => MobState::Stopped,
        MobPhase::Completed => MobState::Completed,
        MobPhase::Destroyed => MobState::Destroyed,
    }
}

#[cfg(feature = "runtime-adapter")]
fn canonical_runtime_adapter_for_session_service(
    session_service: &Arc<dyn MobSessionService>,
    runtime_adapter: RuntimeAdapterOption,
) -> Result<RuntimeAdapterOption, MobError> {
    session_service
        .acquire_runtime_adapter(runtime_adapter)
        .map_err(super::session_service::runtime_acquisition_session_error)
        .map_err(MobError::from)
}

fn inline_external_addressable(definition: &MobDefinition, role: &ProfileName) -> bool {
    definition
        .profiles
        .get(role)
        .and_then(|binding| binding.as_inline())
        .map(|profile| profile.external_addressable)
        .unwrap_or(false)
}

fn dsl_external_peer_key(
    local: &AgentIdentity,
    peer_name: &meerkat_core::comms::PeerName,
) -> crate::machines::mob_machine::ExternalPeerKey {
    crate::machines::mob_machine::ExternalPeerKey::new(
        crate::machines::mob_machine::AgentIdentity::from_domain(local),
        crate::machines::mob_machine::PeerName(peer_name.as_str().to_owned()),
    )
}

fn dsl_wiring_edge(
    a: &AgentIdentity,
    b: &AgentIdentity,
) -> crate::machines::mob_machine::WiringEdge {
    let dsl_a = crate::machines::mob_machine::AgentIdentity::from_domain(a);
    let dsl_b = crate::machines::mob_machine::AgentIdentity::from_domain(b);
    crate::machines::mob_machine::WiringEdge::new(dsl_a, dsl_b)
}

fn dsl_kickoff_phase(
    phase: crate::roster::MobMemberKickoffPhase,
) -> crate::machines::mob_machine::KickoffPhase {
    match phase {
        crate::roster::MobMemberKickoffPhase::Pending => {
            crate::machines::mob_machine::KickoffPhase::Pending
        }
        crate::roster::MobMemberKickoffPhase::Starting => {
            crate::machines::mob_machine::KickoffPhase::Starting
        }
        crate::roster::MobMemberKickoffPhase::Started => {
            crate::machines::mob_machine::KickoffPhase::Started
        }
        crate::roster::MobMemberKickoffPhase::CallbackPending => {
            crate::machines::mob_machine::KickoffPhase::CallbackPending
        }
        crate::roster::MobMemberKickoffPhase::Failed => {
            crate::machines::mob_machine::KickoffPhase::Failed
        }
        crate::roster::MobMemberKickoffPhase::Cancelled => {
            crate::machines::mob_machine::KickoffPhase::Cancelled
        }
    }
}

pub(super) fn trusted_peer_descriptor_from_dsl_external_endpoint(
    endpoint: &crate::machines::mob_machine::ExternalPeerEndpoint,
) -> Result<TrustedPeerDescriptor, MobError> {
    TrustedPeerDescriptor::unsigned_with_pubkey(
        endpoint.name.0.clone(),
        endpoint.peer_id.0.clone(),
        endpoint.signing_key.0,
        endpoint.address.0.clone(),
    )
    .map_err(|error| {
        MobError::WiringError(format!(
            "invalid recovered external peer endpoint from MobMachine authority: {error}"
        ))
    })
}

pub(super) fn trusted_peer_descriptor_from_dsl_member_endpoint(
    endpoint: &crate::machines::mob_machine::MemberPeerEndpoint,
) -> Result<TrustedPeerDescriptor, MobError> {
    TrustedPeerDescriptor::unsigned_with_pubkey(
        endpoint.name.0.clone(),
        endpoint.peer_id.0.clone(),
        endpoint.signing_key.0,
        endpoint.address.0.clone(),
    )
    .map_err(|error| {
        MobError::WiringError(format!(
            "invalid recovered member peer endpoint from MobMachine authority: {error}"
        ))
    })
}

fn recover_owner_bridge_session_authority(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    bridge_session_id: &SessionId,
    destroy_on_owner_archive: bool,
    implicit_delegation_mob: bool,
    context: &'static str,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    apply_seeded_mob_signal(
        authority,
        mob_dsl::MobMachineSignal::RecoverOwnerBridgeSession {
            bridge_session_id: mob_dsl::SessionId::from_domain(bridge_session_id),
            destroy_on_owner_archive,
            implicit_delegation_mob,
        },
        context,
    )
}

fn recover_owner_bridge_session_authority_from_history(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &[crate::event::MobEvent],
) -> Result<(), MobError> {
    for event in events {
        if let MobEventKind::MobOwnerBridgeSessionBound {
            bridge_session_id,
            destroy_on_owner_archive,
            implicit_delegation_mob,
        } = &event.kind
        {
            recover_owner_bridge_session_authority(
                authority,
                bridge_session_id,
                *destroy_on_owner_archive,
                *implicit_delegation_mob,
                "recover_owner_bridge_session_history",
            )?;
        }
    }
    Ok(())
}

/// The owner bridge-session binding cold resume recovers from `events`, one
/// mob's whole history, validated exactly as resume validates it: definition
/// epochs, then every `MobOwnerBridgeSessionBound` in order, applied to fresh
/// machine authority, so a binding survives `MobReset` and a conflicting
/// duplicate is refused. Reads only; nothing is built or written.
pub(crate) fn owner_bridge_binding_from_history(
    events: &[crate::event::MobEvent],
) -> Result<Option<super::handle::OwnerBridgeSessionLifecycleAuthority>, MobError> {
    let mut authority = seed_mob_authority();
    recover_definition_epoch_from_history(&mut authority, events)?;
    recover_owner_bridge_session_authority_from_history(&mut authority, events)?;
    let state = authority.state();
    let Some(bridge_session_id) = state.owner_bridge_session_id.as_ref() else {
        return Ok(None);
    };
    let bridge_session_id = SessionId::parse(&bridge_session_id.0).map_err(|error| {
        MobError::Internal(format!(
            "recovered owner bridge session id '{}' is invalid: {error}",
            bridge_session_id.0
        ))
    })?;
    Ok(Some(super::handle::OwnerBridgeSessionLifecycleAuthority {
        bridge_session_id,
        destroy_on_owner_archive: state.owner_bridge_destroy_on_archive,
        implicit_delegation_mob: state.implicit_delegation_mob,
    }))
}

/// Replay typed durable mob events as recovery inputs to generated MobMachine
/// authority. `Roster` remains a read model and is not used as the source of
/// machine facts.
/// ADJ-8: seed value for the actor's mechanical fence counter — one above
/// the maximum fence token recorded anywhere in the recovered machine state
/// (identity-keyed and runtime-id-keyed maps both scanned; an empty mob
/// seeds 1 exactly like a fresh build).
fn next_fence_token_seed(state: &crate::machines::mob_machine::MobMachineState) -> u64 {
    let identity_max = state
        .identity_runtime_fence_tokens
        .values()
        .map(|fence| fence.0)
        .max()
        .unwrap_or(0);
    let runtime_max = state
        .runtime_fence_tokens
        .values()
        .map(|fence| fence.0)
        .max()
        .unwrap_or(0);
    identity_max.max(runtime_max).checked_add(1).unwrap_or(0)
}

/// Merge independently recovered fence allocators. Zero is the exhausted
/// runtime sentinel, so it dominates every still-allocatable seed; plain
/// `max` would accidentally reopen allocation when either durable source has
/// already consumed `u64::MAX`.
fn combine_recovered_fence_token_seeds(machine_seed: u64, carrier_seed: u64) -> u64 {
    if machine_seed == 0 || carrier_seed == 0 {
        0
    } else {
        machine_seed.max(carrier_seed)
    }
}

/// T3 route-install recovery (multi-host §10.4, ADJ-P4-1): after placement
/// and host-bind facts are recovered, RECORD the Install obligations derived
/// from durable `wiring_edges` × `member_placement` for hosts recovered
/// `Bound`. `pending_route_installs` is volatile by design (the
/// `pending_recipient_trust` posture) — every fact needed to REBUILD it is
/// durable, and over-recording is safe end-to-end (`RecordRouteInstall` is a
/// set insert, `InstallPeerTrust` a trust upsert, `ResolveRouteInstall` an
/// idempotent removal). Machine guard rejects (e.g. a host that lost its
/// bind between fact recovery and record) are debug-log skips: the T2 drain
/// re-derives them when the host binds. The emitted `RouteInstallRequested`
/// effects are deliberately dropped here — recording rebuilds the ledger;
/// realization is event-driven off the recovery path.
#[cfg(feature = "runtime-adapter")]
fn record_recovered_route_install_obligations(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    mob_id: &crate::MobId,
) {
    use crate::machines::mob_machine as mob_dsl;

    let external: Vec<mob_dsl::ExternalRouteObligation> =
        super::derive_external_install_obligations(authority.state(), None)
            .into_iter()
            .collect();
    for obligation in external {
        if let Err(error) = mob_dsl::MobMachineMutator::apply(
            authority,
            mob_dsl::MobMachineInput::RecordExternalRouteInstall {
                obligation: obligation.clone(),
            },
        ) {
            tracing::debug!(
                mob_id = %mob_id,
                host = %obligation.host.as_str(),
                %error,
                "recovery external route-install re-derive skipped by machine admission"
            );
        }
    }
    let derived: Vec<mob_dsl::RouteInstallObligation> =
        super::derive_install_obligations(authority.state(), None)
            .into_iter()
            .collect();
    for obligation in derived {
        if let Err(error) = mob_dsl::MobMachineMutator::apply(
            authority,
            mob_dsl::MobMachineInput::RecordRouteInstall {
                obligation: obligation.clone(),
            },
        ) {
            tracing::debug!(
                mob_id = %mob_id,
                host = %obligation.host.as_str(),
                %error,
                "recovery route-install re-derive skipped by machine admission"
            );
        }
    }
}

type PlacedMemberRecoveryKey = (String, u64, crate::ids::PlacedSpawnId);

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlacedCarrierRecoveryDisposition {
    /// A Pending carrier is never membership.  Recovery must first certify
    /// the exact remote attempt absent, then delete the exact carrier.
    PendingCleanup,
    /// A committed carrier with no terminal retirement is the sole recovery
    /// owner for the current placed incarnation.
    CommittedCurrent,
    /// A committed carrier followed by the exact terminal retirement is a
    /// cleanup obligation, never current membership.
    CommittedCleanup,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone)]
struct PlacedCarrierRecoveryEntry {
    record: crate::store::MobPlacedSpawnCarrierRecord,
    disposition: PlacedCarrierRecoveryDisposition,
    /// The identity entry the carrier's exact MemberSpawned row records
    /// (a placed member a spawn holding the entry's custody created): the
    /// replay records the entry again once the carrier seats the member.
    identity_entry: Option<crate::runtime::IdentityEntryOrigin>,
    /// The fork lineage root the carrier's exact MemberSpawned row stores
    /// for operator instructions (a placed helper fork): the replay records
    /// it again once the carrier seats the member.
    instruction_lineage_root: Option<AgentIdentity>,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Default)]
struct PlacedCarrierRecoveryPlan {
    entries: Vec<PlacedCarrierRecoveryEntry>,
    current_committed_event_keys: BTreeSet<PlacedMemberRecoveryKey>,
    /// One above every carrier fence, including Pending and carriers that are
    /// synchronously cleaned before the actor is constructed. Zero is the
    /// exhausted sentinel when a durable carrier already consumed u64::MAX.
    next_carrier_fence_token: u64,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone)]
struct PlacedSpawnProjection {
    event_index: usize,
    event: crate::event::MemberSpawnedEvent,
    current_for_exact_generation: bool,
}

#[cfg(feature = "runtime-adapter")]
fn domain_runtime_mode_from_portable(
    mode: meerkat_contracts::wire::WireMobRuntimeMode,
) -> crate::MobRuntimeMode {
    match mode {
        meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost => {
            crate::MobRuntimeMode::AutonomousHost
        }
        meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven => {
            crate::MobRuntimeMode::TurnDriven
        }
    }
}

#[cfg(feature = "runtime-adapter")]
fn domain_continuity_from_portable(
    continuity: &meerkat_contracts::wire::WireSpawnContinuityIntent,
) -> crate::runtime::SpawnContinuityIntent {
    match continuity {
        meerkat_contracts::wire::WireSpawnContinuityIntent::Ephemeral => {
            crate::runtime::SpawnContinuityIntent::Ephemeral
        }
        meerkat_contracts::wire::WireSpawnContinuityIntent::DurableIdentity { continuity_key } => {
            crate::runtime::SpawnContinuityIntent::DurableIdentity {
                continuity_key: continuity_key.clone(),
            }
        }
    }
}

#[cfg(feature = "runtime-adapter")]
fn placed_carrier_cleanup_obligation(
    record: &crate::store::MobPlacedSpawnCarrierRecord,
) -> mob_dsl::PlacedCarrierCleanupObligation {
    mob_dsl::PlacedCarrierCleanupObligation {
        agent_identity: mob_dsl::AgentIdentity::from(record.agent_identity.clone()),
        spawn_id: mob_dsl::PlacedSpawnId(record.spawn_id.to_string()),
        generation: mob_dsl::Generation(record.generation),
        fence_token: mob_dsl::FenceToken(record.fence_token),
        provision_operation_id: record.provision_operation_id.to_string(),
        operation_owner_session_id: mob_dsl::SessionId(
            record.operation_owner_session_id.to_string(),
        ),
        expected_phase: record.expected_phase(),
    }
}

#[cfg(feature = "runtime-adapter")]
fn validate_committed_placed_spawn_projection(
    record: &crate::store::MobPlacedSpawnCarrierRecord,
    event: &crate::event::MemberSpawnedEvent,
) -> Result<(), MobError> {
    let crate::store::PlacedSpawnCarrierPhase::Committed(committed) = &record.phase else {
        return Err(MobError::Internal(format!(
            "Pending placed carrier '{}' unexpectedly reached committed-event validation",
            record.spawn_id
        )));
    };
    let expected_identity = AgentIdentity::from(record.agent_identity.as_str());
    let expected_generation = crate::ids::Generation::new(record.generation);
    let expected_fence = FenceToken::new(record.fence_token);
    let expected_runtime = AgentRuntimeId::new(expected_identity.clone(), expected_generation);
    let expected_role = ProfileName::from(record.spec.profile_name.as_str());
    let expected_runtime_mode = domain_runtime_mode_from_portable(record.spec.profile.runtime_mode);
    let expected_labels = record.spec.overlay.labels.clone().unwrap_or_default();
    let expected_override = record.rehydrated_effective_profile_override()?;
    let expected_model_override = record.rehydrated_effective_model_override();
    let expected_continuity =
        domain_continuity_from_portable(&record.spec.overlay.continuity_intent);
    let endpoint = &committed.member_peer_endpoint;
    let exact_private_link = matches!(
        event.bridge_member_ref(),
        Some(crate::event::MemberRef::BackendPeer {
            peer_id,
            address,
            pubkey,
            session_id: None,
            ..
        }) if peer_id == &endpoint.peer_id.0
            && address == &endpoint.address.0
            && pubkey == &endpoint.signing_key.0
    );
    let mismatch = event.placed_spawn_id() != Some(&record.spawn_id)
        || event.agent_identity != expected_identity
        || event.generation != expected_generation
        || event.fence_token != expected_fence
        || event.agent_runtime_id != expected_runtime
        || event.role != expected_role
        || event.runtime_mode != expected_runtime_mode
        || event.labels != expected_labels
        || event.effective_profile_override != expected_override
        || event.effective_model_override != expected_model_override
        || event.continuity_intent != expected_continuity
        || !exact_private_link;
    if mismatch {
        return Err(MobError::Internal(format!(
            "placed MemberSpawned projection does not exactly match committed carrier spawn_id={} identity={} generation={} fence={}",
            record.spawn_id, record.agent_identity, record.generation, record.fence_token
        )));
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
fn repaired_placed_spawn_event(
    mob_id: &MobId,
    record: &crate::store::MobPlacedSpawnCarrierRecord,
) -> Result<NewMobEvent, MobError> {
    let crate::store::PlacedSpawnCarrierPhase::Committed(committed) = &record.phase else {
        return Err(MobError::Internal(format!(
            "cannot repair MemberSpawned from Pending carrier '{}'",
            record.spawn_id
        )));
    };
    let identity = AgentIdentity::from(record.agent_identity.as_str());
    let generation = crate::ids::Generation::new(record.generation);
    let mut spawned = crate::event::MemberSpawnedEvent::new(
        identity.clone(),
        generation,
        FenceToken::new(record.fence_token),
        AgentRuntimeId::new(identity, generation),
        ProfileName::from(record.spec.profile_name.as_str()),
    )
    .with_bridge_member_ref(Some(crate::event::MemberRef::BackendPeer {
        peer_id: committed.member_peer_endpoint.peer_id.0.clone(),
        address: committed.member_peer_endpoint.address.0.clone(),
        pubkey: committed.member_peer_endpoint.signing_key.0,
        bootstrap_token: None,
        session_id: None,
    }))
    .with_placed_spawn_id(Some(record.spawn_id.clone()))
    // The session the committed membership step named (the host's ACK, as
    // the carrier records it), for the journal read: the ref carries none.
    .with_seat_session(Some(committed.member_session_id.clone()));
    spawned.runtime_mode = domain_runtime_mode_from_portable(record.spec.profile.runtime_mode);
    spawned.labels = record.spec.overlay.labels.clone().unwrap_or_default();
    spawned.effective_profile_override = record.rehydrated_effective_profile_override()?;
    spawned.effective_model_override = record.rehydrated_effective_model_override();
    spawned.continuity_intent =
        domain_continuity_from_portable(&record.spec.overlay.continuity_intent);
    // The carrier keeps nothing of who asked for the seat: the row records
    // that who seated the member could not be shown.
    let spawned = spawned
        .with_seat_lineage(crate::MemberSeat::shell(crate::MemberSeatKind::Unproven).to_stored());
    Ok(NewMobEvent {
        mob_id: mob_id.clone(),
        timestamp: None,
        kind: MobEventKind::MemberSpawned(spawned),
    })
}

#[cfg(feature = "runtime-adapter")]
fn classify_placed_spawn_recovery(
    mob_id: &MobId,
    events: &[crate::event::MobEvent],
    carriers: &[crate::store::MobPlacedSpawnCarrierRecord],
) -> Result<(PlacedCarrierRecoveryPlan, Vec<NewMobEvent>), MobError> {
    let mut retire_indices = BTreeMap::<(String, u64), Vec<usize>>::new();
    let mut retirement_started_keys = BTreeSet::<(String, u64)>::new();
    for (event_index, event) in events.iter().enumerate() {
        match &event.kind {
            MobEventKind::MemberRetired {
                agent_identity,
                generation,
                ..
            } => {
                retire_indices
                    .entry((agent_identity.as_str().to_string(), generation.get()))
                    .or_default()
                    .push(event_index);
            }
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                generation,
                ..
            } => {
                retirement_started_keys
                    .insert((agent_identity.as_str().to_string(), generation.get()));
            }
            _ => {}
        }
    }

    let mut projections = Vec::new();
    let mut event_by_spawn_id = BTreeMap::<crate::ids::PlacedSpawnId, usize>::new();
    for (event_index, event) in events.iter().enumerate() {
        let MobEventKind::MemberSpawned(spawned) = &event.kind else {
            continue;
        };
        let key = (
            spawned.agent_identity.as_str().to_string(),
            spawned.generation.get(),
        );
        let current_for_exact_generation = !retire_indices
            .get(&key)
            .is_some_and(|indices| indices.iter().any(|retire| *retire > event_index));
        let projection_index = projections.len();
        projections.push(PlacedSpawnProjection {
            event_index,
            event: spawned.clone(),
            current_for_exact_generation,
        });
        if let Some(spawn_id) = spawned.placed_spawn_id()
            && event_by_spawn_id
                .insert(spawn_id.clone(), projection_index)
                .is_some()
        {
            return Err(MobError::Internal(format!(
                "duplicate placed MemberSpawned projection for spawn_id={spawn_id}"
            )));
        }
    }

    let mut carrier_spawn_ids = BTreeSet::new();
    let mut carrier_identities = BTreeSet::new();
    let mut sorted_carriers = carriers.to_vec();
    sorted_carriers.sort_by(|left, right| {
        left.agent_identity
            .cmp(&right.agent_identity)
            .then_with(|| left.generation.cmp(&right.generation))
            .then_with(|| left.spawn_id.cmp(&right.spawn_id))
    });
    let mut plan = PlacedCarrierRecoveryPlan::default();
    let mut repairs = Vec::new();
    let mut max_carrier_fence = 0_u64;

    for record in &sorted_carriers {
        record.validate_for_mob(mob_id)?;
        max_carrier_fence = max_carrier_fence.max(record.fence_token);
        if !carrier_identities.insert(record.agent_identity.clone()) {
            return Err(MobError::Internal(format!(
                "duplicate placed-spawn carrier identity '{}' during recovery",
                record.agent_identity
            )));
        }
        if !carrier_spawn_ids.insert(record.spawn_id.clone()) {
            return Err(MobError::Internal(format!(
                "duplicate placed-spawn carrier id '{}' during recovery",
                record.spawn_id
            )));
        }
    }

    for record in sorted_carriers {
        let exact_projection = event_by_spawn_id
            .get(&record.spawn_id)
            .map(|index| &projections[*index]);
        if let Some(projection) = exact_projection
            && (projection.event.agent_identity.as_str() != record.agent_identity
                || projection.event.generation.get() != record.generation)
        {
            return Err(MobError::Internal(format!(
                "placed spawn_id={} is bound to carrier tuple {}:{} but event tuple is {}:{}",
                record.spawn_id,
                record.agent_identity,
                record.generation,
                projection.event.agent_identity,
                projection.event.generation.get()
            )));
        }
        let exact_key = (record.agent_identity.clone(), record.generation);
        if let Some(projection) = exact_projection
            && retire_indices.get(&exact_key).is_some_and(|indices| {
                indices
                    .iter()
                    .any(|retire| *retire < projection.event_index)
            })
        {
            return Err(MobError::Internal(format!(
                "placed MemberSpawned spawn_id={} resurrects retired identity '{}' generation={}",
                record.spawn_id, record.agent_identity, record.generation
            )));
        }
        let any_projectable_exact_tuple = projections.iter().any(|projection| {
            projection.event.agent_identity.as_str() == record.agent_identity
                && projection.event.generation.get() == record.generation
                && projection.event.bridge_member_ref().is_some()
        });
        let current_projectable_same_identity = projections
            .iter()
            .filter(|projection| {
                projection.current_for_exact_generation
                    && projection.event.agent_identity.as_str() == record.agent_identity
                    && projection.event.bridge_member_ref().is_some()
            })
            .collect::<Vec<_>>();
        let terminal_retirement = if let Some(projection) = exact_projection {
            retire_indices.get(&exact_key).is_some_and(|indices| {
                indices
                    .iter()
                    .any(|retire| *retire > projection.event_index)
            })
        } else {
            false
        };

        let disposition = match &record.phase {
            crate::store::PlacedSpawnCarrierPhase::Pending => {
                // Event-before-carrier-commit is a phantom membership.  Even a
                // later retirement cannot turn a never-committed attempt into
                // valid history, and an untagged exact-tuple projection is not
                // sufficient to prove a different attempt.
                if exact_projection.is_some() || any_projectable_exact_tuple {
                    return Err(MobError::Internal(format!(
                        "Pending placed carrier spawn_id={} identity={} generation={} has a projectable MemberSpawned event",
                        record.spawn_id, record.agent_identity, record.generation
                    )));
                }
                PlacedCarrierRecoveryDisposition::PendingCleanup
            }
            crate::store::PlacedSpawnCarrierPhase::Committed(_) => {
                if exact_projection.is_none() && retirement_started_keys.contains(&exact_key) {
                    return Err(MobError::Internal(format!(
                        "committed placed carrier spawn_id={} has MemberRetirementStarted but no exact placed MemberSpawned link",
                        record.spawn_id
                    )));
                }
                if exact_projection.is_none() && retire_indices.contains_key(&exact_key) {
                    return Err(MobError::Internal(format!(
                        "committed placed carrier spawn_id={} has a same-generation retirement but no exact placed MemberSpawned link",
                        record.spawn_id
                    )));
                }
                if let Some(projection) = exact_projection {
                    validate_committed_placed_spawn_projection(&record, &projection.event)?;
                }
                if terminal_retirement {
                    PlacedCarrierRecoveryDisposition::CommittedCleanup
                } else if let Some(projection) = exact_projection {
                    if !projection.current_for_exact_generation
                        || current_projectable_same_identity.len() != 1
                    {
                        return Err(MobError::Internal(format!(
                            "committed placed carrier spawn_id={} has conflicting current MemberSpawned projections for identity '{}'",
                            record.spawn_id, record.agent_identity
                        )));
                    }
                    plan.current_committed_event_keys.insert((
                        record.agent_identity.clone(),
                        record.generation,
                        record.spawn_id.clone(),
                    ));
                    PlacedCarrierRecoveryDisposition::CommittedCurrent
                } else {
                    if !current_projectable_same_identity.is_empty() {
                        return Err(MobError::Internal(format!(
                            "committed placed carrier spawn_id={} is missing its exact event but identity '{}' already has a current projectable MemberSpawned",
                            record.spawn_id, record.agent_identity
                        )));
                    }
                    repairs.push(repaired_placed_spawn_event(mob_id, &record)?);
                    PlacedCarrierRecoveryDisposition::CommittedCurrent
                }
            }
        };
        let identity_entry =
            exact_projection.and_then(|projection| projection.event.identity_entry());
        let instruction_lineage_root = exact_projection
            .and_then(|projection| projection.event.instruction_lineage_root().cloned());
        plan.entries.push(PlacedCarrierRecoveryEntry {
            record,
            disposition,
            identity_entry,
            instruction_lineage_root,
        });
    }

    for projection in &projections {
        let Some(spawn_id) = projection.event.placed_spawn_id() else {
            continue;
        };
        if projection.current_for_exact_generation && !carrier_spawn_ids.contains(spawn_id) {
            return Err(MobError::Internal(format!(
                "current placed MemberSpawned spawn_id={} identity={} generation={} has no exact carrier",
                spawn_id,
                projection.event.agent_identity,
                projection.event.generation.get()
            )));
        }
    }

    plan.next_carrier_fence_token = max_carrier_fence.checked_add(1).unwrap_or(0);
    Ok((plan, repairs))
}

#[cfg(feature = "runtime-adapter")]
fn validate_placed_carrier_owner_bindings(
    authority: &crate::machines::mob_machine::MobMachineAuthority,
    plan: &PlacedCarrierRecoveryPlan,
) -> Result<(), MobError> {
    let recovered_owner = authority.state().owner_bridge_session_id.as_ref();
    for entry in &plan.entries {
        if recovered_owner
            .is_none_or(|owner| owner.0 != entry.record.operation_owner_session_id.to_string())
        {
            return Err(MobError::Internal(format!(
                "placed carrier spawn_id={} operation owner '{}' does not match recovered owner bridge {:?}",
                entry.record.spawn_id,
                entry.record.operation_owner_session_id,
                recovered_owner.map(|owner| owner.0.as_str())
            )));
        }
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
fn validate_placed_spawn_repair_prerequisites(
    authority: &crate::machines::mob_machine::MobMachineAuthority,
    plan: &PlacedCarrierRecoveryPlan,
) -> Result<(), MobError> {
    validate_placed_carrier_owner_bindings(authority, plan)?;
    if !plan
        .entries
        .iter()
        .any(|entry| entry.disposition == PlacedCarrierRecoveryDisposition::CommittedCurrent)
    {
        return Ok(());
    }
    let Some(recovered_owner) = authority.state().owner_bridge_session_id.as_ref() else {
        return Err(MobError::Internal(
            "cannot repair a committed placed MemberSpawned event before owner bridge authority is recovered"
                .to_string(),
        ));
    };
    for entry in &plan.entries {
        if entry.disposition != PlacedCarrierRecoveryDisposition::CommittedCurrent {
            continue;
        }
        if recovered_owner.0 != entry.record.operation_owner_session_id.to_string() {
            return Err(MobError::Internal(format!(
                "cannot repair committed placed MemberSpawned spawn_id={}: carrier operation owner '{}' does not match recovered owner bridge '{}'",
                entry.record.spawn_id, entry.record.operation_owner_session_id, recovered_owner.0
            )));
        }
        // The logical committed member survives a revoked host binding. Its
        // carrier generation remains dormant until authenticated replacement
        // materialization/status promotes it through the exact CAS lane.
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
async fn prepare_placed_spawn_recovery(
    runtime_metadata: &Arc<dyn crate::store::MobRuntimeMetadataStore>,
    mob_id: &MobId,
    mob_events: &[crate::event::MobEvent],
) -> Result<(PlacedCarrierRecoveryPlan, Vec<NewMobEvent>), MobError> {
    // `list_placed_spawns` validates every decoded row.  The explicit
    // per-record validation in the classifier also protects test/future store
    // implementations from returning a row under the wrong mob partition.
    let carriers = runtime_metadata.list_placed_spawns(mob_id).await?;
    let initial_epoch_start = mob_events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
        .map_or(0, |position| position + 1);
    let destroy_storage_finalizing = mob_events[initial_epoch_start..]
        .iter()
        .any(|event| matches!(event.kind, MobEventKind::MobDestroyStorageFinalizing));
    if destroy_storage_finalizing && !carriers.is_empty() {
        return Err(MobError::Internal(format!(
            "cannot resume mob '{mob_id}': destroy storage finalization is durable but {} placed-spawn carrier(s) remain",
            carriers.len()
        )));
    }
    let epoch_start = mob_events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
        .map_or(0, |position| position + 1);
    classify_placed_spawn_recovery(mob_id, &mob_events[epoch_start..], &carriers)
}

/// How many seat rows a start of the mob would first write into its journal
/// from the placed-spawn carriers (a committed placed member whose seat row
/// a crash lost): the start's own classification
/// ([`prepare_placed_spawn_recovery`]), read and not applied. An error is
/// the one a start would stop on. A cold read of the stored roster asks
/// this, so that it never answers the journal's shorter roster as the
/// mob's.
#[cfg(feature = "runtime-adapter")]
pub(crate) async fn placed_seat_rows_a_start_would_repair(
    runtime_metadata: &Arc<dyn crate::store::MobRuntimeMetadataStore>,
    mob_id: &MobId,
    mob_events: &[crate::event::MobEvent],
) -> Result<usize, MobError> {
    let (_, repairs) = prepare_placed_spawn_recovery(runtime_metadata, mob_id, mob_events).await?;
    Ok(repairs.len())
}

#[cfg(feature = "runtime-adapter")]
fn validate_repaired_placed_spawn_machine_authority(
    authority: &crate::machines::mob_machine::MobMachineAuthority,
    entry: &PlacedCarrierRecoveryEntry,
) -> Result<(), MobError> {
    validate_placed_spawn_repair_prerequisites(
        authority,
        &PlacedCarrierRecoveryPlan {
            entries: vec![entry.clone()],
            ..PlacedCarrierRecoveryPlan::default()
        },
    )?;
    let identity = mob_dsl::AgentIdentity::from(entry.record.agent_identity.clone());
    let expected_spawn_id = mob_dsl::PlacedSpawnId(entry.record.spawn_id.to_string());
    let expected_operation_id = entry.record.provision_operation_id.to_string();
    let expected_owner = mob_dsl::SessionId(entry.record.operation_owner_session_id.to_string());
    let state = authority.state();
    if state.current_placed_spawn_ids.get(&identity) != Some(&expected_spawn_id)
        || state
            .current_placed_spawn_host_binding_generations
            .get(&identity)
            .copied()
            != Some(entry.record.host_binding_generation)
        || state
            .current_placed_spawn_provision_operation_ids
            .get(&identity)
            != Some(&expected_operation_id)
        || state
            .current_placed_spawn_operation_owner_session_ids
            .get(&identity)
            != Some(&expected_owner)
    {
        return Err(MobError::Internal(format!(
            "cannot repair committed placed MemberSpawned spawn_id={}: exact RecoverCommittedPlacedSpawn machine authority is absent",
            entry.record.spawn_id
        )));
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
#[allow(clippy::too_many_arguments)]
async fn commit_placed_spawn_event_repairs(
    event_store: &Arc<dyn crate::store::MobEventStore>,
    runtime_metadata: &Arc<dyn crate::store::MobRuntimeMetadataStore>,
    mob_id: &MobId,
    mob_events: &mut Vec<crate::event::MobEvent>,
    initial_plan: PlacedCarrierRecoveryPlan,
    repairs: Vec<NewMobEvent>,
    authority: &crate::machines::mob_machine::MobMachineAuthority,
    provisioner: &dyn MobProvisioner,
) -> Result<PlacedCarrierRecoveryPlan, MobError> {
    if repairs.is_empty() {
        return Ok(initial_plan);
    }

    // A repaired MemberSpawned is a new public durability claim.  The carrier
    // first has to survive exact MobMachine recovery, then the operation
    // registry must be Running under the carrier's pre-minted id and owner.
    // A real process restart may have lost the nonterminal registry row; the
    // provisioner reconstructs that SAME id/full tuple rather than discovering
    // or minting a replacement.
    let repair_spawn_ids = repairs
        .iter()
        .map(|repair| match &repair.kind {
            MobEventKind::MemberSpawned(spawned) => {
                spawned.placed_spawn_id().cloned().ok_or_else(|| {
                    MobError::Internal("placed-spawn repair lacks its private spawn id".to_string())
                })
            }
            _ => Err(MobError::Internal(
                "placed-spawn repair contains a non-MemberSpawned event".to_string(),
            )),
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    for spawn_id in &repair_spawn_ids {
        let entry = initial_plan
            .entries
            .iter()
            .find(|entry| &entry.record.spawn_id == spawn_id)
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "placed-spawn repair references unknown carrier spawn_id={spawn_id}"
                ))
            })?;
        if entry.disposition != PlacedCarrierRecoveryDisposition::CommittedCurrent {
            return Err(MobError::Internal(format!(
                "placed-spawn repair references non-current carrier spawn_id={spawn_id}"
            )));
        }
        validate_repaired_placed_spawn_machine_authority(authority, entry)?;
        let display_name = super::actor::render_member_comms_name(
            mob_id.as_str(),
            &entry.record.spec.profile_name,
            &entry.record.agent_identity,
        )?;
        provisioner
            .ensure_committed_placed_provision_operation(
                &entry.record.operation_owner_session_id,
                &entry.record.provision_operation_id,
                &display_name,
            )
            .await?;
    }

    // A repaired row is written from the carrier, which holds no fork
    // lineage root for operator instructions (the root lives on the row the
    // stop cut off, and in MobMachine, which this start rebuilds from the
    // rows). A repaired member that was seated as a helper fork is therefore
    // seated outside its fork family: no record written for the family's
    // first member and its forks reaches it. One warning names the members;
    // it carries no record body.
    let repaired_members: Vec<&str> = initial_plan
        .entries
        .iter()
        .filter(|entry| repair_spawn_ids.contains(&entry.record.spawn_id))
        .map(|entry| entry.record.agent_identity.as_str())
        .collect();
    tracing::warn!(
        mob_id = %mob_id,
        repaired = repaired_members.len(),
        members = ?repaired_members,
        "placed members were seated again from their spawn carriers after a stop in the middle \
         of their seat; a carrier holds no operator instruction fork lineage, so a member among \
         them that was seated as a fork is outside its fork family and is not selected by the \
         records written for that family's first member and its forks"
    );

    event_store.append_batch(repairs).await?;
    *mob_events = event_store
        .replay_all()
        .await?
        .into_iter()
        .filter(|event| event.mob_id == *mob_id)
        .collect();

    // Reload both sides and require deterministic convergence. Preserve the
    // original allocator seed, including its zero exhaustion sentinel,
    // because cleanup records may already have been deleted between
    // classification and this reload.
    let (mut reloaded_plan, second_repairs) =
        prepare_placed_spawn_recovery(runtime_metadata, mob_id, mob_events).await?;
    if !second_repairs.is_empty() {
        return Err(MobError::Internal(format!(
            "placed-spawn event repair for mob '{mob_id}' did not converge after reload"
        )));
    }
    reloaded_plan.next_carrier_fence_token = combine_recovered_fence_token_seeds(
        reloaded_plan.next_carrier_fence_token,
        initial_plan.next_carrier_fence_token,
    );
    Ok(reloaded_plan)
}

/// Replay MobMachine's unborn-seat fact from the journal row that records it
/// (`crate::event::SeatSessionRow`): the seat's row marks the session
/// unborn, the row of its creation marks it born. The member binding history
/// folds the same rows ([`crate::MemberBindingHistory::session_unborn`]).
fn recover_seat_session_row(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    row: crate::event::SeatSessionRow<'_>,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    apply_seeded_mob_signal(
        authority,
        mob_dsl::MobMachineSignal::RecoverMemberSeatSession {
            agent_identity: mob_dsl::AgentIdentity::from_domain(row.agent_identity),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(row.agent_runtime_id),
            unborn: row.unborn,
        },
        if row.unborn {
            "recover_member_seat_session_unborn"
        } else {
            "recover_member_seat_session_born"
        },
    )
}

/// The retirements an unlisted identity entry's start row records
/// ([`crate::MemberRetirementCause::Unlisted`]), by identity and generation.
fn unlisted_retirement_starts(events: &[crate::event::MobEvent]) -> BTreeSet<(String, u64)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                generation,
                ..
            } if event.kind.retirement_cause() == Some(crate::MemberRetirementCause::Unlisted) => {
                Some((agent_identity.as_str().to_string(), generation.get()))
            }
            _ => None,
        })
        .collect()
}

/// The incarnations, by identity and generation, whose member was hosted
/// elsewhere, as their `MemberSpawned` rows record: a placed spawn's member
/// (on its member host) or an externally bound member. The generic replay of
/// a retired incarnation restores no placement, so the replay of its
/// retirement passes this record (`hosted_incarnation`): MobMachine keeps its
/// identity entry hosted on its first use with no archived session, as the
/// live end of the retirement did.
fn hosted_incarnations(events: &[crate::event::MobEvent]) -> BTreeSet<(String, u64)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            MobEventKind::MemberSpawned(spawned)
                if spawned.placed_spawn_id().is_some()
                    || matches!(
                        spawned.bridge_member_ref(),
                        Some(crate::event::MemberRef::BackendPeer {
                            session_id: None,
                            ..
                        })
                    ) =>
            {
                Some((
                    spawned.agent_identity.as_str().to_string(),
                    spawned.generation.get(),
                ))
            }
            _ => None,
        })
        .collect()
}

/// The retirements a host's adoption took its identity's declared entry
/// over for, as their start rows record
/// ([`crate::MemberRetirementCause::HostAdopted`]), by identity and
/// generation.
fn host_adopted_retirement_starts(events: &[crate::event::MobEvent]) -> BTreeSet<(String, u64)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                generation,
                ..
            } if event.kind.retirement_cause()
                == Some(crate::MemberRetirementCause::HostAdopted) =>
            {
                Some((agent_identity.as_str().to_string(), generation.get()))
            }
            _ => None,
        })
        .collect()
}

/// Mark again, at replay, the Declared entry a host's adoption took over
/// while its member retired (`RecoverIdentityEntryAdopting`): the end of the
/// retirement then ends the entry, as it did live. Every such start row is
/// passed; MobMachine marks only the identity's seated incarnation of a
/// Declared entry.
fn recover_host_adopted_retirement_mark(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &AgentIdentity,
    agent_runtime_id: &AgentRuntimeId,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    apply_seeded_mob_signal(
        authority,
        mob_dsl::MobMachineSignal::RecoverIdentityEntryAdopting {
            agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
        },
        "recover_identity_entry_adopting",
    )
}

/// Mark again, at replay, the Declared entry whose member's retirement the
/// declared apply's seal started (`RecoverIdentityEntryRetiring`): the end of
/// the retirement then ends the entry, as it did live. Every unlisted start
/// row is passed; MobMachine marks only the identity's seated incarnation of
/// a Declared entry, and a row of another one (a retirement whose member a
/// later row already replaced, or whose entry it ended) takes its no-op arm.
fn recover_unlisted_retirement_mark(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    agent_identity: &AgentIdentity,
    agent_runtime_id: &AgentRuntimeId,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    apply_seeded_mob_signal(
        authority,
        mob_dsl::MobMachineSignal::RecoverIdentityEntryRetiring {
            agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
        },
        "recover_identity_entry_retiring",
    )
}

fn seed_mob_authority_sync_from_events(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &[crate::event::MobEvent],
    definition: &MobDefinition,
    defer_completed_phase: bool,
    committed_placed_recovery_keys: &BTreeSet<PlacedMemberRecoveryKey>,
) -> Result<(), MobError> {
    let mut endpoint_key_held = Vec::new();
    seed_mob_authority_sync_from_events_reporting(
        authority,
        events,
        definition,
        defer_completed_phase,
        committed_placed_recovery_keys,
        &mut endpoint_key_held,
    )
}

/// [`seed_mob_authority_sync_from_events`], reporting in `endpoint_key_held`
/// each member whose row's endpoint the replay did not restore because
/// another member holds its transport key. Such a member is recorded a
/// restore failure in `authority`; a later row of the journal may still
/// retire or replace it.
fn seed_mob_authority_sync_from_events_reporting(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &[crate::event::MobEvent],
    definition: &MobDefinition,
    defer_completed_phase: bool,
    committed_placed_recovery_keys: &BTreeSet<PlacedMemberRecoveryKey>,
    endpoint_key_held: &mut Vec<ReplayedEndpointKeyHeld>,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;

    let respawn_topology_ledger = respawn_topology_ledger(events)?;
    let unlisted_starts = unlisted_retirement_starts(events);
    let host_adopted_starts = host_adopted_retirement_starts(events);
    let hosted_incarnations = hosted_incarnations(events);

    for event in events {
        match &event.kind {
            MobEventKind::MobCreated { .. } => {}
            MobEventKind::MobDefinitionUpdated { epoch, .. } => {
                let current_epoch = authority.state().definition_epoch;
                if *epoch <= current_epoch {
                    continue;
                }
                let next_epoch = current_epoch.checked_add(1).ok_or_else(|| {
                    MobError::Internal(format!(
                        "mob definition epoch is exhausted at {current_epoch}"
                    ))
                })?;
                if next_epoch != *epoch {
                    return Err(MobError::Internal(format!(
                        "recovered mob definition epoch sequence is invalid: current {current_epoch}, event {epoch}"
                    )));
                }
                apply_seeded_mob_input(
                    authority,
                    mob_dsl::MobMachineInput::AdvanceDefinitionEpoch {
                        expected_epoch: current_epoch,
                        next_epoch: *epoch,
                    },
                    "recover_mob_definition_epoch",
                )?;
            }
            MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id,
                destroy_on_owner_archive,
                implicit_delegation_mob,
            } => {
                recover_owner_bridge_session_authority(
                    authority,
                    bridge_session_id,
                    *destroy_on_owner_archive,
                    *implicit_delegation_mob,
                    "recover_owner_bridge_session",
                )?;
            }
            MobEventKind::MobCompleted => {
                if !defer_completed_phase {
                    if authority.state().placed_completion_lifecycle_intent
                        != Some(mob_dsl::PlacedCompletionLifecycleIntentKind::Complete)
                    {
                        apply_seeded_mob_input(
                            authority,
                            mob_dsl::MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                                intent: mob_dsl::PlacedCompletionLifecycleIntentKind::Complete,
                            },
                            "recover_legacy_mob_completed_quiesce",
                        )?;
                    }
                    apply_seeded_mob_input(
                        authority,
                        mob_dsl::MobMachineInput::Complete,
                        "recover_mob_completed",
                    )?;
                }
            }
            MobEventKind::MobDestroying => {
                if authority.state().placed_completion_lifecycle_intent
                    != Some(mob_dsl::PlacedCompletionLifecycleIntentKind::Destroy)
                {
                    apply_seeded_mob_input(
                        authority,
                        mob_dsl::MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                            intent: mob_dsl::PlacedCompletionLifecycleIntentKind::Destroy,
                        },
                        "recover_legacy_destroy_admitted_quiesce",
                    )?;
                }
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::AdmitDestroyCleanup,
                    "recover_destroy_admitted",
                )?;
            }
            MobEventKind::MobDestroyStorageFinalizing => {
                if authority.state().placed_completion_lifecycle_intent
                    != Some(mob_dsl::PlacedCompletionLifecycleIntentKind::Destroy)
                {
                    apply_seeded_mob_input(
                        authority,
                        mob_dsl::MobMachineInput::BeginPlacedCompletionLifecycleQuiesce {
                            intent: mob_dsl::PlacedCompletionLifecycleIntentKind::Destroy,
                        },
                        "recover_legacy_destroy_finalizing_quiesce",
                    )?;
                }
                if !authority.state().destroy_admitted {
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::AdmitDestroyCleanup,
                        "recover_destroy_finalizing_admission",
                    )?;
                }
                apply_seeded_mob_input(
                    authority,
                    mob_dsl::MobMachineInput::Destroy,
                    "recover_destroy_storage_finalizing",
                )?;
            }
            MobEventKind::MobReset => {}
            // Completion custody recovery replays these after every exact
            // Record/cancel/resolved chain has been reconstructed. Applying
            // Begin here would close the fresh-Record recovery gate too soon.
            MobEventKind::PlacedCompletionLifecycleQuiesceStarted { .. }
            | MobEventKind::PlacedCompletionLifecycleQuiesceEnded { .. }
            | MobEventKind::MobStopped => {}
            MobEventKind::MemberSpawned(member_spawned) => {
                let recovery_key = member_spawned.placed_spawn_id().map(|spawn_id| {
                    (
                        member_spawned.agent_identity.as_str().to_string(),
                        member_spawned.generation.get(),
                        spawn_id.clone(),
                    )
                });
                if recovery_key
                    .as_ref()
                    .is_some_and(|key| committed_placed_recovery_keys.contains(key))
                {
                    // A committed placed-spec record is the one cold-recovery
                    // owner for the current remote incarnation's membership,
                    // session, peer endpoint, and placement. Replaying this
                    // event first would install generic membership and make
                    // the exact remote spawn ladder reject its own durable
                    // carrier. The key is incarnation-scoped so older
                    // generations still replay and retain history.
                    //
                    // The live membership commit cleared the identity's
                    // kickoff at this point of the history, so clear it here
                    // too: the incarnation the carrier installs must not
                    // surface a predecessor's replayed kickoff. Its own
                    // kickoff updates follow this event and still replay.
                    apply_seeded_mob_input(
                        authority,
                        mob_dsl::MobMachineInput::KickoffClear {
                            member_id: mob_dsl::AgentIdentity::from_domain(
                                &member_spawned.agent_identity,
                            ),
                        },
                        "recover_placed_member_spawned_kickoff_clear",
                    )?;
                    continue;
                }
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRosterMember {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(
                            &member_spawned.agent_identity,
                        ),
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                            &member_spawned.agent_runtime_id,
                        ),
                        fence_token: mob_dsl::FenceToken::from_domain(member_spawned.fence_token),
                        generation: mob_dsl::Generation::from_domain(
                            member_spawned.agent_runtime_id.generation,
                        ),
                        profile_name: member_spawned.role.as_str().to_string(),
                        runtime_mode: mob_dsl::SpawnPolicyRuntimeMode::from(
                            member_spawned.runtime_mode,
                        ),
                        external_addressable: inline_external_addressable(
                            definition,
                            &member_spawned.role,
                        ),
                    },
                    "recover_member_spawned",
                )?;
                // A member exempt from the definition's wiring rules: no seat,
                // spawn or rotation after the restart wires it by them. The
                // replay records it before the boot plan is sealed, the one
                // place MobMachine takes the exemption apart from a seat's
                // own input.
                if member_spawned.definition_wiring.is_exempt() {
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::ExemptMemberFromDefinitionWiring {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(
                                &member_spawned.agent_identity,
                            ),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                &member_spawned.agent_runtime_id,
                            ),
                        },
                        "recover_member_definition_wiring_exempt",
                    )?;
                }
                // A member whose lineage runs under a host's tool dispatch
                // admission: its row persists the record its seat made, and
                // the replay records this incarnation in MobMachine again
                // before the boot plan is sealed, so every build of it after
                // the restart reads the record. A row without it (an earlier
                // release wrote none) records nothing.
                if member_spawned.dispatch_admission_lineage() {
                    apply_seeded_mob_input(
                        authority,
                        mob_dsl::MobMachineInput::RecordMemberDispatchAdmissionLineage {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(
                                &member_spawned.agent_identity,
                            ),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                &member_spawned.agent_runtime_id,
                            ),
                        },
                        "recover_member_dispatch_admission_lineage",
                    )?;
                }
                // A fork-derived member: its row stores its fork lineage
                // root for operator instructions (the root its seat
                // recorded, or the entry MobMachine held for the identity
                // at a later seat of the same fork), and the replay records
                // it again here, directly after the row seated the member
                // and before the next journal row, so the records written
                // for that root and its forks select the member after the
                // restart as before it. A row without it (a member that is
                // not fork-derived, or an earlier release's row) records
                // nothing.
                if let Some(root) = member_spawned.instruction_lineage_root() {
                    recover_member_instruction_lineage(
                        authority,
                        &member_spawned.agent_identity,
                        root,
                        "recover_member_instruction_lineage",
                    );
                }
                // The member of an identity entry: its row records the
                // entry's origin, and the replay records the entry again
                // before the boot plan is sealed.
                if let Some(origin) = member_spawned.identity_entry() {
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::RecoverIdentityEntry {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(
                                &member_spawned.agent_identity,
                            ),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                &member_spawned.agent_runtime_id,
                            ),
                            origin: origin.to_machine(),
                        },
                        "recover_member_identity_entry",
                    )?;
                }
                // A row whose origin token this build does not know (a later
                // release wrote it) reserves the name as unreadable: nothing
                // acts on it, and it is never replayed as a worker's.
                if member_spawned.unknown_identity_entry().is_some() {
                    super::created_identity::reserve_unknown_origin_name(
                        authority,
                        &member_spawned.agent_identity,
                    )?;
                }
                if member_spawned.placed_spawn_id().is_none()
                    && let Some(member_peer_endpoint) = member_spawned.member_peer_endpoint()
                {
                    // The endpoint is bound to this exact MemberSpawned
                    // generation/fence/runtime tuple in the lifecycle journal.
                    // Restore local and peer-only MobMachine endpoint authority
                    // before any wiring reconciliation; a broken session may
                    // have no live comms or surviving trust projection to
                    // rediscover it. Placed endpoints stay carrier-owned and
                    // are recovered only by the exact placed-spawn ladder.
                    let peer_endpoint = mob_dsl::MemberPeerEndpoint::from(member_peer_endpoint);
                    let dsl_identity =
                        mob_dsl::AgentIdentity::from_domain(&member_spawned.agent_identity);
                    let restored = apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::RecoverSpawnedMemberPeerEndpoint {
                            agent_identity: dsl_identity.clone(),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                &member_spawned.agent_runtime_id,
                            ),
                            fence_token: mob_dsl::FenceToken::from_domain(
                                member_spawned.fence_token,
                            ),
                            generation: mob_dsl::Generation::from_domain(member_spawned.generation),
                            peer_endpoint: peer_endpoint.clone(),
                        },
                        "recover_member_spawned_peer_endpoint",
                    );
                    if let Err(error) = restored {
                        // One refusal does not fail the replay: the row's
                        // endpoint carries the transport key another member
                        // holds. A release that judged the endpoint after
                        // writing the row left such a row behind, with no
                        // terminal row. The member is replayed as the live
                        // machine last held it, a member with no endpoint,
                        // and recorded a restore failure, so it is listed
                        // broken and is never woken; the key's holder keeps
                        // its endpoint. Every other refusal fails the replay.
                        // Which of two such members keeps the key is the
                        // journal's order: on a journal written before the
                        // endpoint was judged ahead of the row, the member
                        // the replay keeps is the one whose row comes first.
                        // The replay asks who holds the key, not why
                        // MobMachine refused: a row refused for a second
                        // reason too is recorded the same failure while a
                        // holder exists.
                        let Some(holder) = member_endpoint_key_holder(
                            authority.state(),
                            &dsl_identity,
                            &peer_endpoint,
                        ) else {
                            return Err(error);
                        };
                        let reason =
                            member_endpoint_key_held_reason(&member_spawned.agent_identity);
                        apply_seeded_mob_signal(
                            authority,
                            mob_dsl::MobMachineSignal::RecoverMemberRestoreFailure {
                                agent_identity: dsl_identity,
                                reason: reason.clone(),
                            },
                            "recover_member_spawned_peer_endpoint_key_held",
                        )?;
                        endpoint_key_held.push(ReplayedEndpointKeyHeld {
                            agent_identity: member_spawned.agent_identity.clone(),
                            agent_runtime_id: member_spawned.agent_runtime_id.clone(),
                            holder,
                            peer_id: peer_endpoint.peer_id.0.clone(),
                            reason,
                        });
                    }
                }
                if let Some(bridge_session_id) = member_spawned
                    .bridge_member_ref
                    .as_ref()
                    .and_then(crate::event::MemberRef::bridge_session_id)
                {
                    apply_seeded_member_session_binding(
                        authority,
                        &member_spawned.agent_identity,
                        &member_spawned.agent_runtime_id,
                        bridge_session_id,
                        "recover_member_session_binding",
                    )?;
                }
                // Row #314: recover the machine-owned external-member rebind
                // capability from the persisted bridge_member_ref bootstrap
                // proof (preserved by `sanitized_member_ref`).
                let rebind_capability = member_spawned
                    .bridge_member_ref
                    .as_ref()
                    .map(super::actor::external_member_rebind_capability_from_member_ref)
                    .unwrap_or(mob_dsl::ExternalMemberRebindCapability::Unavailable);
                apply_seeded_mob_input(
                    authority,
                    mob_dsl::MobMachineInput::SetExternalMemberRebindCapability {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(
                            &member_spawned.agent_identity,
                        ),
                        capability: rebind_capability,
                    },
                    "recover_member_external_rebind_capability",
                )?;
                // A seat that created nothing: the member's session is
                // unborn until its first wake creates it, whose own row
                // (below) clears the fact durably.
                if let Some(row) = event.kind.seat_session_row() {
                    recover_seat_session_row(authority, row)?;
                }
            }
            MobEventKind::MemberReset {
                agent_identity,
                previous_generation,
                new_generation,
                fence_token,
                agent_runtime_id,
                ..
            } => {
                if &agent_runtime_id.identity != agent_identity {
                    return Err(MobError::Internal(format!(
                        "stored MemberReset identity '{}' does not match runtime identity '{}'",
                        agent_identity, agent_runtime_id.identity
                    )));
                }
                if *new_generation != agent_runtime_id.generation {
                    return Err(MobError::Internal(format!(
                        "stored MemberReset new generation '{}' does not match runtime generation '{}' for '{}'",
                        new_generation, agent_runtime_id.generation, agent_identity
                    )));
                }
                // A reset generation ascends from the previous one. It is the
                // exact successor unless a store's earlier restart reused a
                // generation; the mint then goes above the high-water, and
                // the machine replay accepts that gap.
                if *new_generation <= *previous_generation {
                    return Err(MobError::Internal(format!(
                        "stored MemberReset generation '{new_generation}' does not ascend from '{previous_generation}' for '{agent_identity}'"
                    )));
                }
                let previous_agent_runtime_id =
                    AgentRuntimeId::new(agent_identity.clone(), *previous_generation);
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRosterMemberReset {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                        previous_agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                            &previous_agent_runtime_id,
                        ),
                        previous_generation: mob_dsl::Generation::from_domain(*previous_generation),
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
                        fence_token: mob_dsl::FenceToken::from_domain(*fence_token),
                        generation: mob_dsl::Generation::from_domain(*new_generation),
                    },
                    "recover_member_reset",
                )?;
            }
            MobEventKind::MemberSessionBindingRecovered(recovered) => {
                let Some(bridge_session_id) = recovered.bridge_session_id() else {
                    return Err(MobError::Internal(format!(
                        "stored member-session binding recovery event for '{}' is missing bridge_session_id",
                        recovered.agent_identity
                    )));
                };
                apply_seeded_member_session_binding(
                    authority,
                    &recovered.agent_identity,
                    &recovered.agent_runtime_id,
                    bridge_session_id,
                    "recover_member_session_binding_recovered",
                )?;
                if let Some(member_peer_endpoint) = recovered.member_peer_endpoint.as_ref() {
                    // This endpoint is authorized by the durable session-head
                    // recovery for the exact runtime/session binding above.
                    // Unlike an uncorrelated live observation, it may replace
                    // the spawn endpoint without weakening mismatch checks.
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::RecoverMemberPeerEndpoint {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(
                                &recovered.agent_identity,
                            ),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                &recovered.agent_runtime_id,
                            ),
                            bridge_session_id: mob_dsl::SessionId::from_domain(bridge_session_id),
                            peer_endpoint: mob_dsl::MemberPeerEndpoint::from(member_peer_endpoint),
                        },
                        "recover_member_session_binding_peer_endpoint",
                    )?;
                }
                // The first wake of a seated member created its session
                // under this binding: the unborn fact clears durably, so a
                // session lost later is never recreated empty.
                if let Some(row) = event.kind.seat_session_row() {
                    recover_seat_session_row(authority, row)?;
                }
                // The adoption of a legacy member as an identity entry: its
                // row carries the member's binding unchanged, with the
                // entry's origin, and the replay records the entry again.
                if let Some(origin) = recovered.identity_entry() {
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::RecoverIdentityEntry {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(
                                &recovered.agent_identity,
                            ),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                &recovered.agent_runtime_id,
                            ),
                            origin: origin.to_machine(),
                        },
                        "recover_adopted_identity_entry",
                    )?;
                }
                if recovered.unknown_identity_entry().is_some() {
                    super::created_identity::reserve_unknown_origin_name(
                        authority,
                        &recovered.agent_identity,
                    )?;
                }
            }
            // Retirement start is deliberately replayed in a second pass.
            // A placed member's exact session, endpoint, and placement facts
            // live in the committed host-placement carrier, which is restored
            // only after this general lifecycle pass. Applying Retiring here
            // would therefore either reject a truthful placed Started event
            // or weaken the signal's exact-carrier guards.
            MobEventKind::MemberRetirementStarted { .. } => {}
            MobEventKind::MemberRetired {
                agent_identity,
                generation,
                session_archived,
                facts,
                ..
            } => {
                let agent_runtime_id = AgentRuntimeId::new(agent_identity.clone(), *generation);
                let key = (agent_identity.as_str().to_string(), generation.get());
                let preserve_machine_topology = respawn_topology_ledger
                    .effective_preservation
                    .get(&key)
                    .copied()
                    .unwrap_or(false);
                let preservation_started = respawn_topology_ledger
                    .starts
                    .get(&key)
                    .is_some_and(|start| start.preserve_machine_topology);
                // The end of an unlisted retirement ends its entry: the
                // start row's cause marks the entry before the end replays.
                if unlisted_starts.contains(&key) {
                    recover_unlisted_retirement_mark(authority, agent_identity, &agent_runtime_id)?;
                }
                // So does the end of a retirement a host's adoption took the
                // entry over for.
                if host_adopted_starts.contains(&key) {
                    recover_host_adopted_retirement_mark(
                        authority,
                        agent_identity,
                        &agent_runtime_id,
                    )?;
                }
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRosterMemberRetired {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&agent_runtime_id),
                        generation: mob_dsl::Generation::from_domain(*generation),
                        preserve_machine_topology,
                        preservation_started,
                        session_archived: *session_archived,
                        hosted_incarnation: hosted_incarnations.contains(&key),
                    },
                    "recover_member_retired",
                )?;
                // A retirement whose end ended its identity moved the
                // identity's life marker; its replay moves it again.
                if facts.identity_ended {
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::EndIdentityLife {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                        },
                        "recover_identity_life_end",
                    )?;
                }
            }
            MobEventKind::MemberKickoffUpdated { member, kickoff } => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverMemberKickoff {
                        member_id: mob_dsl::AgentIdentity::from_domain(member),
                        phase: dsl_kickoff_phase(kickoff.phase),
                        error: kickoff.error.clone(),
                    },
                    "recover_member_kickoff",
                )?;
                if let Some(objective_id) = kickoff.objective_id {
                    if authority.state().implicit_delegation_mob
                        && let Some(owner_session_id) =
                            authority.state().owner_bridge_session_id.as_ref()
                    {
                        let owner_session_id = SessionId::parse(&owner_session_id.0).map_err(
                            |error| {
                                MobError::Internal(format!(
                                    "implicit delegation recovery has invalid owner bridge session '{}': {error}",
                                    owner_session_id.0
                                ))
                            },
                        )?;
                        let owner_identity =
                            AgentIdentity::objective_lead_for_session(&owner_session_id);
                        apply_seeded_mob_input(
                            authority,
                            mob_dsl::MobMachineInput::BindObjectiveOwner {
                                owner_id: mob_dsl::AgentIdentity::from_domain(&owner_identity),
                                objective_id: objective_id.to_string(),
                            },
                            "recover_implicit_objective_owner",
                        )?;
                    }
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::RecoverObjectiveBinding {
                            member_id: mob_dsl::AgentIdentity::from_domain(member),
                            objective_id: objective_id.to_string(),
                        },
                        "recover_objective_binding",
                    )?;
                }
            }
            MobEventKind::ObjectiveOwnerBound {
                owner,
                objective_id,
            } => {
                apply_seeded_mob_input(
                    authority,
                    mob_dsl::MobMachineInput::BindObjectiveOwner {
                        owner_id: mob_dsl::AgentIdentity::from_domain(owner),
                        objective_id: objective_id.to_string(),
                    },
                    "recover_objective_owner",
                )?;
            }
            MobEventKind::ObjectiveConcluded {
                member,
                objective_id,
                outcome,
            } => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverObjectiveConclusion {
                        member_id: mob_dsl::AgentIdentity::from_domain(member),
                        objective_id: objective_id.to_string(),
                        outcome: outcome.clone(),
                    },
                    "recover_objective_conclusion",
                )?;
            }
            MobEventKind::MembersWired { a, b } => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRosterWiring {
                        edge: dsl_wiring_edge(a, b),
                    },
                    "recover_members_wired",
                )?;
            }
            MobEventKind::MembersWiredBatch { edges } => {
                for edge in edges {
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::RecoverRosterWiring {
                            edge: dsl_wiring_edge(&edge.a, &edge.b),
                        },
                        "recover_members_wired_batch",
                    )?;
                }
            }
            MobEventKind::MembersUnwired { a, b } => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRosterUnwire {
                        edge: dsl_wiring_edge(a, b),
                    },
                    "recover_members_unwired",
                )?;
            }
            MobEventKind::ExternalPeerWired { local, spec } => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverExternalPeerWiring {
                        key: dsl_external_peer_key(local, &spec.name),
                        edge: mob_dsl::ExternalPeerEdge::new(
                            mob_dsl::AgentIdentity::from_domain(local),
                            mob_dsl::ExternalPeerEndpoint::from(spec),
                        ),
                    },
                    "recover_external_peer_wired",
                )?;
            }
            MobEventKind::ExternalPeerUnwired { local, peer_name } => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverExternalPeerUnwire {
                        key: dsl_external_peer_key(local, peer_name),
                    },
                    "recover_external_peer_unwired",
                )?;
            }
            // Operator instructions: a committed record owes its members at
            // its generation, as the live write did, and a delivery wave's
            // records close the obligations they closed, for the session
            // each member is bound to at this point of the replay.
            MobEventKind::OperatorInstructionCommitted(committed) => {
                apply_seeded_mob_signal(
                    authority,
                    super::operator_instruction_delivery::recover_operator_instruction_signal(
                        committed,
                    ),
                    "recover_operator_instruction",
                )?;
            }
            MobEventKind::MemberInstructionTargetsRecorded(recorded) => {
                let signals =
                    super::operator_instruction_delivery::recover_member_instruction_target_signals(
                        authority.state(),
                        recorded,
                    );
                for signal in signals {
                    apply_seeded_mob_signal(
                        authority,
                        signal,
                        "recover_member_instruction_target",
                    )?;
                }
            }
            _ => {}
        }
    }
    seed_mob_definition_spawn_policy(authority, definition, "recover_definition_spawn_policy")?;
    Ok(())
}

fn recover_definition_epoch_from_history(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &[crate::event::MobEvent],
) -> Result<(), MobError> {
    for event in events {
        if let MobEventKind::MobDefinitionUpdated { epoch, .. } = &event.kind {
            let current_epoch = authority.state().definition_epoch;
            let next_epoch = current_epoch.checked_add(1).ok_or_else(|| {
                MobError::Internal(format!(
                    "mob definition epoch is exhausted at {current_epoch}"
                ))
            })?;
            if *epoch != next_epoch {
                return Err(MobError::Internal(format!(
                    "recovered mob definition epoch sequence is invalid: expected {next_epoch}, found {epoch}"
                )));
            }
            apply_seeded_mob_input(
                authority,
                mob_dsl::MobMachineInput::AdvanceDefinitionEpoch {
                    expected_epoch: current_epoch,
                    next_epoch,
                },
                "recover_mob_definition_epoch_history",
            )?;
        }
    }
    Ok(())
}

pub(crate) fn recover_definition_epoch_authority(
    events: &[crate::event::MobEvent],
    definition: &MobDefinition,
) -> Result<crate::machines::mob_machine::MobMachineAuthority, MobError> {
    let epoch_start = events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
        .map_or(0, |position| position + 1);
    let mut authority = seed_mob_authority();
    seed_mob_definition_spawn_policy(
        &mut authority,
        definition,
        "recover_definition_epoch_spawn_policy",
    )?;
    recover_definition_epoch_from_history(&mut authority, events)?;
    seed_mob_authority_sync_from_events(
        &mut authority,
        &events[epoch_start..],
        definition,
        false,
        &BTreeSet::new(),
    )?;
    Ok(authority)
}

/// Recover the exact respawn-topology intent carried by each retirement
/// incarnation. The carrier is immutable once durable: byte-for-byte duplicate
/// starts are tolerated for legacy retry compatibility, but a second start
/// that changes any field (especially the preservation bit) is corrupt rather
/// than a last-write-wins upgrade.
#[derive(Clone)]
struct RespawnTopologyStart {
    agent_identity: AgentIdentity,
    agent_runtime_id: AgentRuntimeId,
    generation: crate::ids::Generation,
    preserve_machine_topology: bool,
    cursor: u64,
    kind: MobEventKind,
}

struct RespawnTopologyLedger {
    starts: BTreeMap<(String, u64), RespawnTopologyStart>,
    effective_preservation: BTreeMap<(String, u64), bool>,
    active_abandonments: BTreeMap<(String, u64), (AgentRuntimeId, crate::ids::FenceToken, u64)>,
    spawned: BTreeMap<(String, u64), (AgentRuntimeId, crate::ids::FenceToken, u64)>,
}

/// The highest member generation each identity has had in this mob's whole
/// history, every reset epoch included. Resume seeds the MobMachine from the
/// events after the last `MobReset` only, so it recovers this high-water
/// separately (see [`recover_identity_generation_highwaters`]): minting reads
/// it, and an identity re-spawned after a reset and a restart never reuses a
/// pre-reset generation.
///
/// The match names every [`MobEventKind`] and has no wildcard arm, so a new
/// kind fails to compile until it is classified here. Host binding
/// generations (`RemoteHost*`) are a different counter and contribute nothing.
pub(crate) fn identity_generation_highwaters(
    events: &[crate::event::MobEvent],
) -> BTreeMap<crate::ids::AgentIdentity, crate::ids::Generation> {
    let mut highwaters = BTreeMap::<crate::ids::AgentIdentity, crate::ids::Generation>::new();
    let mut note = |identity: &crate::ids::AgentIdentity, generation: crate::ids::Generation| {
        highwaters
            .entry(identity.clone())
            .and_modify(|current| *current = (*current).max(generation))
            .or_insert(generation);
    };
    for event in events {
        match &event.kind {
            MobEventKind::MemberSpawned(spawned) => {
                note(&spawned.agent_identity, spawned.generation);
                note(
                    &spawned.agent_runtime_id.identity,
                    spawned.agent_runtime_id.generation,
                );
            }
            MobEventKind::MemberSessionBindingRecovered(recovered) => {
                note(
                    &recovered.agent_runtime_id.identity,
                    recovered.agent_runtime_id.generation,
                );
            }
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                agent_runtime_id,
                generation,
                ..
            } => {
                note(agent_identity, *generation);
                note(&agent_runtime_id.identity, agent_runtime_id.generation);
            }
            MobEventKind::RemoteMemberRuntimeRetired {
                agent_identity,
                agent_runtime_id,
                generation,
                ..
            }
            | MobEventKind::RemoteMemberSupervisorRevoked {
                agent_identity,
                agent_runtime_id,
                generation,
                ..
            } => {
                note(agent_identity, *generation);
                note(&agent_runtime_id.identity, agent_runtime_id.generation);
            }
            MobEventKind::MemberRetired {
                agent_identity,
                generation,
                ..
            }
            | MobEventKind::RemoteMemberReleaseConfirmed {
                agent_identity,
                generation,
                ..
            } => note(agent_identity, *generation),
            MobEventKind::RespawnTopologyAbandoned {
                agent_identity,
                generation,
                agent_runtime_id,
                ..
            } => {
                note(agent_identity, *generation);
                if let Some(agent_runtime_id) = agent_runtime_id {
                    note(&agent_runtime_id.identity, agent_runtime_id.generation);
                }
            }
            MobEventKind::MemberReset {
                agent_identity,
                previous_generation,
                new_generation,
                agent_runtime_id,
                ..
            } => {
                note(agent_identity, *previous_generation);
                note(agent_identity, *new_generation);
                note(&agent_runtime_id.identity, agent_runtime_id.generation);
            }
            MobEventKind::StepDispatched { target, .. } => {
                note(&target.identity, target.generation);
            }
            MobEventKind::StepTargetCompleted {
                target,
                remote_turn_obligation,
                ..
            }
            | MobEventKind::StepTargetFailed {
                target,
                remote_turn_obligation,
                ..
            } => {
                note(&target.identity, target.generation);
                if let Some(obligation) = remote_turn_obligation {
                    note(&obligation.agent_identity, obligation.generation);
                }
            }
            MobEventKind::RemoteTurnObligationRecorded { obligation }
            | MobEventKind::RemoteTurnOutcomeResolved { obligation }
            | MobEventKind::RemoteTurnOutcomeAcknowledged { obligation }
            | MobEventKind::RemoteTurnOutcomeDisposed { obligation } => {
                note(&obligation.agent_identity, obligation.generation);
            }
            MobEventKind::PlacedCompletionObligationRecorded { obligation }
            | MobEventKind::PlacedCompletionCancellationRequested { obligation }
            | MobEventKind::PlacedCompletionOutcomeResolved { obligation, .. }
            | MobEventKind::PlacedCompletionOutcomeClosed { obligation, .. }
            | MobEventKind::PlacedCompletionOutcomeAcknowledged { obligation }
            | MobEventKind::PlacedCompletionOutcomeDisposed { obligation } => {
                note(&obligation.agent_identity, obligation.generation);
            }
            MobEventKind::PlacedKickoffObligationRecorded { obligation }
            | MobEventKind::PlacedKickoffOutcomeResolved { obligation, .. }
            | MobEventKind::PlacedKickoffRejectedNoEffect { obligation, .. }
            | MobEventKind::PlacedKickoffOutcomeAcknowledged { obligation }
            | MobEventKind::PlacedKickoffOutcomeDisposed { obligation } => {
                note(&obligation.agent_identity, obligation.generation);
            }
            MobEventKind::MobCreated { .. }
            | MobEventKind::MobDefinitionUpdated { .. }
            | MobEventKind::MobOwnerBridgeSessionBound { .. }
            | MobEventKind::MobCompleted
            | MobEventKind::MobDestroying
            | MobEventKind::MobDestroyStorageFinalizing
            | MobEventKind::MobReset
            | MobEventKind::ForkJobTerminal(_)
            | MobEventKind::MemberKickoffUpdated { .. }
            | MobEventKind::ObjectiveOwnerBound { .. }
            | MobEventKind::ObjectiveConcluded { .. }
            | MobEventKind::MembersWired { .. }
            | MobEventKind::MembersWiredBatch { .. }
            | MobEventKind::MembersUnwired { .. }
            | MobEventKind::ExternalPeerWired { .. }
            | MobEventKind::ExternalPeerUnwired { .. }
            | MobEventKind::FlowStarted { .. }
            | MobEventKind::FlowCompleted { .. }
            | MobEventKind::FlowFailed { .. }
            | MobEventKind::FlowCanceled { .. }
            | MobEventKind::PlacedCompletionLifecycleQuiesceStarted { .. }
            | MobEventKind::MobStopped
            | MobEventKind::PlacedCompletionLifecycleQuiesceEnded { .. }
            | MobEventKind::RemoteHostBindStarted { .. }
            | MobEventKind::RemoteHostBindConfirmed { .. }
            | MobEventKind::RemoteHostBindCompleted { .. }
            | MobEventKind::RemoteHostBindAbortedNoEffect { .. }
            | MobEventKind::RemoteHostRevokeStarted { .. }
            | MobEventKind::RemoteHostRevokeConfirmed { .. }
            | MobEventKind::RemoteHostRevokeCompleted { .. }
            | MobEventKind::StepCompleted { .. }
            | MobEventKind::StepFailed { .. }
            | MobEventKind::StepSkipped { .. }
            | MobEventKind::TopologyViolation { .. }
            | MobEventKind::SupervisorEscalation { .. }
            | MobEventKind::SupervisorEscalationFailed { .. }
            | MobEventKind::OrchestratorResumeNotificationFailed { .. }
            | MobEventKind::OperatorActionRecorded { .. }
            // Operator-instruction generations are their own counter
            // (`operator_instruction_generation_highwater`).
            | MobEventKind::OperatorInstructionCommitted(_)
            | MobEventKind::MemberInstructionTargetsRecorded(_) => {}
        }
    }
    highwaters
}

/// Recover every identity's generation high-water from `events`, one mob's
/// whole history, then seal the recovery window. Resume runs it once, after
/// every event repair and before it seeds the last reset epoch.
fn recover_identity_generation_highwaters(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &[crate::event::MobEvent],
) -> Result<(), MobError> {
    for (identity, generation) in identity_generation_highwaters(events) {
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::RecoverIdentityGenerationHighwater {
                agent_identity: mob_dsl::AgentIdentity::from_domain(&identity),
                generation: mob_dsl::Generation::from_domain(generation),
            },
            "recover_identity_generation_highwater",
        )?;
    }
    // The operator-instruction generation the mob had reached when its last
    // reset committed: the epoch replay sees only the records after it, and
    // a member seated after this restart must be owed a generation above any
    // its session holds.
    let operator_instruction_generation =
        super::operator_instruction_delivery::operator_instruction_generation_highwater(events);
    if operator_instruction_generation > 0 {
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::RecoverOperatorInstructionGenerationHighwater {
                generation: operator_instruction_generation,
            },
            "recover_operator_instruction_generation_highwater",
        )?;
    }
    // The reset part of every identity's life marker: the resets of the
    // whole history. The epoch replay rebuilds the ends since the last one.
    let resets = events
        .iter()
        .filter(|event| matches!(event.kind, MobEventKind::MobReset))
        .count();
    if resets > 0 {
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::RecoverIdentityLifeResets {
                resets: u64::try_from(resets).unwrap_or(u64::MAX),
            },
            "recover_identity_life_resets",
        )?;
    }
    seal_identity_generation_highwater(authority, "resume_seal_generation_highwater")
}

/// Close the generation high-water recovery window: create seals a fresh
/// machine, and resume seals once it has recovered the high-water. A sealed
/// machine refuses the recovery signal.
fn seal_identity_generation_highwater(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    context: &'static str,
) -> Result<(), MobError> {
    apply_seeded_mob_signal(
        authority,
        mob_dsl::MobMachineSignal::SealIdentityGenerationHighwater,
        context,
    )
}

fn respawn_topology_ledger(
    events: &[crate::event::MobEvent],
) -> Result<RespawnTopologyLedger, MobError> {
    let mut starts = BTreeMap::<(String, u64), RespawnTopologyStart>::new();
    let mut spawned =
        BTreeMap::<(String, u64), (AgentRuntimeId, crate::ids::FenceToken, u64)>::new();
    for event in events {
        match &event.kind {
            MobEventKind::MemberSpawned(member) => {
                let key = (
                    member.agent_identity.as_str().to_string(),
                    member.generation.get(),
                );
                let tuple = (
                    member.agent_runtime_id.clone(),
                    member.fence_token,
                    event.cursor,
                );
                if let Some(prior) = spawned.get(&key) {
                    if prior.0 != tuple.0 || prior.1 != tuple.1 {
                        return Err(MobError::Internal(format!(
                            "conflicting MemberSpawned carriers for '{}' generation {}",
                            member.agent_identity, member.generation
                        )));
                    }
                } else {
                    spawned.insert(key, tuple);
                }
            }
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                agent_runtime_id,
                generation,
                preserve_machine_topology,
                ..
            } => {
                if &agent_runtime_id.identity != agent_identity
                    || agent_runtime_id.generation != *generation
                {
                    return Err(MobError::Internal(format!(
                        "stored MemberRetirementStarted incarnation mismatch for '{}' at cursor {}",
                        agent_identity, event.cursor
                    )));
                }
                let key = (agent_identity.as_str().to_string(), generation.get());
                if let Some(prior) = starts.get(&key) {
                    if prior.kind != event.kind {
                        return Err(MobError::Internal(format!(
                            "conflicting MemberRetirementStarted carriers for '{}' generation {} at cursors {} and {}",
                            agent_identity, generation, prior.cursor, event.cursor
                        )));
                    }
                } else {
                    starts.insert(
                        key,
                        RespawnTopologyStart {
                            agent_identity: agent_identity.clone(),
                            agent_runtime_id: agent_runtime_id.clone(),
                            generation: *generation,
                            preserve_machine_topology: *preserve_machine_topology,
                            cursor: event.cursor,
                            kind: event.kind.clone(),
                        },
                    );
                }
            }
            _ => {}
        }
    }

    let mut abandonment_candidates =
        BTreeMap::<(String, u64), (AgentRuntimeId, crate::ids::FenceToken, u64)>::new();
    for event in events {
        let MobEventKind::RespawnTopologyAbandoned {
            agent_identity,
            generation,
            agent_runtime_id,
            fence_token,
        } = &event.kind
        else {
            continue;
        };
        let agent_runtime_id = agent_runtime_id.as_ref().ok_or_else(|| {
            MobError::Internal(format!(
                "stored RespawnTopologyAbandoned for '{agent_identity}' generation {generation} omitted agent_runtime_id"
            ))
        })?;
        let fence_token = fence_token.ok_or_else(|| {
            MobError::Internal(format!(
                "stored RespawnTopologyAbandoned for '{agent_identity}' generation {generation} omitted fence_token"
            ))
        })?;
        if agent_runtime_id.identity != *agent_identity
            || agent_runtime_id.generation != *generation
        {
            return Err(MobError::Internal(format!(
                "stored RespawnTopologyAbandoned incarnation mismatch for '{}' generation {} at cursor {}",
                agent_identity, generation, event.cursor
            )));
        }
        let key = (agent_identity.as_str().to_string(), generation.get());
        let start = starts.get(&key).ok_or_else(|| {
            MobError::Internal(format!(
                "RespawnTopologyAbandoned for '{agent_identity}' generation {generation} has no preceding retirement start"
            ))
        })?;
        if !start.preserve_machine_topology || start.cursor >= event.cursor {
            return Err(MobError::Internal(format!(
                "RespawnTopologyAbandoned for '{agent_identity}' generation {generation} is not ordered after an exact preserving retirement start"
            )));
        }
        let Some((spawn_runtime_id, spawn_fence_token, spawn_cursor)) = spawned.get(&key) else {
            return Err(MobError::Internal(format!(
                "RespawnTopologyAbandoned for '{agent_identity}' generation {generation} has no exact spawned incarnation"
            )));
        };
        if spawn_runtime_id != agent_runtime_id
            || *spawn_fence_token != fence_token
            || *spawn_cursor >= start.cursor
        {
            return Err(MobError::Internal(format!(
                "RespawnTopologyAbandoned exact tuple for '{agent_identity}' generation {generation} conflicts with its spawned incarnation"
            )));
        }
        let tuple = (agent_runtime_id.clone(), fence_token, event.cursor);
        if let Some(prior) = abandonment_candidates.get(&key) {
            if prior.0 != tuple.0 || prior.1 != tuple.1 {
                return Err(MobError::Internal(format!(
                    "conflicting RespawnTopologyAbandoned carriers for '{agent_identity}' generation {generation}"
                )));
            }
        } else {
            abandonment_candidates.insert(key, tuple);
        }
    }

    let mut active_abandonments = BTreeMap::new();
    for (key, tuple) in abandonment_candidates {
        let stale_after_successor =
            spawned
                .iter()
                .any(|((identity, generation), (_, _, cursor))| {
                    identity == &key.0 && *generation > key.1 && *cursor < tuple.2
                });
        if !stale_after_successor {
            active_abandonments.insert(key, tuple);
        }
    }

    for event in events {
        let MobEventKind::MemberRetired {
            agent_identity,
            generation,
            ..
        } = &event.kind
        else {
            continue;
        };
        let key = (agent_identity.as_str().to_string(), generation.get());
        if let Some(start) = starts.get(&key)
            && start.preserve_machine_topology
            && start.cursor >= event.cursor
        {
            return Err(MobError::Internal(format!(
                "preserving MemberRetirementStarted for '{}' generation {} must precede terminal cursor {}",
                agent_identity, generation, event.cursor
            )));
        }
    }

    let effective_preservation = starts
        .iter()
        .map(|(key, start)| {
            (
                key.clone(),
                start.preserve_machine_topology && !active_abandonments.contains_key(key),
            )
        })
        .collect();
    Ok(RespawnTopologyLedger {
        starts,
        effective_preservation,
        active_abandonments,
        spawned,
    })
}

/// A respawn helper is not itself a durable replacement operation. If replay
/// finds a preserving retirement start without an exact successor, write the
/// generation-scoped abandonment marker before the actor is exposed. For an
/// in-flight retirement the marker switches future cleanup to ordinary while
/// retaining graph authority; for a terminal gap replay prunes the retained
/// graph atomically through the same marker semantics.
async fn ensure_recovered_respawn_topology_abandonments(
    event_store: &(dyn MobEventStore + 'static),
    mob_id: &MobId,
    mob_events: &mut Vec<crate::event::MobEvent>,
    committed_placed_recovery_keys: &BTreeSet<PlacedMemberRecoveryKey>,
) -> Result<(), MobError> {
    let epoch_start = mob_events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
        .map_or(0, |index| index + 1);
    let ledger = respawn_topology_ledger(&mob_events[epoch_start..])?;
    let mut desired = Vec::new();
    for (key, start) in &ledger.starts {
        if !start.preserve_machine_topology || ledger.active_abandonments.contains_key(key) {
            continue;
        }
        let event_successor = ledger
            .spawned
            .keys()
            .any(|(identity, generation)| identity == &key.0 && *generation > key.1);
        let placed_successor = committed_placed_recovery_keys
            .iter()
            .any(|(identity, generation, _)| identity == &key.0 && *generation > key.1);
        if event_successor || placed_successor {
            continue;
        }
        let Some((spawn_runtime_id, spawn_fence_token, spawn_cursor)) = ledger.spawned.get(key)
        else {
            return Err(MobError::Internal(format!(
                "preserving retirement start for '{}' generation {} has no exact spawned incarnation",
                start.agent_identity, start.generation
            )));
        };
        if spawn_runtime_id != &start.agent_runtime_id || *spawn_cursor >= start.cursor {
            return Err(MobError::Internal(format!(
                "preserving retirement start for '{}' generation {} conflicts with its spawned incarnation",
                start.agent_identity, start.generation
            )));
        }
        desired.push(MobEventKind::RespawnTopologyAbandoned {
            agent_identity: start.agent_identity.clone(),
            generation: start.generation,
            agent_runtime_id: Some(start.agent_runtime_id.clone()),
            fence_token: Some(*spawn_fence_token),
        });
    }
    if desired.is_empty() {
        return Ok(());
    }

    let batch = desired
        .iter()
        .cloned()
        .map(|kind| NewMobEvent {
            mob_id: mob_id.clone(),
            timestamp: None,
            kind,
        })
        .collect();
    match event_store.append_batch(batch).await {
        Ok(stored) => mob_events.extend(stored),
        Err(append_error) => {
            // Batch append is all-or-nothing. A wrote-then-error backend is
            // accepted only when replay proves every exact marker in this
            // reset epoch; otherwise resume fails closed before actor startup.
            let replayed = event_store.replay_all().await?;
            let replayed_for_mob = replayed
                .into_iter()
                .filter(|event| event.mob_id == *mob_id)
                .collect::<Vec<_>>();
            let replayed_epoch_start = replayed_for_mob
                .iter()
                .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
                .map_or(0, |index| index + 1);
            let exact = desired.iter().all(|desired_kind| {
                replayed_for_mob[replayed_epoch_start..]
                    .iter()
                    .any(|event| event.kind == *desired_kind)
            });
            if !exact {
                return Err(MobError::Internal(format!(
                    "recovered respawn-topology abandonment append failed and exact markers were not durable: {append_error}"
                )));
            }
            *mob_events = replayed_for_mob;
        }
    }
    Ok(())
}

/// An identity a replayed respawn abandonment ended (MobMachine names the
/// end, `IdentityEnded`), with the sessions MobMachine held for it before
/// that step: the resume ends their scoped tool grants before the mob
/// serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RecoveredIdentityEnd {
    pub(super) identity: AgentIdentity,
    pub(super) sessions: BTreeSet<SessionId>,
}

/// Replay only still-pending retirement anchors and their exact remote
/// checkpoints after every member's placement/session carrier has been
/// restored. A completed generation does not need these markers re-applied:
/// `RecoverRosterMemberRetired` already folded the terminal carrier during the
/// general lifecycle pass. Answers the identities the replayed respawn
/// abandonments ended, for the resume to end their grants.
fn recover_pending_member_retirements(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &[crate::event::MobEvent],
) -> Result<Vec<RecoveredIdentityEnd>, MobError> {
    use crate::machines::mob_machine as mob_dsl;

    // Validate the full stream here as well as in the general seeding pass.
    // Unit-level recovery callers and future alternate resume entrypoints must
    // never regain last-write-wins semantics for the durable preservation bit.
    let ledger = respawn_topology_ledger(events)?;
    let mut ended = Vec::new();

    // The pairing of started and ended retirements is the roster module's:
    // a cold read of the stored roster marks the same retirements.
    let completed = crate::roster::completed_retirements(events);
    let pending_starts = crate::roster::pending_retirement_starts(events);
    for (at, event) in events.iter().enumerate() {
        match &event.kind {
            MobEventKind::MemberRetirementStarted {
                agent_identity,
                agent_runtime_id,
                generation,
                releasing,
                session_id,
                retiring_peer_endpoint,
                preserve_machine_topology,
                ..
            } => {
                if !pending_starts.contains(&at) {
                    continue;
                }
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRosterMemberRetirementStarted {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
                        generation: mob_dsl::Generation::from_domain(*generation),
                        releasing: releasing.as_ref().map(mob_dsl::SessionId::from_domain),
                        session_id: session_id.as_ref().map(mob_dsl::SessionId::from_domain),
                        retiring_peer_endpoint: retiring_peer_endpoint
                            .as_ref()
                            .map(mob_dsl::MemberPeerEndpoint::from),
                        preserve_machine_topology: *preserve_machine_topology,
                    },
                    "recover_pending_member_retirement_started",
                )?;
                // An unlisted identity entry's retirement marks its entry
                // again, so the retirement's end, when the restarted mob
                // finishes it, ends the entry.
                if event.kind.retirement_cause() == Some(crate::MemberRetirementCause::Unlisted) {
                    recover_unlisted_retirement_mark(authority, agent_identity, agent_runtime_id)?;
                }
                // A retirement a host's adoption took the entry over for
                // marks it again too.
                if event.kind.retirement_cause() == Some(crate::MemberRetirementCause::HostAdopted)
                {
                    recover_host_adopted_retirement_mark(
                        authority,
                        agent_identity,
                        agent_runtime_id,
                    )?;
                }
                // The rotation the start row records, recorded again on the
                // Retiring incarnation the row restored: the restarted mob's
                // re-drive finishes it with no host record.
                if let Some(rotation) = event.kind.retirement_rotation() {
                    apply_seeded_mob_signal(
                        authority,
                        mob_dsl::MobMachineSignal::RecoverMemberRotationIntent {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                agent_runtime_id,
                            ),
                            target: rotation.target().to_machine(),
                            session_id: mob_dsl::SessionId::from_domain(rotation.session_id()),
                            peer_endpoint: rotation.machine_peer_endpoint(),
                            profile_name: rotation.successor_profile().as_str().to_string(),
                        },
                        "recover_member_rotation_intent",
                    )?;
                }
            }
            MobEventKind::RespawnTopologyAbandoned {
                agent_identity,
                generation,
                agent_runtime_id,
                fence_token,
            } => {
                let key = (agent_identity.as_str().to_string(), generation.get());
                if !ledger.active_abandonments.contains_key(&key) {
                    continue;
                }
                let agent_runtime_id = agent_runtime_id.as_ref().ok_or_else(|| {
                    MobError::Internal(format!(
                        "pending RespawnTopologyAbandoned for '{agent_identity}' omitted agent_runtime_id"
                    ))
                })?;
                let fence_token = fence_token.ok_or_else(|| {
                    MobError::Internal(format!(
                        "pending RespawnTopologyAbandoned for '{agent_identity}' omitted fence_token"
                    ))
                })?;
                let dsl_identity = mob_dsl::AgentIdentity::from_domain(agent_identity);
                // Read before the step, as the live end reads them.
                let sessions = super::actor::held_sessions_of(authority.state(), &dsl_identity)?;
                let transition = apply_seeded_mob_signal_transition(
                    authority,
                    mob_dsl::MobMachineSignal::ObserveRespawnTopologyAbandoned {
                        agent_identity: dsl_identity.clone(),
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
                        fence_token: mob_dsl::FenceToken::from_domain(fence_token),
                        generation: mob_dsl::Generation::from_domain(*generation),
                    },
                    "recover_pending_respawn_topology_abandoned",
                )?;
                if transition.effects().iter().any(|effect| {
                    matches!(
                        effect,
                        mob_dsl::MobMachineEffect::IdentityEnded { agent_identity: ended_identity }
                            if *ended_identity == dsl_identity
                    )
                }) {
                    ended.push(RecoveredIdentityEnd {
                        identity: agent_identity.clone(),
                        sessions,
                    });
                }
            }
            MobEventKind::RemoteMemberRuntimeRetired {
                agent_identity,
                agent_runtime_id,
                fence_token,
                generation,
            } => {
                let key = (agent_identity.as_str().to_string(), generation.get());
                if completed.contains(&key) {
                    continue;
                }
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRemoteMemberRuntimeRetired {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
                        fence_token: mob_dsl::FenceToken::from_domain(*fence_token),
                        generation: mob_dsl::Generation::from_domain(*generation),
                    },
                    "recover_pending_remote_member_runtime_retired",
                )?;
            }
            MobEventKind::RemoteMemberSupervisorRevoked {
                agent_identity,
                agent_runtime_id,
                fence_token,
                generation,
            } => {
                let key = (agent_identity.as_str().to_string(), generation.get());
                if completed.contains(&key) {
                    continue;
                }
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverRemoteMemberSupervisorRevoked {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id),
                        fence_token: mob_dsl::FenceToken::from_domain(*fence_token),
                        generation: mob_dsl::Generation::from_domain(*generation),
                    },
                    "recover_pending_remote_member_supervisor_revoked",
                )?;
            }
            _ => {}
        }
    }

    // Wiring events record historical intent. Converge only after current
    // placed carriers and terminal retirement events have established which
    // identity incarnations survived replay; doing this during the first pass
    // would incorrectly prune edges for a placed member whose event projection
    // was deliberately deferred to its canonical carrier.
    let recovered_wiring_edges = authority
        .state()
        .wiring_edges
        .iter()
        .cloned()
        .collect::<Vec<_>>();
    for edge in recovered_wiring_edges {
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::ConvergeRecoveredRosterTopology {
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
                edge,
            },
            "converge_recovered_roster_topology_after_carriers",
        )?;
    }

    // External edges have no second member endpoint through which the member
    // convergence signal can prune them. If the local identity has no durable
    // successor at the end of replay, the respawn command was interrupted and
    // its descriptor-bearing desired edge is abandoned as well.
    let abandoned_external_edges = authority
        .state()
        .external_peer_edges
        .iter()
        .filter(|edge| {
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&edge.local)
        })
        .cloned()
        .collect::<Vec<_>>();
    for edge in abandoned_external_edges {
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::RecoverExternalPeerUnwire {
                key: mob_dsl::ExternalPeerKey::new(edge.local.clone(), edge.endpoint.name.clone()),
            },
            "converge_recovered_external_topology_after_carriers",
        )?;
    }

    let abandoned_respawn_holds = authority
        .state()
        .pending_respawn_topology
        .iter()
        .cloned()
        .collect::<Vec<_>>();
    for agent_identity in abandoned_respawn_holds {
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::ConvergeRecoveredRespawnTopology { agent_identity },
            "converge_recovered_respawn_topology_after_carriers",
        )?;
    }
    Ok(ended)
}

#[cfg(feature = "runtime-adapter")]
fn recover_cleanup_only_placed_carrier_signals(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    plan: &PlacedCarrierRecoveryPlan,
) -> Result<(), MobError> {
    validate_placed_carrier_owner_bindings(authority, plan)?;
    for entry in &plan.entries {
        match entry.disposition {
            PlacedCarrierRecoveryDisposition::PendingCleanup => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverPendingPlacedSpawn {
                        spawn_id: mob_dsl::PlacedSpawnId(entry.record.spawn_id.to_string()),
                        agent_identity: mob_dsl::AgentIdentity::from(
                            entry.record.agent_identity.clone(),
                        ),
                        generation: mob_dsl::Generation(entry.record.generation),
                        fence_token: mob_dsl::FenceToken(entry.record.fence_token),
                        host_id: mob_dsl::HostId(entry.record.host_id.to_string()),
                        host_binding_generation: entry.record.host_binding_generation,
                        spec_digest: entry.record.spec_digest.clone(),
                        runtime_mode: mob_dsl::SpawnPolicyRuntimeMode::from(
                            domain_runtime_mode_from_portable(
                                entry.record.spec.profile.runtime_mode,
                            ),
                        ),
                        provision_operation_id: entry.record.provision_operation_id.to_string(),
                        operation_owner_session_id: mob_dsl::SessionId(
                            entry.record.operation_owner_session_id.to_string(),
                        ),
                    },
                    "recover_pending_placed_carrier",
                )?;
            }
            PlacedCarrierRecoveryDisposition::CommittedCleanup => {
                apply_seeded_mob_signal(
                    authority,
                    mob_dsl::MobMachineSignal::RecoverPlacedCarrierCleanup {
                        obligation: placed_carrier_cleanup_obligation(&entry.record),
                    },
                    "recover_committed_placed_carrier_cleanup",
                )?;
            }
            PlacedCarrierRecoveryDisposition::CommittedCurrent => {}
        }
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
fn recover_current_committed_placed_carrier_signals(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    plan: &PlacedCarrierRecoveryPlan,
) -> Result<(), MobError> {
    validate_placed_carrier_owner_bindings(authority, plan)?;
    for entry in &plan.entries {
        if entry.disposition != PlacedCarrierRecoveryDisposition::CommittedCurrent {
            continue;
        }
        let crate::store::PlacedSpawnCarrierPhase::Committed(committed) = &entry.record.phase
        else {
            return Err(MobError::Internal(format!(
                "placed recovery plan classified Pending carrier '{}' as current",
                entry.record.spawn_id
            )));
        };
        let identity = AgentIdentity::from(entry.record.agent_identity.as_str());
        let generation = crate::ids::Generation::new(entry.record.generation);
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: mob_dsl::PlacedSpawnId(entry.record.spawn_id.to_string()),
                agent_identity: mob_dsl::AgentIdentity::from_domain(&identity),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&AgentRuntimeId::new(
                    identity.clone(),
                    generation,
                )),
                generation: mob_dsl::Generation::from_domain(generation),
                fence_token: mob_dsl::FenceToken(entry.record.fence_token),
                host_id: mob_dsl::HostId(entry.record.host_id.to_string()),
                host_binding_generation: entry.record.host_binding_generation,
                member_session_id: mob_dsl::SessionId(committed.member_session_id.to_string()),
                member_peer_endpoint: committed.member_peer_endpoint.clone(),
                profile_name: entry.record.spec.profile_name.clone(),
                runtime_mode: mob_dsl::SpawnPolicyRuntimeMode::from(
                    domain_runtime_mode_from_portable(entry.record.spec.profile.runtime_mode),
                ),
                external_addressable: entry.record.spec.profile.external_addressable,
                provision_operation_id: entry.record.provision_operation_id.to_string(),
                operation_owner_session_id: mob_dsl::SessionId(
                    entry.record.operation_owner_session_id.to_string(),
                ),
            },
            "recover_committed_placed_carrier",
        )?;
        // A placed identity entry's member: its row records the entry, and
        // the replay records it again now that the carrier seated the member.
        if let Some(origin) = entry.identity_entry {
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::RecoverIdentityEntry {
                    agent_identity: mob_dsl::AgentIdentity::from_domain(&identity),
                    agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&AgentRuntimeId::new(
                        identity.clone(),
                        generation,
                    )),
                    origin: origin.to_machine(),
                },
                "recover_placed_identity_entry",
            )?;
        }
        // A placed fork-derived member: its row stores its fork lineage
        // root for operator instructions, and the replay records it again
        // now that the carrier seated the member (the journal replay skips
        // the row itself).
        if let Some(root) = entry.instruction_lineage_root.as_ref() {
            recover_member_instruction_lineage(
                authority,
                &identity,
                root,
                "recover_placed_member_instruction_lineage",
            );
        }
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
async fn drive_recovered_placed_carrier_cleanup(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    runtime_metadata: &Arc<dyn crate::store::MobRuntimeMetadataStore>,
    mob_id: &MobId,
    plan: &PlacedCarrierRecoveryPlan,
    provisioner: &dyn MobProvisioner,
    supervisor_bridge: Arc<MobSupervisorBridge>,
) -> Result<(), MobError> {
    for entry in &plan.entries {
        if !matches!(
            entry.disposition,
            PlacedCarrierRecoveryDisposition::PendingCleanup
                | PlacedCarrierRecoveryDisposition::CommittedCleanup
        ) {
            continue;
        }
        // Derive the exact compare-delete witness before touching either the
        // host or operation registry.  A corrupt carrier therefore fails at
        // the machine/persistence boundary with zero external side effects.
        // Authorization leaves the cleanup obligation open; only the exact
        // successful CAS below may resolve it.
        let obligation = placed_carrier_cleanup_obligation(&entry.record);
        let authorize = apply_seeded_mob_input_transition(
            authority,
            mob_dsl::MobMachineInput::AuthorizePlacedCarrierCleanup {
                obligation: obligation.clone(),
            },
            "authorize_recovered_placed_carrier_cleanup",
        )?;
        let persistence = crate::store::MobPlacedSpawnCleanupAuthority::from_transition(
            &entry.record,
            &authorize,
        )?;
        // A Pending write is an uncertain MaterializeMember dispatch: its ACK
        // may have been lost after the host committed.  Never delete that
        // durable seed until the shared transport helper has released the
        // exact tuple or authenticated HostStatus has proved it absent.
        if entry.disposition == PlacedCarrierRecoveryDisposition::PendingCleanup {
            super::placed_carrier_cleanup::release_placed_attempt_or_certify_absent(
                mob_id,
                &entry.record,
                authority,
                provisioner,
                Arc::clone(&supervisor_bridge),
            )
            .await?;
            let display_name = super::actor::render_member_comms_name(
                mob_id.as_str(),
                &entry.record.spec.profile_name,
                &entry.record.agent_identity,
            )?;
            provisioner
                .abort_placed_provision_operation(
                    &entry.record.operation_owner_session_id,
                    &entry.record.provision_operation_id,
                    &display_name,
                )
                .await
                .map_err(|error| {
                    MobError::Internal(format!(
                        "cold recovery could not abort exact Pending placed provision operation '{}' owned by session '{}'; carrier retained: {error}",
                        entry.record.provision_operation_id,
                        entry.record.operation_owner_session_id
                    ))
                })?;
        }
        if entry.disposition == PlacedCarrierRecoveryDisposition::CommittedCleanup {
            let display_name = super::actor::render_member_comms_name(
                mob_id.as_str(),
                &entry.record.spec.profile_name,
                &entry.record.agent_identity,
            )?;
            provisioner
                .retire_committed_placed_provision_operation(
                    &entry.record.operation_owner_session_id,
                    &entry.record.provision_operation_id,
                    &display_name,
                )
                .await
                .map_err(|error| {
                    MobError::Internal(format!(
                        "cold recovery could not retire or validate exact committed placed provision operation '{}' owned by session '{}'; carrier retained: {error}",
                        entry.record.provision_operation_id,
                        entry.record.operation_owner_session_id
                    ))
                })?;
        }
        match runtime_metadata
            .compare_and_delete_placed_spawn(mob_id, &entry.record, &persistence)
            .await?
        {
            crate::store::DeletePlacedSpawnResult::Deleted
            | crate::store::DeletePlacedSpawnResult::AlreadyAbsent => {}
            crate::store::DeletePlacedSpawnResult::Conflict => {
                return Err(MobError::Internal(format!(
                    "cold recovery placed-carrier cleanup conflict for identity='{}' spawn_id={} generation={} fence={}; obligation retained",
                    entry.record.agent_identity,
                    entry.record.spawn_id,
                    entry.record.generation,
                    entry.record.fence_token
                )));
            }
        }
        apply_seeded_mob_input(
            authority,
            mob_dsl::MobMachineInput::ResolvePlacedCarrierCleanup { obligation },
            "resolve_recovered_placed_carrier_cleanup",
        )?;
    }
    Ok(())
}

pub(crate) fn recovered_public_phase_from_events(events: &[crate::event::MobEvent]) -> MobState {
    events.iter().fold(MobState::Running, |phase, event| {
        match &event.kind {
            MobEventKind::MobReset => MobState::Running,
            MobEventKind::MobStopped => MobState::Stopped,
            MobEventKind::PlacedCompletionLifecycleQuiesceEnded {
                intent: mob_dsl::PlacedCompletionLifecycleIntentKind::Stop,
            } => MobState::Running,
            MobEventKind::MobCompleted => MobState::Completed,
            // MobDestroying is an admitted cleanup anchor, not terminal
            // machine state. Replay keeps the authority internally Running
            // (with destroy_admitted=true) so placement, custody, and retire
            // cleanup can be rebuilt. seeded_mob_public_phase still projects
            // it as Destroyed to external callers. Only the storage-finalizing
            // fence is terminal for recovery work.
            MobEventKind::MobDestroying => MobState::Running,
            MobEventKind::MobDestroyStorageFinalizing => MobState::Destroyed,
            _ => phase,
        }
    })
}

async fn seed_mob_authority_sync_from_flow_runs(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    run_store: Arc<dyn crate::store::MobRunStore>,
    event_store: Arc<dyn crate::store::MobEventStore>,
    mob_id: &MobId,
    events: &[crate::event::MobEvent],
    deferred_remote_intent_runs: &BTreeSet<RunId>,
) -> Result<(), MobError> {
    use crate::run::MobRun;

    let run_store = authority_validating_mob_run_store(run_store);
    let persisted_terminal_events = events
        .iter()
        .filter(|event| event.mob_id == *mob_id)
        .filter_map(|event| {
            crate::store::terminal_event_identity(&event.kind)
                .map(|(run_id, flow_id)| (run_id.clone(), flow_id.clone()))
        })
        .collect::<BTreeSet<_>>();
    let terminal_event_store = event_store.clone();
    let terminalization = super::terminalization::FlowTerminalizationAuthority::new(
        run_store.clone(),
        event_store,
        mob_id.clone(),
    );
    let mut runs = run_store.list_runs(mob_id, None).await?;
    runs.sort_by(|left, right| {
        left.created_at
            .cmp(&right.created_at)
            .then_with(|| left.run_id.to_string().cmp(&right.run_id.to_string()))
    });

    for mut run in runs {
        let run_terminal =
            crate::run::mob_machine_run_status_is_terminal(&run.run_id, &run.status)?;
        let terminal_key = (run.run_id.clone(), run.flow_id.clone());
        if run_terminal {
            if !persisted_terminal_events.contains(&terminal_key) {
                // The non-durable/test store fallback can commit the terminal
                // run snapshot before its public carrier append fails. Live
                // execution fail-stops at that exact seam; cold recovery
                // repairs only the missing exact terminal carrier. Durable
                // SQLite commits both sides atomically and never enters this
                // branch. Terminal histories retain their established
                // run-store ownership and are not reintroduced into the live
                // MobMachine projection.
                let target = match &run.status {
                    crate::run::MobRunStatus::Completed => {
                        super::terminalization::TerminalizationTarget::Completed {
                            structured_output: None,
                        }
                    }
                    crate::run::MobRunStatus::Failed => {
                        super::terminalization::TerminalizationTarget::Failed {
                            cause: super::terminalization::FlowFailureCause::AlreadyFailed,
                        }
                    }
                    crate::run::MobRunStatus::Canceled => {
                        // The original cancellation origin is not
                        // reconstructable from a bare terminal run snapshot.
                        super::terminalization::TerminalizationTarget::Canceled { cause: None }
                    }
                    crate::run::MobRunStatus::Pending | crate::run::MobRunStatus::Running => {
                        unreachable!("run terminality was checked above")
                    }
                };
                if let Err(repair_error) = terminalization
                    .repair_persisted_terminalization(
                        run.run_id.clone(),
                        run.flow_id.clone(),
                        target,
                    )
                    .await
                {
                    // A backend may commit the idempotent carrier and lose its
                    // acknowledgement. Accept that distributed outcome only
                    // after replay proves this exact mob/run/flow carrier;
                    // otherwise keep recovery failed closed and retryable.
                    let exact_repair_is_durable = terminal_event_store
                        .replay_all()
                        .await?
                        .iter()
                        .any(|event| {
                            event.mob_id == *mob_id
                                && crate::store::terminal_event_identity(&event.kind).is_some_and(
                                    |(run_id, flow_id)| {
                                        run_id == &terminal_key.0 && flow_id == &terminal_key.1
                                    },
                                )
                        });
                    if !exact_repair_is_durable {
                        return Err(repair_error);
                    }
                }
            }
            continue;
        }
        // Scheduler/frame cross-projection checks are recovery preconditions
        // for ACTIVE runs only. Terminalization releases run-level scheduler
        // slots but deliberately does not rewrite an interrupted frame's
        // historical node state; applying active-run reconciliation to that
        // terminal history therefore manufactures a false
        // `active_node_count` mismatch. The authority-validating run-store
        // wrapper above has already replayed and verified every terminal
        // aggregate against its exact persisted MobMachine input log.
        super::recovery::reconcile_run_state(&mut run).map_err(|error| {
            MobError::Internal(format!("cannot resume flow run '{}': {error}", run.run_id))
        })?;
        if run.flow_authority_inputs.is_empty() {
            continue;
        }

        MobRun::replay_flow_authority_inputs_into(
            authority,
            &run.flow_authority_inputs,
            &format!("resume_flow_run_{}", run.run_id),
        )?;
        if flow_run_replayed_active_admission(&run)
            && !deferred_remote_intent_runs.contains(&run.run_id)
        {
            converge_recovered_active_flow_run(
                authority,
                run_store.clone(),
                &terminalization,
                run.run_id.clone(),
            )
            .await?;
        }
    }
    Ok(())
}

fn flow_run_replayed_active_admission(run: &crate::run::MobRun) -> bool {
    run.flow_authority_inputs
        .iter()
        .any(|record| matches!(record, crate::run::FlowAuthorityInputRecord::RunFlow(_)))
}

fn remote_turn_obligation_from_event(
    obligation: &crate::event::RemoteTurnObligationEvent,
) -> mob_dsl::RemoteTurnObligation {
    mob_dsl::RemoteTurnObligation {
        agent_identity: mob_dsl::AgentIdentity(obligation.agent_identity.to_string()),
        host_id: mob_dsl::HostId(obligation.host_id.clone()),
        host_binding_generation: obligation.host_binding_generation,
        member_session_id: mob_dsl::SessionId(obligation.member_session_id.clone()),
        generation: mob_dsl::Generation(obligation.generation.get()),
        fence_token: mob_dsl::FenceToken(obligation.fence_token.get()),
        dispatch_sequence: obligation.dispatch_sequence,
        input_id: mob_dsl::InputId(obligation.input_id.clone()),
        run_id: mob_dsl::RunId::from(obligation.run_id.to_string()),
        step_id: mob_dsl::StepId::from(obligation.step_id.to_string()),
    }
}

fn recover_remote_turn_outcome_custody(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    events: &[crate::event::MobEvent],
    intents: &[crate::run::MobRunRemoteTurnIntent],
    receipts: &[crate::run::MobRunRemoteTurnReceipt],
) -> Result<(), MobError> {
    #[derive(Clone)]
    enum RecoveredTerminal {
        Completed(serde_json::Value),
        Failed(String),
    }

    #[derive(Default)]
    struct Recovery {
        obligation: Option<mob_dsl::RemoteTurnObligation>,
        recorded: bool,
        has_intent: bool,
        has_receipt: bool,
        committed: bool,
        resolved: bool,
        acknowledged: bool,
        disposed: bool,
        terminal: Option<RecoveredTerminal>,
    }

    let mut recoveries = BTreeMap::<u64, Recovery>::new();
    for intent in intents {
        let obligation = super::remote_flow_ticket::obligation_from_event(&intent.obligation);
        let recovery = recoveries.entry(obligation.dispatch_sequence).or_default();
        if recovery
            .obligation
            .as_ref()
            .is_some_and(|existing| existing != &obligation)
        {
            return Err(MobError::Internal(format!(
                "remote-turn intent sequence {} conflicts with another exact obligation",
                obligation.dispatch_sequence
            )));
        }
        recovery.obligation = Some(obligation);
        // The replay-complete private intent is authority when the public
        // Record append was ambiguous. Recovery repairs that projection and
        // must still reserve/record the exact sequence before any resend.
        recovery.recorded = true;
        recovery.has_intent = true;
    }
    for event in events {
        let (event_obligation, phase, terminal) = match &event.kind {
            MobEventKind::RemoteTurnObligationRecorded { obligation } => (obligation, 0u8, None),
            MobEventKind::StepTargetCompleted {
                run_id,
                step_id,
                target,
                remote_turn_obligation: Some(obligation),
                output,
            } => {
                if run_id != &obligation.run_id
                    || step_id != &obligation.step_id
                    || target.identity != obligation.agent_identity
                    || target.generation != obligation.generation
                {
                    return Err(MobError::Internal(format!(
                        "remote-turn terminal carrier at event cursor {} does not match its outer run/step/target fields",
                        event.cursor
                    )));
                }
                let output = output.clone().ok_or_else(|| {
                    MobError::Internal(format!(
                        "remote-turn completed carrier at event cursor {} has no replay output",
                        event.cursor
                    ))
                })?;
                (obligation, 1, Some(RecoveredTerminal::Completed(output)))
            }
            MobEventKind::StepTargetFailed {
                run_id,
                step_id,
                target,
                remote_turn_obligation: Some(obligation),
                reason,
                ..
            } => {
                if run_id != &obligation.run_id
                    || step_id != &obligation.step_id
                    || target.identity != obligation.agent_identity
                    || target.generation != obligation.generation
                {
                    return Err(MobError::Internal(format!(
                        "remote-turn terminal carrier at event cursor {} does not match its outer run/step/target fields",
                        event.cursor
                    )));
                }
                (
                    obligation,
                    1,
                    Some(RecoveredTerminal::Failed(reason.clone())),
                )
            }
            MobEventKind::RemoteTurnOutcomeResolved { obligation } => (obligation, 2, None),
            MobEventKind::RemoteTurnOutcomeAcknowledged { obligation } => (obligation, 3, None),
            MobEventKind::RemoteTurnOutcomeDisposed { obligation } => (obligation, 4, None),
            _ => continue,
        };
        let obligation = remote_turn_obligation_from_event(event_obligation);
        let recovery = recoveries.entry(obligation.dispatch_sequence).or_default();
        if recovery
            .obligation
            .as_ref()
            .is_some_and(|existing| existing != &obligation)
        {
            return Err(MobError::Internal(format!(
                "remote-turn dispatch sequence {} names conflicting obligations during recovery",
                obligation.dispatch_sequence
            )));
        }
        recovery.obligation = Some(obligation);
        if let Some(terminal) = terminal {
            if recovery.terminal.is_some() {
                return Err(MobError::Internal(format!(
                    "remote-turn dispatch sequence {} has duplicate terminal carriers",
                    event_obligation.dispatch_sequence
                )));
            }
            recovery.terminal = Some(terminal);
        }
        match phase {
            0 => recovery.recorded = true,
            1 => recovery.committed = true,
            2 => recovery.resolved = true,
            3 => recovery.acknowledged = true,
            4 => recovery.disposed = true,
            other => {
                return Err(MobError::Internal(format!(
                    "remote-turn recovery decoded unsupported custody phase {other}"
                )));
            }
        }
    }

    for receipt in receipts {
        let obligation = super::remote_flow_ticket::obligation_from_event(&receipt.obligation);
        let recovery = recoveries.entry(obligation.dispatch_sequence).or_default();
        if recovery
            .obligation
            .as_ref()
            .is_some_and(|existing| existing != &obligation)
        {
            return Err(MobError::Internal(format!(
                "remote-turn receipt sequence {} conflicts with its durable intent",
                obligation.dispatch_sequence
            )));
        }
        recovery.obligation = Some(obligation);
        recovery.has_receipt = true;
        if let Some(terminal) = &recovery.terminal {
            let outcome_matches = match (terminal, &receipt.outcome) {
                (
                    RecoveredTerminal::Completed(event_value),
                    crate::run::MobRunRemoteTurnReceiptOutcome::Completed { value },
                ) => event_value == value,
                (
                    RecoveredTerminal::Failed(event_reason),
                    crate::run::MobRunRemoteTurnReceiptOutcome::Failed { reason, .. }
                    | crate::run::MobRunRemoteTurnReceiptOutcome::TrackedInputCancel {
                        reason, ..
                    },
                ) => event_reason == reason,
                _ => false,
            };
            if !outcome_matches {
                return Err(MobError::Internal(format!(
                    "remote-turn receipt sequence {} does not match its exact terminal carrier",
                    receipt.obligation.dispatch_sequence
                )));
            }
        }
    }

    // Durable carrier appends from concurrent flow tasks can be physically
    // reordered. Reconstruct by the machine-owned dispatch sequence, then by
    // monotonic custody phase, never by incidental event cursor order.
    for (dispatch_sequence, recovery) in recoveries {
        let obligation = recovery.obligation.ok_or_else(|| {
            MobError::Internal(format!(
                "remote-turn dispatch sequence {dispatch_sequence} has no recoverable obligation"
            ))
        })?;
        if !recovery.recorded {
            return Err(MobError::Internal(format!(
                "remote-turn dispatch sequence {dispatch_sequence} has phase carriers but no durable Record carrier"
            )));
        }
        if recovery.acknowledged && recovery.disposed {
            return Err(MobError::Internal(format!(
                "remote-turn dispatch sequence {dispatch_sequence} has mutually exclusive ACK and Dispose finalizers"
            )));
        }
        if !recovery.disposed
            && ((recovery.resolved && !recovery.committed)
                || (recovery.acknowledged && !recovery.resolved))
        {
            return Err(MobError::Internal(format!(
                "remote-turn dispatch sequence {dispatch_sequence} has a custody phase without its durable predecessor"
            )));
        }
        if recovery.disposed && !recovery.committed {
            return Err(MobError::Internal(format!(
                "remote-turn dispatch sequence {dispatch_sequence} was disposed without its terminal carrier"
            )));
        }
        // ACK/Dispose is the privacy-cleanup boundary: startup intentionally
        // deletes the private intent and receipt once either public finalizer
        // is durable. Validate the remaining public chain above, then recover
        // only the burned sequence. Requiring a receipt before this branch
        // would reject every normally finalized remote turn after restart.
        if recovery.disposed || recovery.acknowledged {
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::RecoverRemoteTurnDispatchSequence { dispatch_sequence },
                "recover_finalized_remote_turn_dispatch_sequence",
            )?;
            continue;
        }
        if recovery.committed && !recovery.has_receipt {
            return Err(MobError::Internal(format!(
                "remote-turn dispatch sequence {dispatch_sequence} has a terminal carrier without its durable receipt"
            )));
        }
        if !recovery.has_intent {
            return Err(MobError::Internal(format!(
                "nonfinal remote-turn dispatch sequence {dispatch_sequence} has no replay-complete private intent"
            )));
        }
        apply_seeded_mob_input(
            authority,
            mob_dsl::MobMachineInput::RecordRemoteTurnObligation {
                obligation: obligation.clone(),
            },
            "recover_remote_turn_record",
        )?;
        if recovery.committed {
            apply_seeded_mob_input(
                authority,
                mob_dsl::MobMachineInput::CommitRemoteTurnOutcome {
                    obligation: obligation.clone(),
                },
                "recover_remote_turn_committed",
            )?;
        }
        if recovery.resolved {
            apply_seeded_mob_input(
                authority,
                mob_dsl::MobMachineInput::ResolveRemoteTurnObligation {
                    obligation: obligation.clone(),
                },
                "recover_remote_turn_resolved",
            )?;
        }
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Default, Clone)]
struct PlacedCompletionRecoveryChain {
    obligation: Option<crate::event::PlacedCompletionObligationEvent>,
    recorded: bool,
    cancellation_requested: bool,
    resolved: Option<crate::event::PlacedCompletionHostOutcomeEvent>,
    closed: Option<crate::event::PlacedCompletionClosureEvent>,
    acknowledged: bool,
    disposed: bool,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PlacedCompletionTurnKey {
    agent_identity: String,
    host_id: String,
    generation: u64,
    fence_token: u64,
    input_id: String,
}

#[cfg(feature = "runtime-adapter")]
impl From<&crate::event::PlacedCompletionObligationEvent> for PlacedCompletionTurnKey {
    fn from(obligation: &crate::event::PlacedCompletionObligationEvent) -> Self {
        Self {
            agent_identity: obligation.agent_identity.to_string(),
            host_id: obligation.host_id.clone(),
            generation: obligation.generation.get(),
            fence_token: obligation.fence_token.get(),
            input_id: obligation.input_id.clone(),
        }
    }
}

#[cfg(feature = "runtime-adapter")]
fn collect_placed_completion_recovery_chains(
    events: &[crate::event::MobEvent],
) -> Result<BTreeMap<u64, PlacedCompletionRecoveryChain>, MobError> {
    let mut chains = BTreeMap::<u64, PlacedCompletionRecoveryChain>::new();
    let mut by_input = BTreeMap::<PlacedCompletionTurnKey, u64>::new();
    for event in events {
        let (obligation, phase) = match &event.kind {
            MobEventKind::PlacedCompletionObligationRecorded { obligation } => (obligation, 0u8),
            MobEventKind::PlacedCompletionCancellationRequested { obligation } => (obligation, 1),
            MobEventKind::PlacedCompletionOutcomeResolved { obligation, .. } => (obligation, 2),
            MobEventKind::PlacedCompletionOutcomeClosed { obligation, .. } => (obligation, 3),
            MobEventKind::PlacedCompletionOutcomeAcknowledged { obligation } => (obligation, 4),
            MobEventKind::PlacedCompletionOutcomeDisposed { obligation } => (obligation, 5),
            _ => continue,
        };
        if let Some(existing) = by_input.insert(
            PlacedCompletionTurnKey::from(obligation),
            obligation.dispatch_sequence,
        ) && existing != obligation.dispatch_sequence
        {
            return Err(MobError::Internal(format!(
                "placed completion input '{}' names multiple dispatch sequences",
                obligation.input_id
            )));
        }
        let chain = chains.entry(obligation.dispatch_sequence).or_default();
        if chain
            .obligation
            .as_ref()
            .is_some_and(|existing| existing != obligation)
        {
            return Err(MobError::Internal(format!(
                "placed completion sequence {} names conflicting obligations",
                obligation.dispatch_sequence
            )));
        }
        chain.obligation = Some(obligation.clone());
        match phase {
            0 => {
                if chain.recorded {
                    return Err(MobError::Internal(format!(
                        "placed completion sequence {} has duplicate Record carriers",
                        obligation.dispatch_sequence
                    )));
                }
                chain.recorded = true;
            }
            1 => {
                if !chain.recorded
                    || chain.cancellation_requested
                    || chain.resolved.is_some()
                    || chain.closed.is_some()
                    || chain.acknowledged
                    || chain.disposed
                {
                    return Err(MobError::Internal(format!(
                        "placed completion sequence {} has an out-of-order cancellation carrier",
                        obligation.dispatch_sequence
                    )));
                }
                chain.cancellation_requested = true;
            }
            2 => {
                let MobEventKind::PlacedCompletionOutcomeResolved { outcome, .. } = &event.kind
                else {
                    return Err(MobError::Internal(
                        "placed completion recovery phase lost its Resolve carrier".to_string(),
                    ));
                };
                if !chain.recorded
                    || chain.resolved.is_some()
                    || chain.closed.is_some()
                    || chain.acknowledged
                    || chain.disposed
                {
                    return Err(MobError::Internal(format!(
                        "placed completion sequence {} has an out-of-order/conflicting Resolve",
                        obligation.dispatch_sequence
                    )));
                }
                chain.resolved = Some(outcome.clone());
            }
            3 => {
                let MobEventKind::PlacedCompletionOutcomeClosed { closure, .. } = &event.kind
                else {
                    return Err(MobError::Internal(
                        "placed completion recovery phase lost its Close carrier".to_string(),
                    ));
                };
                if !chain.recorded
                    || !chain.cancellation_requested
                    || chain.resolved.is_some()
                    || chain.closed.is_some()
                    || chain.acknowledged
                    || chain.disposed
                {
                    return Err(MobError::Internal(format!(
                        "placed completion sequence {} has an out-of-order/conflicting Close without its cancellation predecessor",
                        obligation.dispatch_sequence
                    )));
                }
                chain.closed = Some(*closure);
            }
            4 => {
                if chain.resolved.is_none() || chain.acknowledged || chain.disposed {
                    return Err(MobError::Internal(format!(
                        "placed completion sequence {} ACK has no unique Resolve predecessor",
                        obligation.dispatch_sequence
                    )));
                }
                chain.acknowledged = true;
            }
            5 => {
                if !chain.recorded || chain.disposed || chain.acknowledged || chain.closed.is_some()
                {
                    return Err(MobError::Internal(format!(
                        "placed completion sequence {} has an out-of-order Dispose",
                        obligation.dispatch_sequence
                    )));
                }
                chain.disposed = true;
            }
            _ => {
                return Err(MobError::Internal(
                    "placed completion recovery produced an unknown custody phase".to_string(),
                ));
            }
        }
    }
    for (sequence, chain) in &chains {
        if !chain.recorded {
            return Err(MobError::Internal(format!(
                "placed completion sequence {sequence} has phase carriers without Record"
            )));
        }
    }
    Ok(chains)
}

/// Rebuild ordinary completion custody before any pump/reconciler exists.
/// Every nonfinal Pending row is durably switched to exact cancellation: an
/// RPC promise cannot survive restart, so recovery never re-originates work.
#[cfg(feature = "runtime-adapter")]
async fn recover_placed_completion_outcome_custody(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    event_store: &Arc<dyn crate::store::MobEventStore>,
    mob_id: &MobId,
    events: &mut Vec<crate::event::MobEvent>,
) -> Result<Option<mob_dsl::PlacedCompletionLifecycleIntentKind>, MobError> {
    let epoch_start = events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
        .map_or(0, |position| position + 1);
    let mut chains = collect_placed_completion_recovery_chains(&events[epoch_start..])?;
    let missing_cancellations = chains
        .values()
        .filter(|chain| {
            !chain.cancellation_requested
                && chain.resolved.is_none()
                && chain.closed.is_none()
                && !chain.acknowledged
                && !chain.disposed
        })
        .map(|chain| {
            chain
                .obligation
                .clone()
                .map(
                    |obligation| MobEventKind::PlacedCompletionCancellationRequested { obligation },
                )
                .ok_or_else(|| {
                    MobError::Internal(
                        "placed completion cancellation candidate has no Record carrier"
                            .to_string(),
                    )
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !missing_cancellations.is_empty() {
        let batch = missing_cancellations
            .iter()
            .cloned()
            .map(|kind| NewMobEvent {
                mob_id: mob_id.clone(),
                timestamp: None,
                kind,
            })
            .collect::<Vec<_>>();
        match event_store.append_batch(batch).await {
            Ok(appended) => events.extend(appended),
            Err(error) => {
                let replay = event_store
                    .replay_all()
                    .await?
                    .into_iter()
                    .filter(|event| &event.mob_id == mob_id)
                    .collect::<Vec<_>>();
                if missing_cancellations
                    .iter()
                    .any(|desired| !replay.iter().any(|event| event.kind == *desired))
                {
                    return Err(MobError::Internal(format!(
                        "placed completion cold-cancellation repair failed without exact durable convergence: {error}"
                    )));
                }
                *events = replay;
            }
        }
        let epoch_start = events
            .iter()
            .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
            .map_or(0, |position| position + 1);
        chains = collect_placed_completion_recovery_chains(&events[epoch_start..])?;
    }

    for (dispatch_sequence, chain) in chains {
        let event = chain.obligation.ok_or_else(|| {
            MobError::Internal(format!(
                "placed completion sequence {dispatch_sequence} has no obligation"
            ))
        })?;
        let obligation = super::placed_completion_reconciler::obligation_from_event(&event)?;
        if chain.closed.is_some() || chain.acknowledged || chain.disposed {
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::RecoverPlacedCompletionDispatchSequence {
                    dispatch_sequence,
                },
                "recover_finalized_placed_completion_sequence",
            )?;
            continue;
        }
        if chain.resolved.is_some() {
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::RecoverResolvedPlacedCompletion { obligation },
                "recover_placed_completion_resolved",
            )?;
        } else {
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::RecoverPendingPlacedCompletion {
                    obligation,
                    cancellation_requested: true,
                },
                "recover_placed_completion_cancellation",
            )?;
        }
    }
    Ok(recovered_lifecycle_quiesce_intent(events))
}

/// The placed-completion lifecycle intent one mob's history leaves durable:
/// the last `PlacedCompletionLifecycleQuiesceStarted` that no
/// `PlacedCompletionLifecycleQuiesceEnded` or `MobReset` closed.
pub(crate) fn recovered_lifecycle_quiesce_intent(
    events: &[crate::event::MobEvent],
) -> Option<mob_dsl::PlacedCompletionLifecycleIntentKind> {
    let mut quiescing = None;
    for event in events {
        match event.kind {
            MobEventKind::PlacedCompletionLifecycleQuiesceStarted { intent } => {
                quiescing = Some(intent);
            }
            MobEventKind::PlacedCompletionLifecycleQuiesceEnded { .. } | MobEventKind::MobReset => {
                quiescing = None;
            }
            _ => {}
        }
    }
    quiescing
}

#[cfg(feature = "runtime-adapter")]
fn apply_recovered_placed_completion_lifecycle_intent(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    intent: Option<mob_dsl::PlacedCompletionLifecycleIntentKind>,
) -> Result<(), MobError> {
    if let Some(intent) = intent
        && authority.state().placed_completion_lifecycle_intent != Some(intent)
    {
        apply_seeded_mob_input(
            authority,
            mob_dsl::MobMachineInput::BeginPlacedCompletionLifecycleQuiesce { intent },
            "recover_placed_completion_quiesce",
        )?;
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PlacedKickoffRecoveryKey {
    agent_identity: String,
    host_id: String,
    host_binding_generation: u64,
    member_session_id: String,
    generation: u64,
    fence_token: u64,
    input_id: String,
    objective_id: String,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PlacedKickoffTurnKey {
    agent_identity: String,
    host_id: String,
    generation: u64,
    fence_token: u64,
    input_id: String,
}

#[cfg(feature = "runtime-adapter")]
impl From<&crate::event::PlacedKickoffObligationEvent> for PlacedKickoffTurnKey {
    fn from(obligation: &crate::event::PlacedKickoffObligationEvent) -> Self {
        Self {
            agent_identity: obligation.agent_identity.to_string(),
            host_id: obligation.host_id.clone(),
            generation: obligation.generation.get(),
            fence_token: obligation.fence_token.get(),
            input_id: obligation.input_id.clone(),
        }
    }
}

#[cfg(feature = "runtime-adapter")]
impl From<&PlacedKickoffRecoveryKey> for PlacedKickoffTurnKey {
    fn from(obligation: &PlacedKickoffRecoveryKey) -> Self {
        Self {
            agent_identity: obligation.agent_identity.clone(),
            host_id: obligation.host_id.clone(),
            generation: obligation.generation,
            fence_token: obligation.fence_token,
            input_id: obligation.input_id.clone(),
        }
    }
}

#[cfg(feature = "runtime-adapter")]
impl PlacedKickoffRecoveryKey {
    fn from_event(obligation: &crate::event::PlacedKickoffObligationEvent) -> Self {
        Self {
            agent_identity: obligation.agent_identity.to_string(),
            host_id: obligation.host_id.clone(),
            host_binding_generation: obligation.host_binding_generation,
            member_session_id: obligation.member_session_id.clone(),
            generation: obligation.generation.get(),
            fence_token: obligation.fence_token.get(),
            input_id: obligation.input_id.clone(),
            objective_id: obligation.objective_id.to_string(),
        }
    }
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone)]
struct RecoveredPlacedKickoffResolution {
    outcome: crate::event::PlacedKickoffHostOutcomeEvent,
    kickoff: crate::roster::MobMemberKickoffSnapshot,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone)]
struct RecoveredPlacedKickoffRejection {
    error: String,
    kickoff: crate::roster::MobMemberKickoffSnapshot,
}

#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Default)]
struct PlacedKickoffRecoveryChain {
    obligation: Option<crate::event::PlacedKickoffObligationEvent>,
    recorded: bool,
    recorded_cursor: Option<u64>,
    resolved: Option<RecoveredPlacedKickoffResolution>,
    rejected_no_effect: Option<RecoveredPlacedKickoffRejection>,
    acknowledged: bool,
    disposed: Option<crate::roster::MobMemberKickoffSnapshot>,
}

#[cfg(feature = "runtime-adapter")]
fn paired_kickoff_snapshot<'a>(
    events: &'a [crate::event::MobEvent],
    event_index: usize,
    identity: &AgentIdentity,
    expected: Option<&crate::roster::MobMemberKickoffSnapshot>,
    carrier: &str,
) -> Result<&'a crate::roster::MobMemberKickoffSnapshot, MobError> {
    let Some(next) = events.get(event_index + 1) else {
        return Err(MobError::Internal(format!(
            "{carrier} at the end of the mob event log has no atomic kickoff projection"
        )));
    };
    let MobEventKind::MemberKickoffUpdated { member, kickoff } = &next.kind else {
        return Err(MobError::Internal(format!(
            "{carrier} is not immediately followed by its atomic kickoff projection"
        )));
    };
    if member != identity || expected.is_some_and(|expected| expected != kickoff) {
        return Err(MobError::Internal(format!(
            "{carrier} kickoff projection does not exactly match its custody carrier"
        )));
    }
    Ok(kickoff)
}

#[cfg(feature = "runtime-adapter")]
fn collect_placed_kickoff_recovery_chains(
    events: &[crate::event::MobEvent],
) -> Result<BTreeMap<PlacedKickoffRecoveryKey, PlacedKickoffRecoveryChain>, MobError> {
    let mut chains = BTreeMap::<PlacedKickoffRecoveryKey, PlacedKickoffRecoveryChain>::new();
    let mut by_input = BTreeMap::<PlacedKickoffTurnKey, PlacedKickoffRecoveryKey>::new();

    for (event_index, event) in events.iter().enumerate() {
        let (obligation, phase) = match &event.kind {
            MobEventKind::PlacedKickoffObligationRecorded { obligation } => (obligation, 0_u8),
            MobEventKind::PlacedKickoffOutcomeResolved { obligation, .. } => (obligation, 1_u8),
            MobEventKind::PlacedKickoffRejectedNoEffect { obligation, .. } => (obligation, 2_u8),
            MobEventKind::PlacedKickoffOutcomeAcknowledged { obligation } => (obligation, 3_u8),
            MobEventKind::PlacedKickoffOutcomeDisposed { obligation } => (obligation, 4_u8),
            _ => continue,
        };
        let key = PlacedKickoffRecoveryKey::from_event(obligation);
        let turn_key = PlacedKickoffTurnKey::from(obligation);
        if let Some(existing) = by_input.get(&turn_key)
            && existing != &key
        {
            return Err(MobError::Internal(format!(
                "placed kickoff input id '{}' is reused by conflicting custody tuples",
                obligation.input_id
            )));
        }
        by_input.insert(turn_key, key.clone());
        let chain = chains.entry(key).or_default();
        if chain
            .obligation
            .as_ref()
            .is_some_and(|existing| existing != obligation)
        {
            return Err(MobError::Internal(format!(
                "placed kickoff input id '{}' names conflicting obligations",
                obligation.input_id
            )));
        }
        chain.obligation = Some(obligation.clone());
        match phase {
            0 => {
                if chain.recorded {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' has duplicate Record carriers",
                        obligation.input_id
                    )));
                }
                let kickoff = paired_kickoff_snapshot(
                    events,
                    event_index,
                    &obligation.agent_identity,
                    None,
                    "PlacedKickoffObligationRecorded",
                )?;
                if kickoff.objective_id != Some(obligation.objective_id)
                    || kickoff.phase != crate::roster::MobMemberKickoffPhase::Starting
                    || kickoff.error.is_some()
                {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' Record has a non-Starting or mismatched kickoff projection",
                        obligation.input_id
                    )));
                }
                chain.recorded = true;
                chain.recorded_cursor = Some(event.cursor);
            }
            1 => {
                let MobEventKind::PlacedKickoffOutcomeResolved {
                    outcome, kickoff, ..
                } = &event.kind
                else {
                    return Err(MobError::Internal(
                        "placed kickoff recovery phase lost its Resolve carrier".to_string(),
                    ));
                };
                if chain.resolved.is_some() || chain.rejected_no_effect.is_some() {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' has duplicate/conflicting terminal carriers",
                        obligation.input_id
                    )));
                }
                if !chain.recorded || chain.acknowledged || chain.disposed.is_some() {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' resolved outside its recorded Pending custody",
                        obligation.input_id
                    )));
                }
                paired_kickoff_snapshot(
                    events,
                    event_index,
                    &obligation.agent_identity,
                    Some(kickoff),
                    "PlacedKickoffOutcomeResolved",
                )?;
                validate_recovered_kickoff_resolution(obligation, outcome, kickoff)?;
                chain.resolved = Some(RecoveredPlacedKickoffResolution {
                    outcome: outcome.clone(),
                    kickoff: kickoff.clone(),
                });
            }
            2 => {
                let MobEventKind::PlacedKickoffRejectedNoEffect { error, kickoff, .. } =
                    &event.kind
                else {
                    return Err(MobError::Internal(
                        "placed kickoff recovery phase lost its no-effect rejection carrier"
                            .to_string(),
                    ));
                };
                if chain.resolved.is_some() || chain.rejected_no_effect.is_some() {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' has duplicate/conflicting terminal carriers",
                        obligation.input_id
                    )));
                }
                if !chain.recorded || chain.acknowledged || chain.disposed.is_some() {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' rejection is outside its recorded Pending custody",
                        obligation.input_id
                    )));
                }
                paired_kickoff_snapshot(
                    events,
                    event_index,
                    &obligation.agent_identity,
                    Some(kickoff),
                    "PlacedKickoffRejectedNoEffect",
                )?;
                validate_recovered_kickoff_rejection(obligation, error, kickoff)?;
                chain.rejected_no_effect = Some(RecoveredPlacedKickoffRejection {
                    error: error.clone(),
                    kickoff: kickoff.clone(),
                });
            }
            3 => {
                if chain.acknowledged {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' has duplicate ACK carriers",
                        obligation.input_id
                    )));
                }
                if !chain.recorded
                    || chain.resolved.is_none()
                    || chain.rejected_no_effect.is_some()
                    || chain.disposed.is_some()
                {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' ACK is outside Resolved custody",
                        obligation.input_id
                    )));
                }
                chain.acknowledged = true;
            }
            4 => {
                if chain.disposed.is_some() {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' has duplicate Dispose carriers",
                        obligation.input_id
                    )));
                }
                if !chain.recorded || chain.acknowledged || chain.rejected_no_effect.is_some() {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' Dispose is outside active host custody",
                        obligation.input_id
                    )));
                }
                let kickoff = paired_kickoff_snapshot(
                    events,
                    event_index,
                    &obligation.agent_identity,
                    None,
                    "PlacedKickoffOutcomeDisposed",
                )?;
                validate_recovered_kickoff_snapshot(obligation, kickoff)?;
                if let Some(resolved) = chain.resolved.as_ref()
                    && (resolved.kickoff.objective_id != kickoff.objective_id
                        || resolved.kickoff.phase != kickoff.phase
                        || resolved.kickoff.error != kickoff.error)
                {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' Dispose changes its resolved terminal",
                        obligation.input_id
                    )));
                }
                if chain.resolved.is_none()
                    && kickoff.phase != crate::roster::MobMemberKickoffPhase::Cancelled
                {
                    return Err(MobError::Internal(format!(
                        "placed kickoff '{}' pending Dispose is not Cancelled",
                        obligation.input_id
                    )));
                }
                chain.disposed = Some(kickoff.clone());
            }
            _ => {
                return Err(MobError::Internal(
                    "placed kickoff recovery produced an unknown custody phase".to_string(),
                ));
            }
        }
    }

    for chain in chains.values() {
        let obligation = chain.obligation.as_ref().ok_or_else(|| {
            MobError::Internal("placed kickoff recovery chain has no obligation".to_string())
        })?;
        if !chain.recorded {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' has a custody phase without its Record carrier",
                obligation.input_id
            )));
        }
        if chain.acknowledged && chain.resolved.is_none() {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' has an ACK without a resolved host terminal",
                obligation.input_id
            )));
        }
        if chain.acknowledged && chain.disposed.is_some() {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' is both ACKed and disposed",
                obligation.input_id
            )));
        }
        if chain.rejected_no_effect.is_some()
            && (chain.resolved.is_some() || chain.acknowledged || chain.disposed.is_some())
        {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' has a no-effect rejection mixed with host custody",
                obligation.input_id
            )));
        }
    }
    Ok(chains)
}

#[cfg(feature = "runtime-adapter")]
fn current_placed_spawn_event_cursor(
    events: &[crate::event::MobEvent],
    carrier: &crate::store::MobPlacedSpawnCarrierRecord,
) -> Result<u64, MobError> {
    events
        .iter()
        .find_map(|event| match &event.kind {
            MobEventKind::MemberSpawned(spawned)
                if spawned.placed_spawn_id() == Some(&carrier.spawn_id)
                    && spawned.agent_identity.as_str() == carrier.agent_identity
                    && spawned.generation.get() == carrier.generation =>
            {
                Some(event.cursor)
            }
            _ => None,
        })
        .ok_or_else(|| {
            MobError::Internal(format!(
                "current placed carrier '{}' has no exact MemberSpawned recovery cursor",
                carrier.spawn_id
            ))
        })
}

#[cfg(feature = "runtime-adapter")]
fn latest_kickoff_after_spawn<'a>(
    events: &'a [crate::event::MobEvent],
    spawn_cursor: u64,
    identity: &AgentIdentity,
) -> Option<&'a crate::roster::MobMemberKickoffSnapshot> {
    events.iter().rev().find_map(|event| {
        if event.cursor <= spawn_cursor {
            return None;
        }
        match &event.kind {
            MobEventKind::MemberKickoffUpdated { member, kickoff } if member == identity => {
                Some(kickoff)
            }
            _ => None,
        }
    })
}

#[cfg(feature = "runtime-adapter")]
fn validate_recovered_kickoff_snapshot(
    obligation: &crate::event::PlacedKickoffObligationEvent,
    kickoff: &crate::roster::MobMemberKickoffSnapshot,
) -> Result<(), MobError> {
    if kickoff.objective_id != Some(obligation.objective_id) {
        return Err(MobError::Internal(format!(
            "placed kickoff '{}' terminal objective does not match custody",
            obligation.input_id
        )));
    }
    match kickoff.phase {
        crate::roster::MobMemberKickoffPhase::Started
        | crate::roster::MobMemberKickoffPhase::CallbackPending
        | crate::roster::MobMemberKickoffPhase::Cancelled => {
            if kickoff.error.is_some() {
                return Err(MobError::Internal(format!(
                    "placed kickoff '{}' non-failure terminal carries an error",
                    obligation.input_id
                )));
            }
        }
        crate::roster::MobMemberKickoffPhase::Failed => {
            if kickoff.error.is_none() {
                return Err(MobError::Internal(format!(
                    "placed kickoff '{}' failure terminal has no error",
                    obligation.input_id
                )));
            }
        }
        crate::roster::MobMemberKickoffPhase::Pending
        | crate::roster::MobMemberKickoffPhase::Starting => {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' outcome carrier is not terminal",
                obligation.input_id
            )));
        }
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
fn validate_recovered_kickoff_resolution(
    obligation: &crate::event::PlacedKickoffObligationEvent,
    outcome: &crate::event::PlacedKickoffHostOutcomeEvent,
    kickoff: &crate::roster::MobMemberKickoffSnapshot,
) -> Result<(), MobError> {
    validate_recovered_kickoff_snapshot(obligation, kickoff)?;
    use crate::event::PlacedKickoffHostOutcomeEvent;
    use crate::roster::MobMemberKickoffPhase;

    // Stop owns the public lifecycle race, but not the host-terminal fact.
    // Any exact host outcome can therefore pair with Cancelled; recovery
    // replays cancellation first and the outcome through its generated
    // AfterCancellation arm.
    if kickoff.phase == MobMemberKickoffPhase::Cancelled {
        return Ok(());
    }
    let exact = match outcome {
        PlacedKickoffHostOutcomeEvent::InteractionComplete => {
            kickoff.phase == MobMemberKickoffPhase::Started && kickoff.error.is_none()
        }
        PlacedKickoffHostOutcomeEvent::InteractionCallbackPending => {
            kickoff.phase == MobMemberKickoffPhase::CallbackPending && kickoff.error.is_none()
        }
        PlacedKickoffHostOutcomeEvent::InteractionFailed { error } => {
            kickoff.phase == MobMemberKickoffPhase::Failed
                && kickoff.error.as_deref() == Some(error.as_str())
        }
        PlacedKickoffHostOutcomeEvent::InteractionCancelled => {
            kickoff.phase == MobMemberKickoffPhase::Cancelled && kickoff.error.is_none()
        }
    };
    if !exact {
        return Err(MobError::Internal(format!(
            "placed kickoff '{}' host outcome does not match its lifecycle projection",
            obligation.input_id
        )));
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
fn validate_recovered_kickoff_rejection(
    obligation: &crate::event::PlacedKickoffObligationEvent,
    error: &str,
    kickoff: &crate::roster::MobMemberKickoffSnapshot,
) -> Result<(), MobError> {
    validate_recovered_kickoff_snapshot(obligation, kickoff)?;
    if error.is_empty() {
        return Err(MobError::Internal(format!(
            "placed kickoff '{}' no-effect rejection has an empty error",
            obligation.input_id
        )));
    }
    let exact = match kickoff.phase {
        crate::roster::MobMemberKickoffPhase::Failed => kickoff.error.as_deref() == Some(error),
        // Cancellation wins only the public lifecycle projection; retain the
        // exact authenticated rejection detail separately for replay.
        crate::roster::MobMemberKickoffPhase::Cancelled => kickoff.error.is_none(),
        _ => false,
    };
    if !exact {
        return Err(MobError::Internal(format!(
            "placed kickoff '{}' no-effect rejection does not match its lifecycle projection",
            obligation.input_id
        )));
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
fn apply_recovered_placed_kickoff_terminal(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    obligation: mob_dsl::PlacedKickoffObligation,
    resolution: &RecoveredPlacedKickoffResolution,
) -> Result<(), MobError> {
    if resolution.kickoff.phase == crate::roster::MobMemberKickoffPhase::Cancelled {
        apply_seeded_mob_input(
            authority,
            mob_dsl::MobMachineInput::KickoffCancelRequested {
                member_id: obligation.agent_identity.clone(),
            },
            "recover_cancelled_placed_kickoff_before_host_terminal",
        )?;
    }
    let input = match &resolution.outcome {
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionComplete => {
            mob_dsl::MobMachineInput::ResolvePlacedKickoffStarted { obligation }
        }
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionCallbackPending => {
            mob_dsl::MobMachineInput::ResolvePlacedKickoffCallbackPending { obligation }
        }
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionFailed { error } => {
            mob_dsl::MobMachineInput::ResolvePlacedKickoffFailed {
                obligation,
                error: error.clone(),
            }
        }
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionCancelled => {
            mob_dsl::MobMachineInput::ResolvePlacedKickoffCancelled { obligation }
        }
    };
    apply_seeded_mob_input(authority, input, "recover_placed_kickoff_terminal")
}

#[cfg(feature = "runtime-adapter")]
fn apply_recovered_placed_kickoff_rejection(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    obligation: mob_dsl::PlacedKickoffObligation,
    rejection: &RecoveredPlacedKickoffRejection,
) -> Result<(), MobError> {
    if rejection.kickoff.phase == crate::roster::MobMemberKickoffPhase::Cancelled {
        apply_seeded_mob_input(
            authority,
            mob_dsl::MobMachineInput::KickoffCancelRequested {
                member_id: obligation.agent_identity.clone(),
            },
            "recover_cancelled_placed_kickoff_rejection",
        )?;
    }
    apply_seeded_mob_input(
        authority,
        mob_dsl::MobMachineInput::RejectPlacedKickoffBeforeAdmission {
            obligation,
            error: rejection.error.clone(),
        },
        "recover_placed_kickoff_rejection",
    )
}

#[cfg(feature = "runtime-adapter")]
fn finalized_placed_kickoff_recovery_signal(
    obligation: mob_dsl::PlacedKickoffObligation,
    chain: &PlacedKickoffRecoveryChain,
) -> Result<Option<mob_dsl::MobMachineSignal>, MobError> {
    let resolved_outcome = |resolution: &RecoveredPlacedKickoffResolution| match &resolution.outcome
    {
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionComplete => {
            (mob_dsl::PlacedKickoffOutcomeKind::Started, None)
        }
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionCallbackPending => {
            (mob_dsl::PlacedKickoffOutcomeKind::CallbackPending, None)
        }
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionFailed { error } => (
            mob_dsl::PlacedKickoffOutcomeKind::Failed,
            Some(error.clone()),
        ),
        crate::event::PlacedKickoffHostOutcomeEvent::InteractionCancelled => {
            (mob_dsl::PlacedKickoffOutcomeKind::Cancelled, None)
        }
    };
    let (outcome_kind, outcome_error, closure_kind) =
        if let Some(rejection) = chain.rejected_no_effect.as_ref() {
            (
                mob_dsl::PlacedKickoffOutcomeKind::RejectedNoEffect,
                Some(rejection.error.clone()),
                mob_dsl::PlacedKickoffClosureKind::RejectedNoEffect,
            )
        } else if chain.acknowledged {
            let resolution = chain.resolved.as_ref().ok_or_else(|| {
                MobError::Internal(format!(
                    "placed kickoff '{}' ACK recovery has no exact host terminal",
                    obligation.input_id.0
                ))
            })?;
            let (kind, error) = resolved_outcome(resolution);
            (kind, error, mob_dsl::PlacedKickoffClosureKind::Acknowledged)
        } else if chain.disposed.is_some() {
            let (kind, error) = chain.resolved.as_ref().map_or(
                (mob_dsl::PlacedKickoffOutcomeKind::Disposed, None),
                resolved_outcome,
            );
            (kind, error, mob_dsl::PlacedKickoffClosureKind::Disposed)
        } else {
            return Ok(None);
        };
    Ok(Some(
        mob_dsl::MobMachineSignal::RecoverFinalizedPlacedKickoff {
            obligation,
            outcome_kind,
            outcome_error,
            closure_kind,
        },
    ))
}

/// Join exact current committed autonomous carriers to their public custody
/// chains. Missing Record+Starting projection is repaired atomically from the
/// private carrier before any actor/replay worker exists.
#[cfg(feature = "runtime-adapter")]
async fn recover_placed_kickoff_outcome_custody(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    event_store: &Arc<dyn crate::store::MobEventStore>,
    mob_id: &MobId,
    events: &mut Vec<crate::event::MobEvent>,
    carriers: &PlacedCarrierRecoveryPlan,
) -> Result<(), MobError> {
    let mut epoch_start = events
        .iter()
        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
        .map_or(0, |position| position + 1);
    let mut chains = collect_placed_kickoff_recovery_chains(&events[epoch_start..])?;
    let mut current_keys = BTreeSet::<PlacedKickoffRecoveryKey>::new();

    for entry in &carriers.entries {
        if entry.disposition != PlacedCarrierRecoveryDisposition::CommittedCurrent
            || entry.record.spec.profile.runtime_mode
                != meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost
        {
            continue;
        }
        let expected =
            super::placed_kickoff_reconciler::obligation_event_from_carrier(&entry.record)?;
        let key = PlacedKickoffRecoveryKey::from_event(&expected);
        let spawn_cursor = current_placed_spawn_event_cursor(events, &entry.record)?;
        if !current_keys.insert(key.clone()) {
            return Err(MobError::Internal(format!(
                "duplicate current placed kickoff carrier for '{}'",
                expected.agent_identity
            )));
        }
        // A plain resume whose member host reported the adopted session's
        // first turn as started waived its kickoff: there is nothing to
        // repair. A waived kickoff never records custody, so a chain for it
        // fails closed.
        if entry.record.waives_first_turn() {
            if chains.contains_key(&key) {
                return Err(MobError::Internal(format!(
                    "waived placed kickoff '{}' has custody history",
                    expected.input_id
                )));
            }
            continue;
        }
        if let Some(chain) = chains.get(&key) {
            if chain
                .recorded_cursor
                .is_none_or(|recorded_cursor| recorded_cursor <= spawn_cursor)
            {
                return Err(MobError::Internal(format!(
                    "placed kickoff '{}' Record does not follow its exact current MemberSpawned",
                    expected.input_id
                )));
            }
            continue;
        }
        let expected_turn_key = PlacedKickoffTurnKey::from(&expected);
        if chains
            .keys()
            .any(|candidate| PlacedKickoffTurnKey::from(candidate) == expected_turn_key)
        {
            return Err(MobError::Internal(format!(
                "current placed kickoff input '{}' conflicts with public history",
                expected.input_id
            )));
        }
        let latest_kickoff =
            latest_kickoff_after_spawn(events, spawn_cursor, &expected.agent_identity);
        if latest_kickoff.is_some_and(|kickoff| {
            matches!(
                kickoff.phase,
                crate::roster::MobMemberKickoffPhase::Started
                    | crate::roster::MobMemberKickoffPhase::CallbackPending
                    | crate::roster::MobMemberKickoffPhase::Failed
                    | crate::roster::MobMemberKickoffPhase::Cancelled
            )
        }) {
            // A terminal from the pre-custody implementation is already
            // settled. Never replay model-visible work merely to retrofit an
            // ACK protocol that did not exist when it ran.
            continue;
        }
        if let Some(kickoff) = latest_kickoff
            && kickoff
                .objective_id
                .is_some_and(|objective| objective != expected.objective_id)
        {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' lifecycle objective conflicts with its durable intent",
                expected.agent_identity
            )));
        }
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(&expected.agent_identity);
        if let Some(existing) = authority
            .state()
            .member_kickoff_objective_ids
            .get(&dsl_identity)
            && existing != &expected.objective_id.to_string()
        {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' objective conflicts with its durable intent",
                expected.agent_identity
            )));
        }
        let kickoff = crate::roster::MobMemberKickoffSnapshot {
            objective_id: Some(expected.objective_id),
            phase: crate::roster::MobMemberKickoffPhase::Starting,
            error: None,
            updated_at: meerkat_core::time_compat::SystemTime::now(),
        };
        let batch = vec![
            NewMobEvent {
                mob_id: mob_id.clone(),
                timestamp: None,
                kind: MobEventKind::PlacedKickoffObligationRecorded {
                    obligation: expected.clone(),
                },
            },
            NewMobEvent {
                mob_id: mob_id.clone(),
                timestamp: None,
                kind: MobEventKind::MemberKickoffUpdated {
                    member: expected.agent_identity.clone(),
                    kickoff,
                },
            },
        ];
        match event_store.append_batch(batch).await {
            Ok(appended) => events.extend(appended),
            Err(error) => {
                // Handle a write-then-error backend by re-reading before
                // failing. The actor must never start while Record durability
                // is uncertain.
                let replayed = event_store
                    .replay_all()
                    .await?
                    .into_iter()
                    .filter(|event| &event.mob_id == mob_id)
                    .collect::<Vec<_>>();
                let replayed_epoch_start = replayed
                    .iter()
                    .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
                    .map_or(0, |position| position + 1);
                let replayed_chains =
                    collect_placed_kickoff_recovery_chains(&replayed[replayed_epoch_start..])?;
                if !replayed_chains.contains_key(&key) {
                    return Err(MobError::Internal(format!(
                        "placed kickoff Record repair for '{}' failed and is not durably observable: {error}",
                        expected.agent_identity
                    )));
                }
                *events = replayed;
                epoch_start = replayed_epoch_start;
            }
        }
        chains = collect_placed_kickoff_recovery_chains(&events[epoch_start..])?;
    }

    // A nonfinal public chain with no current exact carrier has lost its only
    // replay-complete prompt or residency authority. Final historical chains
    // remain valid audit history after normal carrier deletion.
    for (key, chain) in &chains {
        let finalized =
            chain.acknowledged || chain.disposed.is_some() || chain.rejected_no_effect.is_some();
        if !finalized && !current_keys.contains(key) {
            return Err(MobError::Internal(format!(
                "nonfinal placed kickoff '{}' has no exact current committed carrier",
                key.input_id
            )));
        }
    }

    for entry in &carriers.entries {
        if entry.disposition != PlacedCarrierRecoveryDisposition::CommittedCurrent
            || entry.record.spec.profile.runtime_mode
                != meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost
        {
            continue;
        }
        let expected =
            super::placed_kickoff_reconciler::obligation_event_from_carrier(&entry.record)?;
        let key = PlacedKickoffRecoveryKey::from_event(&expected);
        let Some(chain) = chains.get(&key) else {
            // Settled legacy terminal, handled above.
            continue;
        };
        let spawn_cursor = current_placed_spawn_event_cursor(events, &entry.record)?;
        let latest_kickoff = latest_kickoff_after_spawn(
            events,
            spawn_cursor,
            &expected.agent_identity,
        )
        .ok_or_else(|| {
            MobError::Internal(format!(
                "placed kickoff '{}' custody has no generation-current lifecycle projection",
                expected.input_id
            ))
        })?;
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(&expected.agent_identity);
        if let Some(existing) = authority
            .state()
            .member_kickoff_objective_ids
            .get(&dsl_identity)
            && existing != &expected.objective_id.to_string()
        {
            return Err(MobError::Internal(format!(
                "placed kickoff '{}' objective conflicts with its exact custody",
                expected.agent_identity
            )));
        }
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::RecoverObjectiveBinding {
                member_id: dsl_identity.clone(),
                objective_id: expected.objective_id.to_string(),
            },
            "recover_placed_kickoff_objective",
        )?;
        let obligation = super::remote_flow_ticket::placed_kickoff_obligation_from_event(&expected);
        if let Some(finalized) =
            finalized_placed_kickoff_recovery_signal(obligation.clone(), chain)?
        {
            // Finalized audit/tombstone truth has no live host custody. Restore
            // it in one generated recovery transition so a revoked/dormant
            // carrier does not have to satisfy the live Start routing guards.
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::RecoverMemberKickoff {
                    member_id: obligation.agent_identity.clone(),
                    phase: dsl_kickoff_phase(latest_kickoff.phase),
                    error: latest_kickoff.error.clone(),
                },
                "recover_finalized_placed_kickoff_public_terminal",
            )?;
            apply_seeded_mob_signal(authority, finalized, "recover_finalized_placed_kickoff")?;
            continue;
        }
        let recovered_cancelled =
            latest_kickoff.phase == crate::roster::MobMemberKickoffPhase::Cancelled;
        if chain.resolved.is_none()
            && chain.rejected_no_effect.is_none()
            && matches!(
                latest_kickoff.phase,
                crate::roster::MobMemberKickoffPhase::Started
                    | crate::roster::MobMemberKickoffPhase::CallbackPending
                    | crate::roster::MobMemberKickoffPhase::Failed
                    | crate::roster::MobMemberKickoffPhase::Cancelled
            )
            && !recovered_cancelled
        {
            return Err(MobError::Internal(format!(
                "pending placed kickoff '{}' conflicts with a non-cancelled terminal lifecycle projection",
                expected.input_id
            )));
        }
        // Public lifecycle replay may already show Starting or a terminal.
        // Rewind only the generated projection to Pending, then replay the
        // exact custody chain through the same guarded inputs as live code.
        apply_seeded_mob_signal(
            authority,
            mob_dsl::MobMachineSignal::RecoverMemberKickoff {
                member_id: dsl_identity,
                phase: mob_dsl::KickoffPhase::Pending,
                error: None,
            },
            "recover_placed_kickoff_pending_base",
        )?;
        apply_seeded_mob_input(
            authority,
            mob_dsl::MobMachineInput::StartPlacedKickoff {
                obligation: obligation.clone(),
            },
            "recover_placed_kickoff_record",
        )?;
        if recovered_cancelled && chain.resolved.is_none() && chain.rejected_no_effect.is_none() {
            apply_seeded_mob_input(
                authority,
                mob_dsl::MobMachineInput::KickoffCancelRequested {
                    member_id: mob_dsl::AgentIdentity::from_domain(&expected.agent_identity),
                },
                "recover_cancelled_pending_placed_kickoff",
            )?;
        }
        if let Some(resolution) = chain.resolved.as_ref() {
            validate_recovered_kickoff_resolution(
                &expected,
                &resolution.outcome,
                &resolution.kickoff,
            )?;
            apply_recovered_placed_kickoff_terminal(authority, obligation.clone(), resolution)?;
        } else if let Some(rejection) = chain.rejected_no_effect.as_ref() {
            validate_recovered_kickoff_rejection(&expected, &rejection.error, &rejection.kickoff)?;
            apply_recovered_placed_kickoff_rejection(authority, obligation.clone(), rejection)?;
        }
        if chain.acknowledged {
            apply_seeded_mob_input(
                authority,
                mob_dsl::MobMachineInput::AcknowledgePlacedKickoffOutcome {
                    obligation: obligation.clone(),
                },
                "recover_placed_kickoff_acknowledged",
            )?;
        }
        if chain.disposed.is_some() {
            apply_seeded_mob_input(
                authority,
                mob_dsl::MobMachineInput::DisposePlacedKickoffObligation { obligation },
                "recover_placed_kickoff_disposed",
            )?;
        }
    }
    Ok(())
}

pub(super) async fn converge_recovered_active_flow_run(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    run_store: Arc<dyn crate::store::MobRunStore>,
    terminalization: &super::terminalization::FlowTerminalizationAuthority,
    run_id: crate::ids::RunId,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;
    use crate::run::{MobMachineFlowRunCommand, MobRunStatus, flow_run};

    start_recovered_flow_run_if_pending(authority, run_store.clone(), &run_id).await?;
    cancel_recovered_unfinished_steps(authority, run_store.clone(), &run_id).await?;

    let before_terminal = run_store
        .get_run(&run_id)
        .await?
        .ok_or_else(|| MobError::RunNotFound(run_id.clone()))?;
    if !crate::run::mob_machine_run_status_is_terminal(
        &before_terminal.run_id,
        &before_terminal.status,
    )? {
        // Terminal status and terminal event commit through the store's
        // combined seam (single SQLite transaction on durable storage) so
        // recovery cannot split terminal truth either. This convergence runs
        // only for a replayed-active run with no surviving execution custody
        // (the process that was executing it is gone), so the terminal event
        // carries that typed cause instead of posing as an ordinary cancel.
        let _ = commit_recovered_flow_run_command(
            authority,
            run_store.clone(),
            &run_id,
            MobMachineFlowRunCommand::TerminalizeCanceled(flow_run::inputs::TerminalizeCanceled {}),
            Some(MobRunStatus::Canceled),
            Some((
                terminalization,
                super::terminalization::TerminalizationTarget::Canceled {
                    cause: Some(crate::event::FlowCancelClass::ExecutionCustodyLost),
                },
                before_terminal.flow_id.clone(),
            )),
            "resume_recovered_flow_terminalize_canceled",
        )
        .await?;
    }

    apply_recovered_flow_signal(
        authority,
        mob_dsl::MobMachineSignal::CompleteFlow,
        "resume_recovered_flow_complete",
    )?;
    apply_recovered_flow_signal(
        authority,
        mob_dsl::MobMachineSignal::FinishRun,
        "resume_recovered_flow_finish",
    )?;
    Ok(())
}

async fn start_recovered_flow_run_if_pending(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    run_store: Arc<dyn crate::store::MobRunStore>,
    run_id: &crate::ids::RunId,
) -> Result<(), MobError> {
    use crate::run::{MobMachineFlowRunCommand, MobRunStatus, flow_run};

    let run = run_store
        .get_run(run_id)
        .await?
        .ok_or_else(|| MobError::RunNotFound(run_id.clone()))?;
    if run.status != MobRunStatus::Pending {
        return Ok(());
    }
    let _ = commit_recovered_flow_run_command(
        authority,
        run_store,
        run_id,
        MobMachineFlowRunCommand::StartRun(flow_run::inputs::StartRun {}),
        Some(MobRunStatus::Running),
        None,
        "resume_recovered_flow_start",
    )
    .await?;
    Ok(())
}

async fn cancel_recovered_unfinished_steps(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    run_store: Arc<dyn crate::store::MobRunStore>,
    run_id: &crate::ids::RunId,
) -> Result<(), MobError> {
    use crate::run::{MobMachineFlowRunCommand, flow_run};

    let run = run_store
        .get_run(run_id)
        .await?
        .ok_or_else(|| MobError::RunNotFound(run_id.clone()))?;
    for step_id in run.ordered_steps()? {
        let is_terminal = run
            .flow_state
            .step_status
            .get(&step_id)
            .and_then(|status| *status)
            .is_some_and(|status| {
                matches!(
                    status,
                    flow_run::StepRunStatus::Completed
                        | flow_run::StepRunStatus::Failed
                        | flow_run::StepRunStatus::Skipped
                        | flow_run::StepRunStatus::Canceled
                )
            });
        if is_terminal {
            continue;
        }
        let _ = commit_recovered_flow_run_command(
            authority,
            run_store.clone(),
            run_id,
            MobMachineFlowRunCommand::CancelStep(flow_run::inputs::CancelStep { step_id }),
            None,
            None,
            "resume_recovered_flow_cancel_step",
        )
        .await?;
    }
    Ok(())
}

async fn commit_recovered_flow_run_command(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    run_store: Arc<dyn crate::store::MobRunStore>,
    run_id: &crate::ids::RunId,
    command: crate::run::MobMachineFlowRunCommand,
    next_status: Option<crate::run::MobRunStatus>,
    terminalization: Option<(
        &super::terminalization::FlowTerminalizationAuthority,
        super::terminalization::TerminalizationTarget,
        crate::ids::FlowId,
    )>,
    context: &'static str,
) -> Result<bool, MobError> {
    use crate::machines::mob_machine as mob_dsl;
    use crate::run::{MobMachineFlowAuthorityToken, apply_mob_machine_flow_run_command};

    let authority_input = command.authority_input(run_id);
    for attempt in 0..5u32 {
        let run = run_store
            .get_run(run_id)
            .await?
            .ok_or_else(|| MobError::RunNotFound(run_id.clone()))?;
        if crate::run::mob_machine_run_status_is_terminal(&run.run_id, &run.status)? {
            return Ok(false);
        }

        let mut prepared = mob_dsl::MobMachineAuthority::recover_from_state(
            authority.state().clone(),
        )
        .map_err(|error| {
            MobError::Internal(format!(
                "MobMachine recovered flow authority ({context}) could not recover state: {error}"
            ))
        })?;
        let input_debug = format!("{authority_input:?}");
        let transition =
            mob_dsl::MobMachineMutator::apply(&mut prepared, authority_input.clone()).map_err(
                |error| {
                    MobError::Internal(format!(
                        "MobMachine recovered flow authority ({context}) rejected {input_debug}: {error}"
                    ))
                },
            )?;
        let token =
            MobMachineFlowAuthorityToken::from_accepted_mob_machine_input(&authority_input)?;
        let outcome = apply_mob_machine_flow_run_command(
            &run.flow_state,
            prepared.state(),
            run_id,
            command.clone(),
            token,
            transition.effects(),
        )?;

        let won = match (&next_status, &terminalization) {
            (Some(_), Some((terminalization, target, flow_id))) => terminalization
                .commit_terminalization_with_snapshot(
                    run_id,
                    flow_id.clone(),
                    target.clone(),
                    run.status.clone(),
                    &run.flow_state,
                    &outcome.next_state,
                    vec![authority_input.clone()],
                )
                .await?
                .is_some(),
            (Some(next_status), None) => {
                run_store
                    .cas_run_snapshot_with_authority(
                        run_id,
                        run.status.clone(),
                        &run.flow_state,
                        next_status.clone(),
                        &outcome.next_state,
                        vec![authority_input.clone()],
                    )
                    .await?
            }
            (None, _) => {
                run_store
                    .cas_flow_state_with_authority(
                        run_id,
                        &run.flow_state,
                        &outcome.next_state,
                        vec![authority_input.clone()],
                    )
                    .await?
            }
        };
        if won {
            *authority = prepared;
            return Ok(true);
        }
        if attempt < 4 {
            tracing::debug!(attempt, context, "recovered flow CAS contention, retrying");
        }
    }
    Err(MobError::Internal(format!(
        "{context}: CAS contention after 5 attempts for recovered run {run_id}"
    )))
}

fn apply_recovered_flow_signal(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    signal: crate::machines::mob_machine::MobMachineSignal,
    context: &'static str,
) -> Result<(), MobError> {
    let signal_debug = format!("{signal:?}");
    let transition = authority.apply_signal(signal).map_err(|error| {
        MobError::Internal(format!(
            "MobMachine recovered flow signal ({context}) rejected {signal_debug}: {error}"
        ))
    })?;
    let _ = transition;
    Ok(())
}

/// Seed MobMachine with the restore failures a start recorded for its
/// members.
///
/// A start whose mob was stopped or completed has finished its seeded
/// authority's phase when this runs, and MobMachine takes a restore failure
/// only while Running. Such a start owes one failure at most by then: the one
/// its replay recorded, while the authority still replayed as Running, for a
/// row whose endpoint carries another member's transport key. MobMachine
/// already holds that failure, with that reason, so it is not stated again.
/// Every other diagnostic is seeded as before, and refused by an authority
/// that is not Running: the start fails rather than list a member broken
/// that MobMachine does not hold broken. A Running start seeds every
/// diagnostic, as before.
fn seed_mob_authority_restore_failures(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    restore_diagnostics: &HashMap<AgentIdentity, super::handle::RestoreFailureDiagnostic>,
) -> Result<(), MobError> {
    use crate::machines::mob_machine as mob_dsl;
    for (identity, diagnostic) in restore_diagnostics {
        let agent_identity = mob_dsl::AgentIdentity::from_domain(&crate::ids::AgentIdentity::from(
            identity.as_str(),
        ));
        let reason = diagnostic.reason.clone();
        if diagnostic.registration_refusal.is_none()
            && authority.state().lifecycle_phase != mob_dsl::MobPhase::Running
            && authority
                .state()
                .member_restore_failures
                .get(&agent_identity)
                == Some(&reason)
        {
            continue;
        }
        // A host refusal of the member's registration keeps its typed code
        // (instead of the plain failure, whose transition clears the code).
        let signal = match diagnostic.registration_refusal {
            Some(call) => mob_dsl::MobMachineSignal::RecoverMemberRestoreHostRefused {
                agent_identity,
                refusal_code: call.as_code().to_string(),
                reason,
            },
            None => mob_dsl::MobMachineSignal::RecoverMemberRestoreFailure {
                agent_identity,
                reason,
            },
        };
        apply_seeded_mob_signal(authority, signal, "recover_member_restore_failure")?;
    }
    Ok(())
}

struct RuntimeWiring {
    roster: Arc<RwLock<RosterAuthority>>,
    /// DSL authority pre-seeded from generated recovery replay on resume paths
    /// (and from scratch on create paths). Carried through the wiring so the
    /// actor receives membership-populated authority state before the first
    /// command is processed. Boxed so `RuntimeWiring` stays slim inside the
    /// async `resume()` future.
    dsl_authority: Box<crate::machines::mob_machine::MobMachineAuthority>,
    machine_state_watch_tx:
        tokio::sync::watch::Sender<crate::machines::mob_machine::MobMachineState>,
    /// Shared by preview handles and the final actor so restored dispatchers
    /// observe subsequent lifecycle transitions through the same watch.
    phase_watch_tx: tokio::sync::watch::Sender<MobState>,
    reachability_observations: Arc<super::handle::ReachabilityObservations>,
    restore_diagnostics:
        Arc<RwLock<HashMap<AgentIdentity, super::handle::RestoreFailureDiagnostic>>>,
    runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
    identity: Arc<dyn crate::store::MobIdentityStore>,
    identity_member: Option<Arc<dyn crate::store::MobIdentityMemberStore>>,
    identity_status: Arc<dyn crate::store::MobIdentityStatusStore>,
    #[cfg(not(target_arch = "wasm32"))]
    identity_status_projection_order: super::actor::IdentityStatusProjectionOrder,
    supervisor_bridge: Arc<MobSupervisorBridge>,
    command_tx: mpsc::Sender<super::scope_gate::RoutedMobCommand>,
    command_rx: mpsc::Receiver<super::scope_gate::RoutedMobCommand>,
    composition_binding: super::composition::MobCompositionBinding,
    /// The incarnation this runtime runs at, shared by the preview handle,
    /// the launched handle and the actor: the one its create minted, read
    /// back from the mob's creation record on resume.
    incarnation: meerkat_core::service::MobIncarnationId,
    /// The host's member-residency inputs: the actor plans the clean-stop
    /// lift and realizes member wakes with the same values this start used.
    member_residency: super::boot_plan::MemberResidencyConfig,
    /// What this start's member plan hands to the actor: the effects it
    /// realizes before it admits any delivery (the wake-route rebuild), and
    /// the boot set its startup readiness settles Live.
    boot_plan: super::boot_plan::BootPlanOutcome,
    /// Whether the latest member plan could not observe recovery work, shared
    /// by the handles ([`MobHandle::boot_set_basis`]) and the actor (the
    /// clean-stop lift plans again).
    boot_set_basis: super::boot_plan::MobBootSetBasisCell,
    /// The actor's shared work guard (see `work_guard`), made before the
    /// provisioner and the signal receiver so both count into the one the
    /// actor reads.
    work_guards: super::work_guard::WorkGuardCounter,
    /// The actor's marks for the idle scan, shared by the handles and the
    /// actor (see `idle_marks`).
    idle_marks: Arc<super::idle_marks::IdleScanMarks>,
}

/// Owns the supervisor bridge until actor publication succeeds. Builder
/// create/resume perform fallible persistence and recovery work after the
/// shared process-ingress lease is installed; every `?` and cancellation in
/// that window must explicitly unwind the durable lease.
#[cfg(not(target_arch = "wasm32"))]
struct SupervisorBridgeStartupGuard {
    bridge: Option<Arc<MobSupervisorBridge>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SupervisorBridgeStartupGuard {
    fn new(bridge: Arc<MobSupervisorBridge>) -> Self {
        Self {
            bridge: Some(bridge),
        }
    }

    async fn settle<T>(mut self, result: Result<T, MobError>) -> Result<T, MobError> {
        match result {
            Ok(value) => {
                self.bridge = None;
                Ok(value)
            }
            Err(error) => {
                if let Some(bridge) = self.bridge.as_ref() {
                    bridge.shutdown().await;
                }
                self.bridge = None;
                Err(error)
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for SupervisorBridgeStartupGuard {
    fn drop(&mut self) {
        let Some(bridge) = self.bridge.take() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::error!(
                "dropping an unpublished mob supervisor bridge outside a Tokio runtime; startup cleanup could not be scheduled"
            );
            return;
        };
        runtime.spawn(async move {
            bridge.shutdown().await;
        });
    }
}

/// A mob knows which sessions are its members' (their `mob_id` /
/// `agent_identity` labels), so a `Session` attention target that names a
/// member is held to the mob-realm rule like an `Owner` target. A host that
/// already installed its own resolver on the service keeps it.
fn with_member_session_attention_resolver(
    service: meerkat::WorkGraphService,
    session_service: &Arc<dyn MobSessionService>,
) -> meerkat::WorkGraphService {
    if service.attention_realm_resolver().is_some() {
        return service;
    }
    let session_service: Arc<dyn meerkat_core::SessionService> =
        Arc::clone(session_service) as Arc<dyn meerkat_core::SessionService>;
    service.with_attention_realm_resolver(Arc::new(
        meerkat::surface::SessionServiceAttentionRealmResolver::new(session_service),
    ))
}

impl MobBuilder {
    /// Create a builder for a new mob.
    pub fn new(definition: MobDefinition, storage: MobStorage) -> Self {
        Self {
            mode: BuilderMode::Create(Arc::new(definition)),
            before_activation: None,
            storage,
            session_service: None,
            #[cfg(feature = "runtime-adapter")]
            runtime_adapter: None,
            #[cfg(feature = "runtime-adapter")]
            member_runtime_registration_hook: None,
            #[cfg(feature = "runtime-adapter")]
            durable_resume_gate: None,
            workgraph_service: None,
            allow_ephemeral_sessions: false,
            notify_orchestrator_on_resume: true,
            tool_bundles: BTreeMap::new(),
            default_llm_client: None,
            tool_consequence_policy_registry: None,
            default_external_tools_provider: None,
            identity_local_external_tools_provider: None,
            spawn_base_prompt_source: None,
            spawn_member_customizer: None,
            owner_bridge_session_create_authority: None,
            realtime_session_factory: None,
            fork_instruction_policy: meerkat_core::ForkInstructionPolicy::default(),
            controlling_acceptor: None,
            member_live_host: None,
            restored_member_run_start_holds: BTreeMap::new(),
            start_destroy_admission: None,
            callback_claim_verifier: None,
            provenance: None,
            #[cfg(feature = "runtime-adapter")]
            resume_restore_concurrency: DEFAULT_RESUME_RESTORE_CONCURRENCY,
            member_residency: super::boot_plan::MemberResidencyConfig::default(),
        }
    }

    /// Create a builder from a mobpack definition + packed skill files.
    ///
    /// Any `SkillSource::Path` entries are resolved against `packed_skills` and
    /// converted to inline sources for runtime execution.
    pub fn from_mobpack(
        definition: MobDefinition,
        packed_skills: BTreeMap<String, Vec<u8>>,
        storage: MobStorage,
    ) -> Result<Self, MobError> {
        let definition = Self::lower_mobpack_definition(definition, &packed_skills)?;
        Ok(Self::new(definition, storage))
    }

    pub fn lower_mobpack_definition(
        mut definition: MobDefinition,
        packed_skills: &BTreeMap<String, Vec<u8>>,
    ) -> Result<MobDefinition, MobError> {
        for (skill_name, source) in &mut definition.skills {
            if let crate::definition::SkillSource::Path { path } = source {
                let bytes = packed_skills.get(path).ok_or_else(|| {
                    MobError::Internal(format!(
                        "mobpack skill path '{path}' for '{skill_name}' missing from archive"
                    ))
                })?;
                let content = String::from_utf8(bytes.clone()).map_err(|_| {
                    MobError::Internal(format!(
                        "mobpack skill path '{path}' for '{skill_name}' is not valid UTF-8"
                    ))
                })?;
                *source = crate::definition::SkillSource::Inline { content };
            }
        }
        Ok(definition)
    }

    /// Create a builder that resumes a mob from persisted events.
    pub fn for_resume(storage: MobStorage) -> Self {
        Self::for_resume_mode(storage, None)
    }

    /// Create a builder whose resume is bound to a storage-minted definition snapshot.
    pub fn for_resume_verified(
        storage: MobStorage,
        expected_definition: crate::storage::MobDefinitionSnapshot,
    ) -> Self {
        Self::for_resume_mode(storage, Some(expected_definition))
    }

    fn for_resume_mode(
        storage: MobStorage,
        expected_definition: Option<crate::storage::MobDefinitionSnapshot>,
    ) -> Self {
        Self {
            mode: BuilderMode::Resume {
                expected_definition,
            },
            before_activation: None,
            storage,
            session_service: None,
            #[cfg(feature = "runtime-adapter")]
            runtime_adapter: None,
            #[cfg(feature = "runtime-adapter")]
            member_runtime_registration_hook: None,
            #[cfg(feature = "runtime-adapter")]
            durable_resume_gate: None,
            workgraph_service: None,
            allow_ephemeral_sessions: false,
            notify_orchestrator_on_resume: true,
            tool_bundles: BTreeMap::new(),
            default_llm_client: None,
            tool_consequence_policy_registry: None,
            default_external_tools_provider: None,
            identity_local_external_tools_provider: None,
            spawn_base_prompt_source: None,
            spawn_member_customizer: None,
            owner_bridge_session_create_authority: None,
            realtime_session_factory: None,
            fork_instruction_policy: meerkat_core::ForkInstructionPolicy::default(),
            controlling_acceptor: None,
            member_live_host: None,
            restored_member_run_start_holds: BTreeMap::new(),
            start_destroy_admission: None,
            callback_claim_verifier: None,
            provenance: None,
            #[cfg(feature = "runtime-adapter")]
            resume_restore_concurrency: DEFAULT_RESUME_RESTORE_CONCURRENCY,
            member_residency: super::boot_plan::MemberResidencyConfig::default(),
        }
    }

    /// Keep `verifier`, the verifier of the claim token the creator of this
    /// mob receives, in the created mob's store: `create` writes it before
    /// anything else durable (the mob's first event), so a created mob
    /// always has it. A store that already holds one for the mob's id (an
    /// earlier mob's, whose store was kept) fails the create before it
    /// writes anything, rather than let that token claim this mob. Resume
    /// ignores it: a resumed mob keeps the verifier it has.
    pub fn with_callback_claim_verifier(mut self, verifier: crate::MobClaimVerifier) -> Self {
        self.callback_claim_verifier = Some(verifier);
        self
    }

    /// Record `provenance`, who creates the mob, with its creation: `create`
    /// writes it in the transaction of the mob's first event, and it is never
    /// rewritten ([`MobHandle::provenance`]). A create without one records
    /// [`crate::MobProvenance::Host`]: the host created the mob, with no
    /// caller session. A host that creates mobs for caller sessions passes
    /// the provenance it found for the caller. Resume ignores it: a resumed
    /// mob keeps the provenance it was created with.
    pub fn with_provenance(mut self, provenance: crate::MobProvenance) -> Self {
        self.provenance = Some(provenance);
        self
    }

    /// Compose the controlling-side reverse-lane acceptor (ADJ-P4-2). Cloned
    /// configs share one host-process `HostAcceptor` demux through which
    /// remote member hosts reach local members with cross-host edges.
    pub fn with_controlling_acceptor(mut self, config: ControllingAcceptorConfig) -> Self {
        self.controlling_acceptor = Some(config);
        self
    }

    /// Bind create-time owner bridge-session lifecycle through generated
    /// `MobMachine` authority.
    #[doc(hidden)]
    pub fn with_owner_bridge_session_create_authority(
        mut self,
        bridge_session_id: SessionId,
        destroy_on_owner_archive: bool,
        implicit_delegation_mob: bool,
    ) -> Self {
        self.owner_bridge_session_create_authority = Some(OwnerBridgeSessionCreateAuthority {
            bridge_session_id,
            destroy_on_owner_archive,
            implicit_delegation_mob,
        });
        self
    }

    /// Set the session service for creating meerkat sessions.
    ///
    /// The service must implement both `SessionService` and `MobSessionService`
    /// to provide comms runtime access for wiring operations. Runtime authority
    /// is acquired during fallible build or resume, after any explicit adapter
    /// has been supplied.
    pub fn with_session_service(mut self, service: Arc<dyn MobSessionService>) -> Self {
        self.session_service = Some(service);
        self
    }

    /// Attach the canonical runtime adapter for the mob runtime.
    ///
    /// When set, this override is used consistently by both provisioning and
    /// autonomous-host comms-drain ingress instead of re-deriving an adapter
    /// from the session service at runtime.
    #[cfg(feature = "runtime-adapter")]
    pub fn with_runtime_adapter(mut self, adapter: Arc<meerkat_runtime::MeerkatMachine>) -> Self {
        self.runtime_adapter = Some(adapter);
        self
    }

    /// Install the host's selection of each member's scoped destination. The
    /// mob installs the selected destination on the member's exact native
    /// registration before its actor exists; a configured hook requires the
    /// canonical runtime adapter.
    #[cfg(feature = "runtime-adapter")]
    pub fn with_member_runtime_registration_hook(
        mut self,
        hook: Arc<dyn super::MemberRuntimeRegistrationHook>,
    ) -> Self {
        self.member_runtime_registration_hook = Some(hook);
        self
    }

    /// Install the host's check before a durable worker's interrupted run
    /// resumes (see [`super::DurableResumeGate`]). The mob binds it on the
    /// exact runtime registration of each durable worker it provisions itself
    /// (at spawn, cold restore, explicit resume and warm revival), before the
    /// worker's actor exists; the runtime asks it before it resumes a run the
    /// worker left open. A durable worker placed on and materialized by
    /// another host resumes its runs there without asking the gate. Members
    /// that are not durable workers are never checked, and without a gate
    /// every run resumes.
    #[cfg(feature = "runtime-adapter")]
    pub fn with_durable_resume_gate(mut self, gate: Arc<dyn super::DurableResumeGate>) -> Self {
        self.durable_resume_gate = Some(gate);
        self
    }

    pub fn with_workgraph_service(mut self, service: Option<meerkat::WorkGraphService>) -> Self {
        self.workgraph_service = service;
        self
    }

    /// Allow non-persistent session services (for ephemeral/dev/test workflows).
    ///
    /// Default is `false`, which enforces the persistent-session contract.
    pub fn allow_ephemeral_sessions(mut self, allow: bool) -> Self {
        self.allow_ephemeral_sessions = allow;
        self
    }

    /// Bind host services before any newly created or restored member can run.
    /// The callback receives the same roster and session authority used by the
    /// eventual public handle. It exposes only direct read operations because
    /// the actor starts after bootstrap succeeds. A failure aborts bootstrap.
    pub fn before_activation(mut self, hook: MobBeforeActivation) -> Self {
        self.before_activation = Some(hook);
        self
    }

    /// Control whether `resume()` sends an informational turn to the orchestrator.
    ///
    /// Default is `true`. CLI command rehydration can set this to `false` to avoid
    /// triggering extra orchestrator turns on every command invocation.
    pub fn notify_orchestrator_on_resume(mut self, notify: bool) -> Self {
        self.notify_orchestrator_on_resume = notify;
        self
    }

    /// Restore up to `concurrency` members at once when [`Self::resume`]
    /// restores a running mob's members. Default 16; `0` counts as `1`, and a
    /// value above tokio's `Semaphore::MAX_PERMITS` counts as that maximum.
    ///
    /// Restoring a member reads its session and provisions it, round trips to
    /// the session store that, one member at a time, make a resume grow with
    /// the member count and the store's latency. Members are restored
    /// alongside each other up to this bound: a member counts against it from
    /// the start of its restore until its writes are applied. What a restore
    /// writes (the mob's machine authority, roster and journal, and its
    /// restore diagnostics) is applied one member at a time in roster order,
    /// so the resumed mob is the one a restore of one member at a time
    /// leaves. `1` restores one member at a time, as before.
    ///
    /// The first failure in roster order fails the resume with the error it
    /// failed with before. The restores already running when it fails
    /// finish first; then every member they restored but that the resume
    /// does not apply (at most `concurrency - 1`) has its provision
    /// released: a resumed session is detached with its durable session
    /// kept, and a session a service without durable sessions recreated is
    /// retired. The error comes after those restores and releases; detaching
    /// a resumed session waits for a turn that session is already running to
    /// end.
    ///
    /// A restore no longer checks the recovered machine state against the
    /// machine's invariants for each member. On a state that breaks one, a
    /// restore of one member at a time left a durable member unrestored with
    /// a restore failure and failed the resume on a recreated member; each
    /// member is now restored on it as on any other state.
    ///
    /// The spawn member customizer and the default external tools provider
    /// stay synchronous calls on the resume's task: never two at once, but one
    /// that blocks holds up every member restore in flight. The member runtime
    /// registration hook runs inside each member's provision, so for several
    /// members at once.
    ///
    /// A resume dropped before it returns drops the restores in flight with
    /// it: up to `concurrency` members are left provisioned, or part way
    /// through their provision, without their release.
    ///
    /// The same bound holds for a lift of the mob once stopped
    /// ([`MobHandle::resume`]): it starts the wakes of the dormant members
    /// its plan materializes up to `concurrency` at once, the next one as an
    /// earlier one finishes (a member it has not reached stays dormant, and a
    /// delivery to it wakes it at once); it observes the live and durable
    /// sessions of the members it rebuilds up to `concurrency` at once; and
    /// its `OnDemandVerified` pass reads up to that many verdicts at once.
    #[cfg(feature = "runtime-adapter")]
    pub fn with_resume_restore_concurrency(mut self, concurrency: usize) -> Self {
        // The bound sizes semaphores, and a semaphore panics above its
        // maximum: a larger value (`usize::MAX` for "no limit") counts as it.
        self.resume_restore_concurrency = concurrency.clamp(1, tokio::sync::Semaphore::MAX_PERMITS);
        self
    }

    /// How many dormant members' operator-instruction snapshots the mob
    /// records at once (default 16). A write that selects many dormant
    /// members records each member's session store-only, without waking it,
    /// at most `concurrency` at a time; deliveries through live member
    /// sessions run in their own bounded lane, so a live session that holds
    /// its turn boundary never stalls the dormant ones.
    pub fn with_member_instruction_delivery_concurrency(mut self, concurrency: usize) -> Self {
        self.member_residency.instruction_delivery_concurrency = concurrency.max(1);
        self
    }

    /// How the mob materializes its seated members when it starts
    /// ([`MemberRestorePolicy`], default [`MemberRestorePolicy::OnDemand`]).
    ///
    /// Both start paths apply it: a resume of a mob that was running, and the
    /// lift of a stopped one ([`MobHandle::resume`]). Under every policy every
    /// seated member is listed, addressable and reported active once the mob
    /// is ready; a delivery to a member that is not materialized materializes
    /// it first, and a read never does. The policy only decides how much the
    /// start materializes up front. [`MemberRestorePolicy::OnDemandVerified`]
    /// reads each member it leaves unmaterialized once, read-only, at most
    /// [`Self::with_resume_restore_concurrency`] at a time; on a host store
    /// (`meerkat_core::host_store`) each such read loads the member's stored
    /// session rows, at every start, so prefer
    /// [`MemberRestorePolicy::OnDemand`] there.
    pub fn with_member_restore_policy(mut self, policy: super::MemberRestorePolicy) -> Self {
        self.member_residency.restore_policy = policy;
        self
    }

    /// Members the host needs materialized when the mob starts, whatever the
    /// restore policy (for example members it must embody before its own
    /// start completes). Members that are not seated are ignored.
    pub fn with_host_required_members(
        mut self,
        members: impl IntoIterator<Item = AgentIdentity>,
    ) -> Self {
        self.member_residency.host_required.extend(members);
        self
    }

    /// Members the host must prepare before any of their work may run: the
    /// identities whose first-boot request is still owed (MobMachine records
    /// each with the host preparation cause
    /// [`crate::HostPreparationCause::FirstBootRow`]). The start never
    /// materializes them, and every wake of one is refused retryable until
    /// the host's seat step for it ([`MobHandle::seat_dormant_members`],
    /// [`MobHandle::rotate_member`], or the carry-out of the identity's
    /// request by [`MobHandle::apply_declared_roster`]) clears the mark,
    /// durably, in the same step. A role hold the declared apply records
    /// ([`crate::HostPreparationCause::RoleMigrationUndeclared`]) is not this
    /// mark: the host's seat step never ends it.
    ///
    /// A rotation's start row records it, so the start finishes a rotation a
    /// crash interrupted itself, with no host record. A member passed here
    /// whose interrupted rotation is a FreshSession one (a
    /// [`MobHandle::rotate_member`]) is the host's to finish, since the host
    /// keeps its own record of it: the start does not re-drive it. It holds
    /// the interrupted retirement open (it neither finishes the rotation
    /// itself nor ends it as a plain retirement), logs that it did, and
    /// records the retirement stuck at admission with a cause that names the
    /// wait ([`MobHandle::retirement_settlement`]). The host's next
    /// [`MobHandle::rotate_member`] call with the same spec finishes it on the
    /// same session, once ([`MobHandle::redrive_retirement`] re-drives it
    /// too). A rotation whose start row predates the record is re-driven as
    /// a plain retirement, whose terminal waits for the host's call. Until
    /// the host acts, the member stays Retiring: its wakes are refused, any
    /// other rotation of it is refused retryable, and a plain retire by any
    /// caller answers [`MobError::MemberRetirementStuck`] with that cause.
    /// Only [`MobHandle::rotate_member`] or [`MobHandle::redrive_retirement`]
    /// finishes it; [`MobHandle::redrive_retirement_unless_held_for_host`],
    /// the re-drive of a caller other than the host, leaves it held
    /// ([`MobHandle::rotation_held_for_host`] reads whether it is). A
    /// same-session rotation (a respawn) is the mob's own: the start finishes
    /// it whatever this set says, and the member keeps its mark. Its
    /// successor is seated Dormant, and its wakes are refused until the
    /// host's seat step for it (a [`MobHandle::seat_dormant_members`] of the
    /// identity on its kept session answers `AlreadySeated` and ends the
    /// mark): the host wakes first.
    pub fn with_host_pending_members(
        mut self,
        members: impl IntoIterator<Item = AgentIdentity>,
    ) -> Self {
        self.member_residency.host_pending.extend(members);
        self
    }

    /// The root of the members' session-scoped comms identities, for
    /// members on inproc comms (the default transport), in place of the root
    /// the session service reports for its agent builds
    /// ([`super::MobSessionService::session_comms_identity_root`]). A dormant
    /// seat ([`MobHandle::seat_dormant_members`],
    /// [`MobHandle::rotate_member`]) reads a member's key there, one local
    /// read with no session load, and records the inproc endpoint the
    /// member's woken runtime reports. Without this or
    /// [`Self::with_network_member_comms`], a seat reads it under the root
    /// the session service reports, which for a service over
    /// `meerkat::FactoryAgentBuilder` is its agent factory's,
    /// `meerkat::canonical_session_comms_identity_root(user_config_root)`; a
    /// service that reports no durable root has every seat refused typed,
    /// and nothing is written. A declared root wins over the reported one:
    /// declare one only where the service's report is not where its builds
    /// keep the key pairs, since a member seated under a root its first build
    /// does not load from is refused at its first wake.
    pub fn with_member_comms_identity_root(
        mut self,
        identity_root: impl Into<std::path::PathBuf>,
    ) -> Self {
        self.member_residency.seat_endpoints = Some(
            super::dormant_seat::MemberSeatEndpointSource::SessionScopedInproc {
                identity_root: identity_root.into(),
            },
        );
        self
    }

    /// The members run on network comms (Tcp or Uds), whose key belongs to
    /// the realm rather than to a member's session. A dormant seat then
    /// records no endpoint: the member is seated with its endpoint owed, and
    /// its boot wake registers the endpoint (a network member is in the boot
    /// set anyway). The session service's reported comms identity root is
    /// then not consulted.
    ///
    /// The reported root covers in-process (session-scoped) comms keys only,
    /// so a host whose members run on Tcp or Uds must still declare this:
    /// without it, a seat records an in-process endpoint under the reported
    /// root, the member's first wake refuses it with the endpoint mismatch,
    /// and the member needs a rotation ([`MobHandle::rotate_member`]).
    pub fn with_network_member_comms(mut self) -> Self {
        self.member_residency.seat_endpoints =
            Some(super::dormant_seat::MemberSeatEndpointSource::Network);
        self
    }

    /// Whether this composition of the mob may act on the mob's shared store
    /// (default [`super::MobCompositionAuthority::Authoritative`]). A
    /// non-authoritative composition reads only: it materializes no member
    /// at start, refuses every member wake with a typed refusal and seats
    /// nothing, so a candidate started beside the authoritative mob over the
    /// same directory never writes it.
    pub fn with_composition_authority(mut self, authority: super::MobCompositionAuthority) -> Self {
        self.member_residency.composition_authority = authority;
        self
    }

    /// Hold the mob's identity changes from its start: every store-owned
    /// identity change is refused, typed and retryable, until the host
    /// releases them ([`MobHandle::set_identity_changes_held`]). Not durable:
    /// a host that holds them passes this again at its next start.
    pub fn with_identity_changes_held(mut self, held: bool) -> Self {
        self.member_residency.identity_changes_held = held;
        self
    }

    /// The host's mint of a member's mob operator grant
    /// ([`super::MemberGrantMint`]), for the reads of an identity's current
    /// grant that build nothing: the recheck of an agent requester's identity
    /// change at its commit. A host whose member build hook edits the members'
    /// grants passes the same rule here, so the recheck reads what a build
    /// would carry; without one, an identity's grant is the authority the
    /// runtime composes for its profile.
    pub fn with_member_grant_mint(mut self, mint: Arc<dyn super::MemberGrantMint>) -> Self {
        self.member_residency.member_grant_mint = Some(mint);
        self
    }

    /// The host's rule for the members of this mob that another member's own
    /// mob operator tools may not know of ([`super::MemberToolAudience`]):
    /// `member_status`, `retire_member` and `force_cancel_member` answer a
    /// member it hides from the calling member as a member the mob does not
    /// hold. Without one, every member is known to every member's tools.
    pub fn with_member_tool_audience(
        mut self,
        audience: Arc<dyn super::MemberToolAudience>,
    ) -> Self {
        self.member_residency.member_tool_audience = Some(audience);
        self
    }

    /// Bound on one member wake: the cold restore of a dormant member through
    /// its readiness and topology. Past it MobMachine resolves the attempt
    /// retryable (the member is Dormant again and the next delivery wakes it
    /// again) and every caller still waiting gets a typed wake timeout;
    /// nothing was delivered, so a retry is safe. A peer sender's own patience
    /// is its `CommsConfig::ack_timeout_secs`, one bound for the whole send; it
    /// sees whichever bound ends first.
    pub fn with_member_wake_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.member_residency.wake_timeout = timeout;
        self
    }

    /// Backoff of the retry that wakes a member whose boot work is still
    /// owed after its boot wake was refused retryably (an unavailable resume
    /// gate, the wake bound): the mob wakes it again after `initial`,
    /// doubling up to `max`, until it is live, its restore fails for good,
    /// or its obligation is gone. A delivery to the member meanwhile wakes
    /// it at once.
    ///
    /// A build preparation the host asked to retry
    /// ([`super::MemberBuildPreparationRefusal::Retryable`]) has a retry
    /// timer of its own on the same backoff, armed by the step that records
    /// it: until it fires (or the host retries,
    /// [`super::MobHandle::resolve_member_build_preparation`]) every wake of
    /// the member, a delivery's included, is refused
    /// ([`crate::MemberWakeRefusal::BuildPreparationRetry`]); when it fires,
    /// work the member still owes wakes it, and a member that owes none
    /// stays dormant until its next delivery.
    pub fn with_member_wake_retry_backoff(
        mut self,
        initial: std::time::Duration,
        max: std::time::Duration,
    ) -> Self {
        self.member_residency.owed_wake_retry = super::MemberWakeRetryBackoff { initial, max };
        self
    }

    /// The host's per-member build preparation, run before a member's
    /// provision whenever it is materialized (at start or on a wake), and
    /// before the spawn of a store-owned identity's member. It also composes
    /// the seat of a store-owned identity's member at every build of it
    /// ([`super::MemberBuildPreparer::prepare_store_owned_seat`]): such a
    /// member is seated from its row with no host step, so this is where
    /// its host gives it the build inputs it gives a member it spawns
    /// itself.
    #[cfg(feature = "runtime-adapter")]
    pub fn with_member_build_preparer(
        mut self,
        preparer: Arc<dyn super::MemberBuildPreparer>,
    ) -> Self {
        self.member_residency.build_preparer = Some(preparer);
        self
    }

    /// Set a default LLM client override (primarily for testing).
    pub fn with_default_llm_client(mut self, client: Arc<dyn LlmClient>) -> Self {
        self.default_llm_client = Some(client);
        self
    }

    /// Bind the process-local registry used to resolve exact application
    /// consequence-policy identities for member builds.
    pub fn with_tool_consequence_policy_registry(
        mut self,
        registry: Arc<meerkat_core::ToolConsequencePolicyRegistry>,
    ) -> Self {
        self.tool_consequence_policy_registry = Some(registry);
        self
    }

    /// Register a named Rust tool bundle for profile `tools.rust_bundles` wiring.
    /// Its operations' account is unavailable to review; a host that knows it
    /// declares it with [`Self::register_tool_bundle_with_account`].
    pub fn register_tool_bundle(
        self,
        name: impl Into<String>,
        dispatcher: Arc<dyn AgentToolDispatcher>,
    ) -> Self {
        self.register_tool_bundle_with_account(
            name,
            meerkat_core::OperationAccount::Unavailable,
            dispatcher,
        )
    }

    /// Register a named Rust tool bundle whose operations act with `account`,
    /// as this registering host declares it: an account it selected, or
    /// that they act with none. Review and consent state it for each of the
    /// bundle's operations; nothing infers it from the bundle's name, tools
    /// or credentials.
    pub fn register_tool_bundle_with_account(
        mut self,
        name: impl Into<String>,
        account: meerkat_core::OperationAccount,
        dispatcher: Arc<dyn AgentToolDispatcher>,
    ) -> Self {
        // The registration owns the bundle's operations: its wrapper produces
        // and revalidates each plan's typed bundle operation target.
        let name = name.into();
        let registered: Arc<dyn AgentToolDispatcher> = Arc::new(
            meerkat_core::RegisteredToolBundleDispatcher::new(name.clone(), dispatcher)
                .with_account(account),
        );
        self.tool_bundles.insert(name, registered);
        self
    }

    /// Set a provider closure that is called at each member spawn to get a fresh
    /// snapshot of default external tools (e.g. callback tools from the SDK).
    pub fn with_default_external_tools_provider(
        mut self,
        provider: Option<crate::ExternalToolsProvider>,
    ) -> Self {
        self.default_external_tools_provider = provider;
        self
    }

    /// Supply fresh in-process external-tool services for actor-owned identity
    /// materialization.
    ///
    /// The provider is keyed by exact sealed intent authority and returns only
    /// an external-tool dispatcher. It cannot rewrite portable desired
    /// material, session continuity, or one-shot input state.
    pub fn with_identity_local_external_tools_provider(
        mut self,
        provider: Arc<dyn super::IdentityLocalExternalToolsProvider>,
    ) -> Self {
        self.identity_local_external_tools_provider = Some(provider);
        self
    }

    /// Inject the R3 case-3 base-prompt seam for placed spawns (ADJ-2):
    /// resolves the CONTROLLING host's assembled base system prompt for a
    /// remote spawn whose profile has no skills and no prompt override.
    /// Absent, such spawns fail typed at spec compile (never a silent
    /// Inherit).
    pub fn with_spawn_base_prompt_source(
        mut self,
        source: Arc<dyn super::spec_compiler::SpawnBasePromptSource>,
    ) -> Self {
        self.spawn_base_prompt_source = Some(source);
        self
    }

    /// Register a pre-build customizer for every mob member spawn.
    pub fn with_spawn_member_customizer(
        mut self,
        customizer: Arc<dyn super::SpawnMemberCustomizer>,
    ) -> Self {
        self.spawn_member_customizer = Some(customizer);
        self
    }

    /// Set the host policy for the activation rows a durable fork child of
    /// this mob's members inherits: `fork_member`, `fork_off`, the bounded
    /// and turn-boundary forks, and council participants forked from this
    /// mob. It is the host's setting, never a member or tool argument and
    /// never part of the mob definition. The default
    /// ([`meerkat_core::ForkInstructionPolicy::RequireExplicitActivation`])
    /// refuses, before anything is committed, a fork that starts the child's
    /// first turn itself, since the host has no window to activate the
    /// child; `fork_member` leaves that activation to the host.
    pub fn with_fork_instruction_policy(
        mut self,
        policy: meerkat_core::ForkInstructionPolicy,
    ) -> Self {
        self.fork_instruction_policy = policy;
        self
    }

    /// Inject a [`meerkat_client::RealtimeSessionFactory`] for mob-provisioned
    /// members that open a realtime channel (W2-E / issue #264).
    ///
    /// Tests use this to point mob members at a deterministic in-process
    /// mock (`mock_realtime_ws::RealtimeMockServer`) instead of a live
    /// OpenAI endpoint. The factory is carried through to [`MobHandle`]
    /// so test harnesses can wire it into a `RealtimeWsHost` bound to the
    /// same runtime.
    pub fn with_realtime_session_factory(
        mut self,
        factory: Arc<dyn meerkat_client::RealtimeSessionFactory>,
    ) -> Self {
        self.realtime_session_factory = Some(factory);
        self
    }

    /// Inject the LOCAL-branch live gateway for the identity-addressed
    /// `member_live_*` verbs (phase 6b, ADJ-P6B-1): the session-id-addressed
    /// entry to the ONE extracted live pipeline. Live-capable surfaces
    /// (rkat-rpc with a live transport; `rkat mob host` for its own mobs)
    /// pass their `ServiceMemberLiveHost` here (ADJ-P6B-16). Absent, local
    /// members' live verbs typed-reject `LiveTransportUnavailable`.
    pub fn with_member_live_host(
        mut self,
        live_host: Arc<dyn meerkat_runtime::member_live::MemberLiveHost>,
    ) -> Self {
        self.member_live_host = Some(live_host);
        self
    }

    /// Hold the run starts of these restored members for `reason` (#1500):
    /// each one's runtime registration applies the hold, so it starts no run
    /// until [`MobHandle::release_member_run_starts`] releases `reason`. Only
    /// members whose runtime this process hosts are held; a listed identity
    /// that is not a restored local member is not held.
    pub fn hold_restored_member_run_starts(
        mut self,
        reason: super::stop_report::HostRunStartHoldReason,
        identities: impl IntoIterator<Item = AgentIdentity>,
    ) -> Self {
        for identity in identities {
            self.restored_member_run_start_holds
                .entry(identity)
                .or_default()
                .insert(reason);
        }
        self
    }

    /// Resume this mob only to tear it down. Before any restored work
    /// starts (member reconciliation, autonomous loops, recovery workers,
    /// reconcilers, the actor loop), the actor admits the destroy through
    /// the same path a `Destroy` command from `authority` takes, up to its
    /// durable `MobDestroying` marker. A refusal fails the resume and admits
    /// no fresh destroy; earlier resume recovery may still have written, and
    /// an uncertain append error does not prove nothing was. After success the
    /// mob starts as the recovery of an admitted destroy, and the caller
    /// drives the destroy itself: the automatic destroy retry waits until the
    /// caller drops the [`StartAdmittedDestroyCustody`] paired with `custody`.
    #[doc(hidden)]
    pub fn admit_destroy_before_start(
        mut self,
        authority: crate::control_policy::CommandAuthority,
        custody: StartAdmittedDestroyCustodyWatch,
    ) -> Self {
        self.start_destroy_admission = Some((authority, custody));
        self
    }

    /// Create the mob: emit MobCreated event, start the actor, return handle.
    #[cfg(feature = "runtime-adapter")]
    pub async fn create(self) -> Result<MobHandle, MobError> {
        #[cfg(test)]
        self.bind_member_comms_identity_root_for_test();
        Self::create_boxed(self).await
    }

    /// Test seam: hand the members' session-scoped comms identity root to
    /// the session service before anything is built, so a test double keys
    /// its members' comms runtimes where the seats read their keys.
    #[cfg(test)]
    fn bind_member_comms_identity_root_for_test(&self) {
        if let (
            Some(session_service),
            Some(super::dormant_seat::MemberSeatEndpointSource::SessionScopedInproc {
                identity_root,
            }),
        ) = (
            self.session_service.as_ref(),
            self.member_residency.seat_endpoints.as_ref(),
        ) {
            session_service.bind_member_comms_identity_root_for_test(identity_root);
        }
    }

    // Keep the concrete create future out of callers such as agent-tool
    // dispatch. The generated machine authority and runtime bootstrap make the
    // un-erased debug future large enough to exhaust a production-size worker
    // stack before its first suspension point.
    #[cfg(feature = "runtime-adapter")]
    #[inline(never)]
    fn create_boxed(builder: Self) -> RuntimeStartFuture {
        Box::pin(async move {
            let MobBuilder {
                mode,
                before_activation,
                storage,
                session_service,
                #[cfg(feature = "runtime-adapter")]
                runtime_adapter,
                #[cfg(feature = "runtime-adapter")]
                member_runtime_registration_hook,
                #[cfg(feature = "runtime-adapter")]
                durable_resume_gate,
                workgraph_service,
                allow_ephemeral_sessions,
                notify_orchestrator_on_resume,
                tool_bundles,
                default_llm_client,
                tool_consequence_policy_registry,
                default_external_tools_provider,
                identity_local_external_tools_provider,
                spawn_base_prompt_source,
                spawn_member_customizer,
                owner_bridge_session_create_authority,
                realtime_session_factory,
                fork_instruction_policy,
                controlling_acceptor,
                member_live_host,
                // A created mob has no restored members to hold.
                restored_member_run_start_holds: _,
                // Nor a restored destroy to admit.
                start_destroy_admission: _,
                callback_claim_verifier,
                provenance,
                // A created mob restores no members; a later lift of it
                // wakes its plan, observes the members it rebuilds and
                // verifies at this concurrency.
                #[cfg(feature = "runtime-adapter")]
                resume_restore_concurrency,
                member_residency,
            } = builder;
            #[cfg(feature = "runtime-adapter")]
            let member_residency = super::boot_plan::MemberResidencyConfig {
                verify_concurrency: resume_restore_concurrency,
                ..member_residency
            };
            #[cfg(not(feature = "runtime-adapter"))]
            let runtime_adapter: RuntimeAdapterOption = None;

            let definition = match mode {
                BuilderMode::Create(definition) => definition,
                BuilderMode::Resume { .. } => {
                    return Err(MobError::Internal(
                        "MobBuilder::create() cannot be used with for_resume(); call resume()"
                            .to_string(),
                    ));
                }
            };
            MobSupervisorBridge::preflight_ingress_ownership(
                definition
                    .backend
                    .external
                    .as_ref()
                    .and_then(|external| external.supervisor_bridge.as_ref()),
                controlling_acceptor.as_ref(),
            )?;
            let mut diagnostics = crate::validate::validate_definition(&definition);
            diagnostics.extend(crate::spec::SpecValidator::validate(&definition));
            let (errors, warnings) = crate::validate::partition_diagnostics(diagnostics);
            if !errors.is_empty() {
                return Err(MobError::DefinitionError(errors));
            }
            for warning in warnings {
                tracing::warn!(
                    code = %warning.code,
                    location = ?warning.location,
                    "{}",
                    warning.message
                );
            }
            // Members build in this mob's realm; the host's WorkGraph service
            // is rescoped to it once here so every consumer (member tools,
            // live delegation items, attention overlays) shares one namespace.
            let workgraph_service = workgraph_service
                .as_ref()
                .map(|service| super::mob_scoped_workgraph_service(service, &definition.id))
                .transpose()?
                .flatten();
            let session_service = session_service
                .ok_or_else(|| MobError::Internal("session_service is required".into()))?;
            let workgraph_service = workgraph_service
                .map(|service| with_member_session_attention_resolver(service, &session_service));
            if !allow_ephemeral_sessions && !session_service.supports_persistent_sessions() {
                return Err(MobError::Internal(
                    "session_service must satisfy persistent-session contract (REQ-MOB-030)"
                        .to_string(),
                ));
            }
            let runtime_adapter =
                canonical_runtime_adapter_for_session_service(&session_service, runtime_adapter)?;

            // §8: AutonomousHost profiles require a runtime adapter. Validate at
            // build time so Option<adapter> on the trait doesn't hide an ownership
            // requirement that only surfaces at spawn time.
            #[cfg(feature = "runtime-adapter")]
            {
                let has_autonomous = definition
                    .profiles
                    .values()
                    .filter_map(|b| b.as_inline())
                    .any(|p| p.runtime_mode == crate::MobRuntimeMode::AutonomousHost);
                if has_autonomous && runtime_adapter.is_none() {
                    return Err(MobError::Internal(
                    "definition contains AutonomousHost profiles but no runtime adapter is available; \
                     provide one via with_runtime_adapter() or use a session service that implements \
                     acquire_runtime_adapter()"
                        .to_string(),
                ));
                }
            }

            let mut dsl_authority = Box::new(seed_mob_authority());
            super::boot_plan::seed_member_residency(
                &mut dsl_authority,
                &member_residency,
                "create_seed_member_residency",
            )?;
            let owner_bridge_event = match owner_bridge_session_create_authority.as_ref() {
                Some(binding) => bind_owner_bridge_session_authority_for_create(
                    &mut dsl_authority,
                    binding,
                    "create_owner_bridge_session",
                )?,
                None => None,
            };
            seed_mob_definition_spawn_policy(
                &mut dsl_authority,
                &definition,
                "create_definition_spawn_policy",
            )?;
            finish_seeded_mob_authority_phase(&mut dsl_authority, MobState::Running)?;
            seal_identity_generation_highwater(
                &mut dsl_authority,
                "create_seal_generation_highwater",
            )?;

            // The creator's claim verifier before anything else durable: a
            // store that already holds one for the id (an earlier mob's,
            // whose store was kept) refuses the create before it writes an
            // event. A create that fails after writing it deletes it again
            // (below), so a retry of the id on this store records its own.
            let mut claim_verifier_cleanup = None;
            if let Some(verifier) = callback_claim_verifier.as_ref() {
                if !storage
                    .runtime_metadata
                    .put_callback_claim_verifier_if_absent(&definition.id, verifier)
                    .await?
                {
                    return Err(MobError::Internal(format!(
                        "the store of mob '{}' already holds a callback claim verifier, from an \
                         earlier mob under this id",
                        definition.id
                    )));
                }
                claim_verifier_cleanup =
                    Some((storage.runtime_metadata.clone(), definition.id.clone()));
            }

            // The incarnation this create starts, minted once here: the mob's
            // creation record keeps it, and every resume of the mob reads it
            // back instead of minting another.
            let incarnation = meerkat_core::service::MobIncarnationId::mint();
            let provenance = provenance.unwrap_or(crate::MobProvenance::Host);
            let created = Box::pin(async move {
                // The mob's first event, MobCreated, and its creation record
                // commit together.
                let definition_for_event = (*definition).clone();
                storage
                    .events
                    .append_creation(
                        NewMobEvent {
                            mob_id: definition.id.clone(),
                            timestamp: None,
                            kind: MobEventKind::MobCreated {
                                definition: Box::new(definition_for_event),
                            },
                        },
                        incarnation,
                        &provenance,
                    )
                    .await?;
                if let Some(owner_bridge_event) = owner_bridge_event {
                    storage
                        .events
                        .append(NewMobEvent {
                            mob_id: definition.id.clone(),
                            timestamp: None,
                            kind: owner_bridge_event,
                        })
                        .await?;
                }
                Self::sync_definition_with_spec_store(&storage, definition.as_ref(), 1).await?;
                Self::ensure_supervisor_authority(
                    storage.runtime_metadata.clone(),
                    definition.id.clone(),
                    &mut dsl_authority,
                )
                .await?;
                Self::recover_host_bindings(
                    storage.runtime_metadata.clone(),
                    &definition.id,
                    &mut dsl_authority,
                    "create_after_insert_race",
                )
                .await?;
                let supervisor_authority = storage
                    .runtime_metadata
                    .load_supervisor_authority(&definition.id)
                    .await?
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "missing supervisor runtime metadata for newly created mob '{}'",
                            definition.id
                        ))
                    })?;
                let supervisor_bridge = Arc::new(
                    MobSupervisorBridge::new_with_controlling_acceptor(
                        &definition.id,
                        supervisor_authority.clone(),
                        definition
                            .backend
                            .external
                            .as_ref()
                            .and_then(|external| external.supervisor_bridge.clone()),
                        controlling_acceptor.clone(),
                    )
                    .await?,
                );

                #[cfg(not(target_arch = "wasm32"))]
                let supervisor_startup_guard =
                    SupervisorBridgeStartupGuard::new(Arc::clone(&supervisor_bridge));

                let start_result = Self::start_runtime(
                    definition,
                    incarnation,
                    Roster::new(),
                    dsl_authority,
                    storage.events.clone(),
                    storage.runs.clone(),
                    storage.runtime_metadata.clone(),
                    storage.identity.clone(),
                    storage.identity_member.clone(),
                    storage.identity_status.clone(),
                    #[cfg(not(target_arch = "wasm32"))]
                    storage.identity_status_projection_order.clone(),
                    supervisor_bridge,
                    session_service,
                    runtime_adapter,
                    member_runtime_registration_hook,
                    durable_resume_gate,
                    workgraph_service,
                    tool_bundles,
                    default_llm_client,
                    tool_consequence_policy_registry,
                    default_external_tools_provider,
                    identity_local_external_tools_provider,
                    spawn_base_prompt_source,
                    spawn_member_customizer,
                    storage.realm_profiles.clone(),
                    storage.forked_participants.clone(),
                    notify_orchestrator_on_resume,
                    realtime_session_factory,
                    fork_instruction_policy,
                    controlling_acceptor,
                    member_live_host,
                    before_activation,
                    member_residency,
                )
                .await;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    supervisor_startup_guard.settle(start_result).await
                }
                #[cfg(target_arch = "wasm32")]
                {
                    start_result
                }
            })
            .await;
            if created.is_err()
                && let Some((runtime_metadata, mob_id)) = claim_verifier_cleanup
                && let Err(error) = runtime_metadata
                    .delete_callback_claim_verifier(&mob_id)
                    .await
            {
                tracing::warn!(
                    mob_id = %mob_id,
                    error = %error,
                    "a failed mob create could not delete the callback claim verifier it wrote"
                );
            }
            created
        })
    }

    /// The incarnation a resume runs at: the one the mob's creation record
    /// names. A mob created before creation records existed (a store from
    /// before 0.9.4) gets its one migrated incarnation here, recorded before
    /// the resume continues: a failed recording fails the resume, so the mob
    /// never runs without an incarnation.
    #[cfg(feature = "runtime-adapter")]
    async fn resumed_incarnation(
        storage: &MobStorage,
        mob_id: &crate::MobId,
        creation: Option<crate::store::MobCreationRecord>,
    ) -> Result<meerkat_core::service::MobIncarnationId, MobError> {
        let record = match creation {
            Some(record) => record,
            None => {
                storage
                    .events
                    .assign_legacy_incarnation(
                        mob_id,
                        meerkat_core::service::MobIncarnationId::mint(),
                    )
                    .await?
            }
        };
        if record.is_finalized() {
            return Err(MobError::IncarnationInconsistent {
                mob_id: mob_id.clone(),
                inconsistency: crate::IncarnationInconsistency::FinalizedRecordWithCreation,
            });
        }
        if &record.mob_id != mob_id {
            return Err(MobError::IncarnationInconsistent {
                mob_id: mob_id.clone(),
                inconsistency: crate::IncarnationInconsistency::RecordOfAnotherMob {
                    record_mob_id: record.mob_id,
                },
            });
        }
        Ok(record.incarnation)
    }

    /// Resume a mob from persisted events.
    ///
    /// Resume behavior:
    /// - Recover definition from `MobCreated`.
    /// - Rebuild roster by replaying structural events.
    /// - Start actor/runtime in Running state.
    ///
    /// Composition failures known before actor creation (for example, a
    /// missing runtime adapter for a recovered local session-backed member of
    /// a Running mob) return directly from this method. Per-session mechanical
    /// failures discovered by the recovered actor are durably fail-stopped
    /// instead: this returns a `Stopped` handle, and [`MobHandle::resume`] is
    /// the canonical typed retry surface. Returning that handle preserves
    /// lifecycle and diagnostic authority rather than losing it with the
    /// startup task.
    #[cfg(feature = "runtime-adapter")]
    pub async fn resume(self) -> Result<MobHandle, MobError> {
        // The body is built in a frame of its own: a caller holds this
        // function's arguments and a pointer, not the body's whole future.
        meerkat_runtime::stack_relief::box_in_own_frame(|| self.resume_body()).await
    }

    /// [`Self::resume`]'s body, built in a frame of its own.
    #[cfg(feature = "runtime-adapter")]
    async fn resume_body(self) -> Result<MobHandle, MobError> {
        #[cfg(test)]
        self.bind_member_comms_identity_root_for_test();
        let MobBuilder {
            mode,
            before_activation,
            storage,
            session_service,
            #[cfg(feature = "runtime-adapter")]
            runtime_adapter,
            #[cfg(feature = "runtime-adapter")]
            member_runtime_registration_hook,
            #[cfg(feature = "runtime-adapter")]
            durable_resume_gate,
            workgraph_service,
            allow_ephemeral_sessions,
            notify_orchestrator_on_resume,
            tool_bundles,
            default_llm_client,
            tool_consequence_policy_registry,
            default_external_tools_provider,
            identity_local_external_tools_provider,
            spawn_base_prompt_source,
            spawn_member_customizer,
            owner_bridge_session_create_authority: _,
            realtime_session_factory,
            fork_instruction_policy,
            controlling_acceptor,
            member_live_host,
            restored_member_run_start_holds,
            start_destroy_admission,
            callback_claim_verifier: _,
            // A resumed mob keeps the provenance it was created with.
            provenance: _,
            #[cfg(feature = "runtime-adapter")]
            resume_restore_concurrency,
            member_residency,
        } = self;
        // The verified pass reads at the restore concurrency on both start
        // paths: this resume, and a later lift of the mob, which also wakes
        // its plan and observes the members it rebuilds at that bound.
        #[cfg(feature = "runtime-adapter")]
        let member_residency = super::boot_plan::MemberResidencyConfig {
            verify_concurrency: resume_restore_concurrency,
            ..member_residency
        };
        #[cfg(not(feature = "runtime-adapter"))]
        let runtime_adapter: RuntimeAdapterOption = None;

        let expected_definition = match mode {
            BuilderMode::Resume {
                expected_definition,
            } => expected_definition,
            BuilderMode::Create(_) => {
                return Err(MobError::Internal(
                    "MobBuilder::resume() requires MobBuilder::for_resume(storage)".to_string(),
                ));
            }
        };
        let _definition_resume_guard = if expected_definition.is_some() {
            Some(storage.events.acquire_definition_resume_claim().await?)
        } else {
            None
        };

        let session_service = session_service
            .ok_or_else(|| MobError::Internal("session_service is required".into()))?;
        let workgraph_service = workgraph_service
            .map(|service| with_member_session_attention_resolver(service, &session_service));
        if !allow_ephemeral_sessions && !session_service.supports_persistent_sessions() {
            return Err(MobError::Internal(
                "session_service must satisfy persistent-session contract (REQ-MOB-030)"
                    .to_string(),
            ));
        }
        let runtime_adapter =
            canonical_runtime_adapter_for_session_service(&session_service, runtime_adapter)?;
        // §8 check deferred until after definition recovery — the definition
        // comes from the event log, so we can't check profiles before replay.
        let (all_events, definition) = storage.replay_with_created_definition().await?;
        let actual_definition = MobStorage::current_definition_snapshot_for_log(&all_events)?;
        if let Some(expected) = expected_definition.as_ref()
            && actual_definition.as_ref().is_none_or(|actual| {
                expected.epoch() != actual.epoch()
                    || expected.event_cursor() != actual.event_cursor()
                    || expected.definition() != actual.definition()
            })
        {
            return Err(MobError::MobDefinitionAuthorityChanged {
                expected_epoch: expected.epoch(),
                expected_event_cursor: expected.event_cursor(),
                actual_epoch: actual_definition.as_ref().map(|actual| actual.epoch()),
                actual_event_cursor: actual_definition
                    .as_ref()
                    .map(|actual| actual.event_cursor()),
            });
        }
        // The creation record names the incarnation the mob was created at.
        // Without a MobCreated it is a finished destroy (finalized) or a
        // store that disagrees with itself; neither is resumed.
        let creation = storage.events.creation_record().await?;
        let Some(definition) = definition else {
            return Err(match creation {
                Some(record) if record.is_finalized() => MobError::IncarnationDestroyed {
                    mob_id: record.mob_id,
                    incarnation: record.incarnation,
                },
                Some(record) => MobError::IncarnationInconsistent {
                    mob_id: record.mob_id,
                    inconsistency: crate::IncarnationInconsistency::RecordWithoutCreation,
                },
                None => MobError::Internal(
                    "cannot resume mob: no MobCreated event found in storage".to_string(),
                ),
            });
        };
        let incarnation = Self::resumed_incarnation(&storage, &definition.id, creation).await?;
        MobSupervisorBridge::preflight_ingress_ownership(
            definition
                .backend
                .external
                .as_ref()
                .and_then(|external| external.supervisor_bridge.as_ref()),
            controlling_acceptor.as_ref(),
        )?;
        // The one whole read of this start. Its decode is handed on: the
        // later reads below decode only the events appended after it.
        #[allow(unused_mut)]
        let (resume_log, mut mob_events) =
            ResumeEventLog::of_first_read(all_events, &definition.id);
        // Validate authority-operation journals before definition/spec sync
        // or any other recovery mutation/repair write.
        super::actor::validate_host_authority_anchor_epoch_boundaries(&mob_events)?;
        let definition_epoch =
            crate::store::current_definition_authority(&mob_events, &definition.id)?
                .map(|(_, epoch)| epoch)
                .ok_or_else(|| {
                    MobError::Internal(format!(
                        "cannot resume mob '{}': definition authority disappeared during replay",
                        definition.id
                    ))
                })?;
        Self::sync_definition_with_spec_store(&storage, &definition, definition_epoch).await?;

        let definition = Arc::new(definition);
        let workgraph_service = workgraph_service
            .as_ref()
            .map(|service| super::mob_scoped_workgraph_service(service, &definition.id))
            .transpose()?
            .flatten();
        let mut diagnostics = crate::validate::validate_definition(&definition);
        diagnostics.extend(crate::spec::SpecValidator::validate(definition.as_ref()));
        let (errors, warnings) = crate::validate::partition_diagnostics(diagnostics);
        if !errors.is_empty() {
            return Err(MobError::DefinitionError(errors));
        }
        for warning in warnings {
            tracing::warn!(
                code = %warning.code,
                location = ?warning.location,
                "{}",
                warning.message
            );
        }
        let mut initial_dsl_authority = Box::new(seed_mob_authority());
        // The host's member-residency inputs are machine state before any
        // replay: the plan, every wake and every seat read them there.
        super::boot_plan::seed_member_residency(
            &mut initial_dsl_authority,
            &member_residency,
            "resume_seed_member_residency",
        )?;
        recover_definition_epoch_from_history(&mut initial_dsl_authority, &mob_events)?;
        recover_owner_bridge_session_authority_from_history(
            &mut initial_dsl_authority,
            &mob_events,
        )?;
        Self::prepare_recovered_host_binds(
            storage.runtime_metadata.clone(),
            storage.events.clone(),
            &definition.id,
            &mut mob_events,
            initial_dsl_authority.as_mut(),
        )
        .await?;
        Self::recover_host_binding_generation_highwaters(
            initial_dsl_authority.as_mut(),
            &mob_events,
            "resume_before_placed_event_repair",
        )?;
        Self::recover_confirmed_host_binding_revocations(
            initial_dsl_authority.as_mut(),
            &mob_events,
            "resume_before_placed_event_repair",
        )?;
        Self::recover_host_bindings(
            storage.runtime_metadata.clone(),
            &definition.id,
            initial_dsl_authority.as_mut(),
            "resume_before_placed_event_repair",
        )
        .await?;
        // Read-only carrier/event classification is the first placed-member
        // recovery step.  A missing-event repair is intentionally deferred
        // until historical machine recovery and exact operation recovery have
        // both succeeded.
        let (placed_recovery, placed_event_repairs) =
            prepare_placed_spawn_recovery(&storage.runtime_metadata, &definition.id, &mob_events)
                .await?;
        // Select the current durable epoch (after the last MobReset, or all
        // events if no reset has occurred). Do this before writing abandonment
        // repairs so destroy-finalizing storage remains mutation-free.
        let preliminary_epoch_start = mob_events
            .iter()
            .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
            .map_or(0, |pos| pos + 1);
        let destroy_storage_finalizing = mob_events[preliminary_epoch_start..]
            .iter()
            .any(|event| matches!(event.kind, MobEventKind::MobDestroyStorageFinalizing));
        if !destroy_storage_finalizing {
            ensure_recovered_respawn_topology_abandonments(
                storage.events.as_ref(),
                &definition.id,
                &mut mob_events,
                &placed_recovery.current_committed_event_keys,
            )
            .await?;
        }
        let epoch_start = mob_events
            .iter()
            .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
            .map_or(0, |pos| pos + 1);
        let epoch_events = &mob_events[epoch_start..];
        // Supervisor-authority recovery follows exact marker repair so all
        // downstream projections and machine seeding see one durable epoch.
        // Ordering pin (§8, DEC-P5P-7): grant recovery rides the live
        // `GrantOperatorScopes` input, whose guard is
        // `lifecycle_phase == Running` — so it must run while the
        // freshly-seeded authority is still Running, BEFORE the event replay
        // below re-applies `MobCompleted`/`MobDestroying`. A
        // completed-then-restored mob keeps its grants this way. Skipped
        // under the destroy fence like the sibling metadata recoveries:
        // destroy-finalizing storage must not re-mint facts mid-scrub.
        if !destroy_storage_finalizing {
            Self::recover_operator_grants(
                storage.runtime_metadata.clone(),
                &definition.id,
                initial_dsl_authority.as_mut(),
            )
            .await?;
        }
        let resumed_state = recovered_public_phase_from_events(epoch_events);
        let recovered_host_revocations = if destroy_storage_finalizing {
            Vec::new()
        } else {
            Self::prepare_recovered_host_revocations(
                storage.runtime_metadata.clone(),
                storage.events.clone(),
                &definition.id,
                epoch_events,
            )
            .await?
        };
        // MobMachine owns supervisor authority. Runtime metadata is the
        // mechanical persistence projection. External-binding overlays are
        // compatibility projections only.
        if !destroy_storage_finalizing {
            Self::ensure_supervisor_authority(
                storage.runtime_metadata.clone(),
                definition.id.clone(),
                initial_dsl_authority.as_mut(),
            )
            .await?;
        }
        let supervisor_authority = match storage
            .runtime_metadata
            .load_supervisor_authority(&definition.id)
            .await?
        {
            Some(record) if record.protocol_version.is_supported() => {
                if destroy_storage_finalizing {
                    Self::recover_supervisor_authority(
                        initial_dsl_authority.as_mut(),
                        &record,
                        "destroy_storage_finalizing_resume",
                    )?;
                }
                record
            }
            Some(record) => {
                return Err(MobError::WiringError(format!(
                    "unsupported supervisor bridge protocol version {} (supported {:?}; default {})",
                    record.protocol_version,
                    super::bridge_protocol::supervisor_bridge_supported_protocol_versions(),
                    super::bridge_protocol::supervisor_bridge_default_protocol_version()
                )));
            }
            None if destroy_storage_finalizing => {
                return Err(MobError::Internal(format!(
                    "cannot resume mob '{}': destroy storage finalization is in progress but supervisor runtime metadata is absent",
                    definition.id
                )));
            }
            None => {
                return Err(MobError::Internal(format!(
                    "cannot resume mob '{}': missing supervisor runtime metadata",
                    definition.id
                )));
            }
        };
        let supervisor_bridge = Arc::new(
            MobSupervisorBridge::new_with_controlling_acceptor(
                &definition.id,
                supervisor_authority,
                definition
                    .backend
                    .external
                    .as_ref()
                    .and_then(|external| external.supervisor_bridge.clone()),
                controlling_acceptor.clone(),
            )
            .await?,
        );
        // Resume can bind members before any actor runs (#1500): every bind
        // delivers the posture of the machine state at that point. It is set
        // again once the lifecycle phase and intent are recovered below.
        supervisor_bridge.set_member_run_start_posture(
            super::supervisor_bridge::MemberRunStartPosture::of(initial_dsl_authority.state()),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let supervisor_startup_guard =
            SupervisorBridgeStartupGuard::new(Arc::clone(&supervisor_bridge));
        let post_bridge_epoch_start = epoch_start;
        // What the start carries out from the store-owned rows it recovers.
        let mut recovered_created_rows = super::created_identity::RecoveredCreatedRows::default();
        // Every handle of this resume, the preview its pre-activation hook
        // gets included, shares these observations with the actor.
        let lifecycle_observations = Arc::new(super::MemberLifecycleObservations::default());
        let resume_lifecycle_observations = Arc::clone(&lifecycle_observations);
        // Keep every fallible post-registration recovery step inside one
        // awaited result. Native startup then synchronously settles the
        // guard before returning an error; `Drop` remains only the
        // cancellation backstop, never the ordinary error path.
        let start_result = async {
            recover_cleanup_only_placed_carrier_signals(
                initial_dsl_authority.as_mut(),
                &placed_recovery,
            )?;
            let (command_tx, command_rx) = mpsc::channel(MOB_COMMAND_CHANNEL_CAPACITY);
            // The actor's shared work guard: one counter, handed to the
            // signal receiver, the provisioner, the handles and the actor.
            let work_guards = super::work_guard::WorkGuardCounter::new();
            let (composition_binding, composition_signal_dispatcher) =
                super::composition::binding_for_actor(
                    &runtime_adapter,
                    command_tx.clone(),
                    work_guards.clone(),
                );
            // One provisioner owns the exact attachment sidecars for the whole
            // recovered runtime. Placed-carrier cleanup, Running reconciliation,
            // and the eventual actor must never materialize through temporary
            // provisioners that the actor cannot subsequently observe.
            let runtime_provisioner = MultiBackendProvisioner::new(
                session_service.clone(),
                runtime_adapter.clone(),
                workgraph_service.clone(),
                definition.backend.external.clone(),
                Arc::clone(&supervisor_bridge),
            )
            .with_binding_persistence(definition.id.clone(), storage.runtime_metadata.clone())
            .with_composition_signal_dispatcher(composition_signal_dispatcher)
            .with_work_guards(work_guards.clone());
            let runtime_provisioner = match member_runtime_registration_hook.clone() {
                Some(hook) => runtime_provisioner.with_member_runtime_registration_hook(hook),
                None => runtime_provisioner,
            };
            let runtime_provisioner = Arc::new(match durable_resume_gate.clone() {
                Some(gate) => runtime_provisioner.with_durable_resume_gate(gate),
                None => runtime_provisioner,
            });
            drive_recovered_placed_carrier_cleanup(
                initial_dsl_authority.as_mut(),
                &storage.runtime_metadata,
                &definition.id,
                &placed_recovery,
                runtime_provisioner.as_ref(),
                Arc::clone(&supervisor_bridge),
            )
            .await?;

            // The epoch replay below sees only the events after the last
            // MobReset. Minting must still sort above every generation the
            // whole history used, so the high-water comes from every epoch,
            // before the epoch replay, and the window is sealed.
            recover_identity_generation_highwaters(initial_dsl_authority.as_mut(), &mob_events)?;

            // Generic event replay remains authoritative for local members and
            // retired history. It skips only the exact current placed projection;
            // the canonical committed carrier installs that incarnation in one
            // recovery signal after historical generations establish high-water.
            let mut replayed_endpoint_key_held = Vec::new();
            seed_mob_authority_sync_from_events_reporting(
                &mut initial_dsl_authority,
                &mob_events[post_bridge_epoch_start..],
                &definition,
                resumed_state == MobState::Completed,
                &placed_recovery.current_committed_event_keys,
                &mut replayed_endpoint_key_held,
            )?;
            recover_current_committed_placed_carrier_signals(
                initial_dsl_authority.as_mut(),
                &placed_recovery,
            )?;

            // A carrier alone may rebuild private machine state, but public roster
            // history is repaired only after that exact machine tuple has rebuilt
            // (or validated) the SAME pre-minted owner operation.  Append and
            // reload are therefore the final recovery step before projection.
            let placed_recovery = commit_placed_spawn_event_repairs(
                &storage.events,
                &storage.runtime_metadata,
                &definition.id,
                &mut mob_events,
                placed_recovery,
                placed_event_repairs,
                initial_dsl_authority.as_ref(),
                runtime_provisioner.as_ref(),
            )
            .await?;
            recover_placed_kickoff_outcome_custody(
                initial_dsl_authority.as_mut(),
                &storage.events,
                &definition.id,
                &mut mob_events,
                &placed_recovery,
            )
            .await?;
            let recovered_completion_lifecycle_intent = recover_placed_completion_outcome_custody(
                initial_dsl_authority.as_mut(),
                &storage.events,
                &definition.id,
                &mut mob_events,
            )
            .await?;
            let repaired_epoch_start = crate::roster::last_epoch_start(&mob_events);
            // The identities the replayed respawn abandonments ended: their
            // grants end once the preview handle below exists.
            let recovered_ends = if matches!(
                resumed_state,
                MobState::Running | MobState::Stopped | MobState::Completed
            ) {
                recover_pending_member_retirements(
                    initial_dsl_authority.as_mut(),
                    &mob_events[repaired_epoch_start..],
                )?
            } else {
                Vec::new()
            };
            let repaired_epoch_events = &mob_events[repaired_epoch_start..];
            // The identity store's created entry rows, after the replay and
            // before the member plan (`RecoverCreatedIdentityEntry`): a store
            // that cannot be read fails the start, never reads as no row.
            if matches!(resumed_state, MobState::Running | MobState::Stopped)
                && !destroy_storage_finalizing
            {
                recovered_created_rows = super::created_identity::recover_created_identity_entries(
                    initial_dsl_authority.as_mut(),
                    storage.identity.as_ref(),
                    &definition.id,
                    repaired_epoch_events,
                )
                .await?;
            }

            // Roster is a projection only. Build it after the authoritative
            // carrier/event reconciliation and machine recovery have succeeded.
            let mut roster = Roster::project(&mob_events);
            // A store-owned identity whose row records that its seat is
            // owed a label restamp (an update committed while its member's
            // seat row carried other labels, and no seat row has carried
            // the row's labels since) reads the row's labels on its roster
            // entry, as it did from that update's commit on: the rows are
            // read already, and nothing is built, woken or written. Every
            // other seat is left as the journal projected it, with every
            // label it carries: a difference no update and no adoption
            // made is not the start's to settle. An adoption from a roster
            // spec is such an act: its row holds the labels the host
            // declared, and the member it found was seated before the
            // identity had a row. So while that member's last seat row is
            // still the one the adoption found, its roster entry reads the
            // row's labels too, as it did from the adoption's commit on,
            // and nothing is written for it. A seat whose session no build
            // created also takes its descriptive inputs from the row: an
            // update after the seat applies at the first build.
            for (identity, spec) in &recovered_created_rows.specs {
                roster.follow_identity_row_labels(
                    identity,
                    &crate::identity::SeatLabelRow {
                        labels: &spec.labels,
                        label_restamp_owed: recovered_created_rows
                            .label_restamps_owed
                            .contains(identity),
                        adopted_from_roster: recovered_created_rows
                            .adopted_from_roster
                            .contains(identity),
                    },
                );
                if super::boot_plan::domain_member_seat_session_unborn(
                    initial_dsl_authority.state(),
                    identity,
                ) {
                    roster.set_store_owned_seat_inputs(
                        identity,
                        spec.context.clone(),
                        spec.additional_instructions.clone(),
                    );
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::normalize_sessionless_backend_runtime_modes(&mut roster);
            if resumed_state == MobState::Running
                && recovered_completion_lifecycle_intent.is_none()
                && !super::actor::lifecycle_origin_fenced(initial_dsl_authority.state())
                && start_destroy_admission.is_none()
                && runtime_adapter.is_none()
            {
                if let Some(entry) = roster.list().find(|entry| {
                    entry.member_ref.bridge_session_id().is_some()
                        && !super::member_runtime_is_host_owned(
                            initial_dsl_authority.state(),
                            &entry.agent_identity,
                        )
                }) {
                    // A missing composition dependency is known before the actor
                    // exists, so cold resume rejects synchronously and identifies
                    // the exact local member that cannot own an outbound drain.
                    return Err(MobError::MissingMemberCapability {
                        member_id: entry.agent_identity.clone(),
                        capability: crate::error::MobMemberCapability::OutboundCommsRuntime,
                        context: "local member comms-drain runtime adapter",
                    });
                }
            }
            // A member the replay recorded a restore failure because its row's
            // endpoint carries the transport key another member holds, and
            // whose incarnation no later row retired or replaced: it is
            // listed broken with the reason, named once in the log, and its
            // roster projection drops the endpoint its row carries (the
            // holder's key), as a member whose endpoint is unusable does.
            let mut seeded_restore_diagnostics = HashMap::new();
            for held in replayed_endpoint_key_held {
                let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(
                    &held.agent_identity,
                );
                let state = initial_dsl_authority.state();
                let current = state.identity_to_runtime.get(&dsl_identity)
                    == Some(
                        &crate::machines::mob_machine::AgentRuntimeId::from_domain(
                            &held.agent_runtime_id,
                        ),
                    )
                    && state.member_restore_failures.contains_key(&dsl_identity);
                if !current {
                    continue;
                }
                // One line per such member and start: the holder and the
                // peer id are named here and nowhere a caller reads.
                warn_member_endpoint_key_held(
                    &definition.id,
                    &held.agent_identity,
                    &held.holder,
                    &held.peer_id,
                    "its recorded endpoint is not restored; the member is listed broken until it is retired",
                );
                let bridge_session_id = roster
                    .get(&held.agent_identity)
                    .and_then(|entry| entry.member_ref.bridge_session_id().cloned());
                let _ = roster.set_comms_identity(&held.agent_identity, None, None);
                seeded_restore_diagnostics.insert(
                    held.agent_identity,
                    super::handle::RestoreFailureDiagnostic {
                        bridge_session_id,
                        reason: held.reason,
                        hold: None,
                        cause_data: None,
                        registration_refusal: None,
                    },
                );
            }
            // Prepare shared runtime components early so resume reconciliation can
            // wire tool dispatchers for recreated sessions to the final actor channel.
            // Restored dispatchers may read identity and historical creation
            // facts during member materialization. Seed from the committed
            // replay before binding host services; reconciliation replaces the
            // projection below after applying any recovered binding events.
            let roster_state = Arc::new(RwLock::new(RosterAuthority::from_roster(roster.clone())));
            let restore_diagnostics = Arc::new(RwLock::new(seeded_restore_diagnostics));
            let (machine_state_watch_tx, machine_state_watch_rx) =
                tokio::sync::watch::channel(initial_dsl_authority.state().clone());
            let reachability_observations =
                Arc::new(super::handle::ReachabilityObservations::default());
            // Preview and final handles share one live phase watch. Host
            // bindings and restored tools retain the preview handle.
            let (phase_watch_tx, preview_phase_rx) = tokio::sync::watch::channel(resumed_state);
            // One late-bound barrier per mob. Resume-time tool dispatchers,
            // the returned owner handle, and actor-created member tool handles
            // must all observe installations made after construction.
            let flow_target_provisioner = Arc::new(std::sync::RwLock::new(None));
            // Every public/internal handle clone and the actor share one
            // process-owned explicit-Resume operation registry. Caller
            // deadlines never own its terminal result.
            let explicit_resume_operations =
                Arc::new(super::handle::ResumeOperationRegistry::default());
            let member_admission_backlog =
                Arc::new(super::handle::MemberAdmissionBacklogGauge::default());
            let mut wiring = RuntimeWiring {
                roster: roster_state.clone(),
                dsl_authority: initial_dsl_authority,
                machine_state_watch_tx,
                phase_watch_tx,
                reachability_observations: Arc::clone(&reachability_observations),
                restore_diagnostics: restore_diagnostics.clone(),
                runtime_metadata: storage.runtime_metadata.clone(),
                identity: storage.identity.clone(),
                identity_member: storage.identity_member.clone(),
                identity_status: storage.identity_status.clone(),
                #[cfg(not(target_arch = "wasm32"))]
                identity_status_projection_order: storage.identity_status_projection_order.clone(),
                supervisor_bridge: supervisor_bridge.clone(),
                command_tx: command_tx.clone(),
                command_rx,
                composition_binding,
                // The incarnation the mob was created at: a resume keeps it.
                incarnation,
                member_residency,
                boot_plan: super::boot_plan::BootPlanOutcome::none(),
                boot_set_basis: super::boot_plan::MobBootSetBasisCell::default(),
                work_guards,
                idle_marks: Arc::default(),
            };
            let per_spawn_external_tools: super::handle::PerSpawnExternalTools = Arc::default();
            let preview_handle = MobHandle {
                // Explicit launch-site mint (A16): the building process IS the
                // owning operator; surfaces rebind clones per console principal.
                command_authority: crate::control_policy::CommandAuthority::principal(
                    crate::control_policy::MobControlPrincipal::Owner,
                ),
                command_tx: command_tx.clone(),
                roster: roster_state.clone(),
                definition: definition.clone(),
                events: storage.events.clone(),
                identity_member: storage.identity_member.clone(),
                identity: storage.identity.clone(),
                member_binding_fold: Arc::default(),
                run_store: storage.runs.clone(),
                runtime_metadata: storage.runtime_metadata.clone(),
                flow_streams: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
                session_service: session_service.clone(),
                runtime_adapter: runtime_adapter.clone(),
                restore_diagnostics,
                supervisor_bridge: supervisor_bridge.clone(),
                machine_state_watch_rx,
                operator_instruction_delivery:
                    super::operator_instruction_delivery::OperatorInstructionDeliveryShared::new(
                        definition.id.clone(),
                        wiring.member_residency.instruction_delivery_concurrency,
                    ),
                reachability_observations,
                phase_watch_rx: preview_phase_rx,
                realtime_session_factory: realtime_session_factory.clone(),
                fork_instruction_policy,
                flow_target_provisioner: Arc::clone(&flow_target_provisioner),
                explicit_resume_operations: Arc::clone(&explicit_resume_operations),
                member_admission_backlog: Arc::clone(&member_admission_backlog),
                lifecycle_observations: Arc::clone(&lifecycle_observations),
                // One overlay map for the preview, the actor and the launched
                // handle: restored members' tools keep this handle, and a
                // durable fork through any of them reads the same overlays.
                per_spawn_external_tools: Arc::clone(&per_spawn_external_tools),
                // The preview only serves the pre-activation read hook: it
                // owns nothing and observes an admission that is still open.
                public_owner: None,
                ownership: super::admission_close::MobOwnership::new(),
                admission_closed_rx: tokio::sync::watch::channel(None).1,
                incarnation: wiring.incarnation,
                registered_tool_bundles: Arc::new(tool_bundles.keys().cloned().collect()),
                realm_profile_store: storage.realm_profiles.clone(),
                boot_set_basis: wiring.boot_set_basis.clone(),
                // The receiver of the recovered runtime's provisioner, which
                // the restores and the eventual actor share.
                member_session_authorities: runtime_provisioner
                    .member_session_authorities()
                    .unwrap_or_default(),
                member_grant_mint: wiring.member_residency.member_grant_mint.clone(),
                member_tool_audience: wiring.member_residency.member_tool_audience.clone(),
                member_build_preparer: wiring.member_residency.build_preparer.clone(),
                // The preview's own tasks count into the actor's guard too.
                work_guards: wiring.work_guards.clone(),
                idle_marks: Arc::clone(&wiring.idle_marks),
            };
            // An identity a replayed respawn abandonment ended loses its
            // scoped tool grants, and those of the sessions MobMachine held
            // for it, before the mob serves: before the pre-activation read,
            // any member registration and the actor. The grants name the
            // mob's incarnation through the handle's witness
            // (`MobHandle::live_incarnation`). A busy answer is retried
            // within the abandonment's bound; another failure fails the
            // resume, and the next resume replays the abandonment and ends
            // them again (a grant already ended is left as it stands).
            #[cfg(feature = "runtime-adapter")]
            if let Some(runtime) = runtime_adapter.as_deref() {
                let live_incarnation = preview_handle.live_incarnation();
                for end in &recovered_ends {
                    let reason = format!(
                        "the identity '{}' ended: a resume abandoned its respawn",
                        end.identity
                    );
                    super::actor::end_within_abandonment_bound(|| {
                        super::actor::end_member_identity_tool_grants(
                            runtime,
                            definition.id.as_str(),
                            &live_incarnation,
                            &end.identity,
                            &end.sessions,
                            &reason,
                        )
                    })
                    .await?;
                }
            }
            #[cfg(not(feature = "runtime-adapter"))]
            let _ = recovered_ends;
            // session_service is still live here (not consumed until start_runtime_with_components)
            if let Some(hook) = before_activation {
                hook(preview_handle.read_handle()).await?;
            }

            let seeded_topology_epoch = Arc::new(std::sync::atomic::AtomicU64::new(
                wiring.dsl_authority.state().topology_epoch,
            ));

            // The host's run-start holds on restored members (#1500), staged
            // before any member runtime can register: a running mob's members
            // register in the reconcile just below.
            for entry in roster.list() {
                let Some(reasons) = restored_member_run_start_holds.get(&entry.agent_identity)
                else {
                    continue;
                };
                for reason in reasons {
                    runtime_provisioner
                        .stage_member_registration_run_start_hold(
                            &entry.member_ref,
                            reason.runtime(),
                        )
                        .await?;
                }
            }
            // A `MobStop` staged for a restored member comes from a Stop of an
            // earlier incarnation in this process (#1500): a Stop that
            // fail-stopped for cold recovery releases nothing. Reconcile it to
            // the restored posture before any member runtime can register:
            // drop it here, and a posture that holds member run starts stages
            // it again below, once the recovered phase is known. Left staged,
            // a running mob's members would register held, with no Resume to
            // release them.
            for entry in roster.list() {
                runtime_provisioner
                    .unstage_member_registration_run_start_hold(
                        &entry.member_ref,
                        meerkat_runtime::RunStartHoldReason::MobStop,
                    )
                    .await?;
            }
            let mut per_spawn_external_tools_seed = super::fork_build::RetainedOverlays::default();
            let mut recovered_direct_member_adoption_pending = false;
            let mut deferred_orchestrator_resume_notifications = Vec::new();
            let mut boot_plan_outcome = super::boot_plan::BootPlanOutcome::none();
            // A resume that only tears the mob down reconciles no member: its
            // destroy is admitted before the actor starts any work.
            if resumed_state == MobState::Running
                && recovered_completion_lifecycle_intent.is_none()
                && !super::actor::lifecycle_origin_fenced(wiring.dsl_authority.state())
                && start_destroy_admission.is_none()
            {
                (
                    recovered_direct_member_adoption_pending,
                    deferred_orchestrator_resume_notifications,
                    boot_plan_outcome,
                ) = meerkat_runtime::stack_relief::box_in_own_frame(|| Self::reconcile_resume(
                    &definition,
                    repaired_epoch_events,
                    &mut roster,
                    &session_service,
                    runtime_provisioner.as_ref(),
                    &runtime_adapter,
                    &wiring.composition_binding,
                    supervisor_bridge.clone(),
                    notify_orchestrator_on_resume,
                    default_llm_client.clone(),
                    tool_consequence_policy_registry.as_ref(),
                    &tool_bundles,
                    wiring.dsl_authority.as_mut(),
                    &seeded_topology_epoch,
                    &preview_handle,
                    &default_external_tools_provider,
                    &spawn_member_customizer,
                    storage.realm_profiles.clone(),
                    storage.runtime_metadata.clone(),
                    &mut per_spawn_external_tools_seed,
                    resume_restore_concurrency,
                    &wiring.member_residency,
                    wiring.incarnation,
                ))
                .await?;
                // T3 (ADJ-P4-1): re-derive cross-host route-install obligations
                // from the recovered durable graph facts. RECORD only — the
                // machine's `RecordRouteInstall` guards demand Running phase and
                // recovered placement/host facts, which `reconcile_resume` has
                // just replayed. Realization is deferred off the recovery path
                // (the first authenticated periodic HostStatus, host rebind, or
                // operator drive drains them), so resume never blocks on bridge
                // round trips.
                record_recovered_route_install_obligations(
                    wiring.dsl_authority.as_mut(),
                    &definition.id,
                );
            }

            let mut deferred_remote_intent_runs = BTreeSet::new();
            let mut recovered_private_remote_turns = Vec::new();
            if matches!(
                resumed_state,
                MobState::Running | MobState::Stopped | MobState::Completed
            ) {
                // Remote outcome custody depends on recovered placement and exact
                // generation/fence material. Reconstruct it for every recoverable
                // lifecycle phase; Stopped/Completed must not orphan host rows.
                let remote_turn_material =
                    super::remote_turn_reconciler::prepare_remote_turn_recovery_material(
                        storage.runs.clone(),
                        storage.events.clone(),
                        &definition.id,
                        repaired_epoch_events,
                        true,
                    )
                    .await?;
                deferred_remote_intent_runs = remote_turn_material.deferred_run_ids.clone();
                recovered_private_remote_turns = remote_turn_material
                    .intents
                    .iter()
                    .map(|intent| intent.obligation.clone())
                    .collect();
                // Startup Record repair appends to the event store after
                // `repaired_epoch_events` was sliced. Reload so custody recovery
                // validates the repaired public chain, never the stale pre-repair
                // snapshot that could lose finalized privacy rows on retry.
                // The reload reads the events appended since the resume's
                // first read; that read's own events are not decoded again.
                let remote_turn_later = resume_log.read_later(storage.events.as_ref()).await?;
                let remote_turn_mob_events =
                    resume_log.mob_events_now(&mob_events, &remote_turn_later, &definition.id);
                let remote_turn_epoch_start = remote_turn_mob_events
                    .iter()
                    .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
                    .map_or(0, |position| position + 1);
                let remote_turn_epoch_events = remote_turn_mob_events[remote_turn_epoch_start..]
                    .iter()
                    .copied()
                    .cloned()
                    .collect::<Vec<_>>();
                #[cfg(test)]
                record_start_log_read_for_test(
                    &definition.id,
                    "remote_turn_custody",
                    remote_turn_epoch_events.iter(),
                );
                recover_remote_turn_outcome_custody(
                    wiring.dsl_authority.as_mut(),
                    &remote_turn_epoch_events,
                    &remote_turn_material.intents,
                    &remote_turn_material.receipts,
                )?;
                // ACK/Dispose makes private material eligible for privacy
                // cleanup, but only the full recovery validator above proves the
                // public finalizer chain is coherent. Delete receipt-first after
                // that proof so corruption never destroys its own evidence.
                super::remote_turn_reconciler::apply_remote_turn_finalized_privacy_cleanup(
                    storage.runs.clone(),
                    &remote_turn_material.finalized_privacy_cleanup,
                )
                .await?;
            }
            // Persisted flow seeds are recovery facts, not fresh origin. Rebuild
            // them while the authority is still in its open seed phase, before a
            // recovered lifecycle intent closes every fresh RunFlow/Create* arm.
            seed_mob_authority_sync_from_flow_runs(
                &mut wiring.dsl_authority,
                storage.runs.clone(),
                storage.events.clone(),
                &definition.id,
                repaired_epoch_events,
                &deferred_remote_intent_runs,
            )
            .await?;
            if resumed_state == MobState::Running {
                apply_recovered_placed_completion_lifecycle_intent(
                    wiring.dsl_authority.as_mut(),
                    recovered_completion_lifecycle_intent,
                )?;
            }
            if matches!(resumed_state, MobState::Stopped | MobState::Completed) {
                finish_seeded_mob_authority_phase(wiring.dsl_authority.as_mut(), resumed_state)?;
                apply_recovered_placed_completion_lifecycle_intent(
                    wiring.dsl_authority.as_mut(),
                    recovered_completion_lifecycle_intent,
                )?;
            }
            // The recovered phase and lifecycle intent decide whether member
            // run starts are held (#1500): publish that before anything else
            // can bind a member.
            supervisor_bridge.set_member_run_start_posture(
                super::supervisor_bridge::MemberRunStartPosture::of(wiring.dsl_authority.state()),
            );
            // A restored mob whose member run starts are held (a Stopped
            // mob) holds its local members' runtimes from their registration
            // on: the in-memory holds of the previous process are gone, and a
            // `MobStop` an earlier incarnation in this process staged was
            // dropped above. Resume releases them, before or after they
            // register.
            if wiring.dsl_authority.state().member_run_starts_held {
                for entry in roster.list() {
                    runtime_provisioner
                        .stage_member_registration_run_start_hold(
                            &entry.member_ref,
                            meerkat_runtime::RunStartHoldReason::MobStop,
                        )
                        .await?;
                }
            }
            wiring.boot_set_basis.set(boot_plan_outcome.basis);
            wiring.boot_plan = boot_plan_outcome;

            let restore_diagnostics_snapshot =
                preview_handle.restore_diagnostics.read().await.clone();
            seed_mob_authority_restore_failures(
                &mut wiring.dsl_authority,
                &restore_diagnostics_snapshot,
            )?;
            let _ = wiring
                .machine_state_watch_tx
                .send(wiring.dsl_authority.state().clone());
            *wiring.roster.write().await = RosterAuthority::from_roster(roster);

            // Rebuild the actor's O(1) lifecycle idempotency indexes from the
            // same current reset epoch that seeded MobMachine. Leaving these
            // empty would make the automatic retirement retry append a duplicate
            // Started carrier even though replay already restored Retiring.
            let mut retired_event_index = HashSet::new();
            let mut retirement_started_event_index = HashSet::new();
            // The rotation each started retirement records, by identity, with
            // the retiring generation: a re-drive of a rotation the replay
            // recorded again plans its next incarnation from it.
            let mut rotation_records = BTreeMap::new();
            for event in repaired_epoch_events {
                match &event.kind {
                    MobEventKind::MemberRetirementStarted {
                        agent_identity,
                        generation,
                        ..
                    } => {
                        let key = format!("{}:{}", agent_identity, generation.get());
                        retirement_started_event_index.insert(key);
                        if let Some(rotation) = event.kind.retirement_rotation() {
                            rotation_records
                                .insert(agent_identity.clone(), (*generation, rotation.clone()));
                        }
                    }
                    MobEventKind::MemberRetired {
                        agent_identity,
                        generation,
                        ..
                    } => {
                        retired_event_index.insert(format!(
                            "{}:{}",
                            agent_identity,
                            generation.get()
                        ));
                        if rotation_records
                            .get(agent_identity)
                            .is_some_and(|(started, _)| started == generation)
                        {
                            rotation_records.remove(agent_identity);
                        }
                    }
                    _ => {}
                }
            }
            let rotation_records = rotation_records
                .into_iter()
                .map(|(identity, (_, record))| (identity, record))
                .collect::<BTreeMap<_, _>>();

            // The overlays restored members were rebuilt with, retained in the
            // map the preview handle (and so their tools) already share.
            *per_spawn_external_tools.write().await = per_spawn_external_tools_seed;
            // The log the actor's indexes are seeded from, as the store
            // holds it now: the first read's decode and the events appended
            // since.
            let boot_replay = resume_log.read_later(storage.events.as_ref()).await?;
            let boot_replay = resume_log.whole_log_now(mob_events, boot_replay);
            Self::start_runtime_with_components(
                definition,
                wiring,
                storage.events.clone(),
                storage.runs.clone(),
                session_service,
                runtime_adapter,
                Arc::clone(&runtime_provisioner),
                runtime_provisioner.session_ops_adapter(),
                tool_bundles,
                default_llm_client,
                tool_consequence_policy_registry,
                default_external_tools_provider,
                identity_local_external_tools_provider,
                spawn_base_prompt_source,
                spawn_member_customizer,
                storage.realm_profiles.clone(),
                storage.forked_participants.clone(),
                notify_orchestrator_on_resume,
                recovered_direct_member_adoption_pending,
                deferred_orchestrator_resume_notifications,
                per_spawn_external_tools,
                retired_event_index,
                retirement_started_event_index,
                // Respawn is a live helper composition, not a durable replacement
                // operation. A recovered Started-without-terminal worker therefore
                // completes ordinary retirement; only a successor already present
                // in the replay stream consumes a temporary topology hold.
                HashSet::new(),
                rotation_records,
                deferred_remote_intent_runs,
                recovered_private_remote_turns,
                recovered_host_revocations,
                placed_recovery.next_carrier_fence_token,
                !destroy_storage_finalizing,
                flow_target_provisioner,
                explicit_resume_operations,
                member_admission_backlog,
                lifecycle_observations,
                realtime_session_factory,
                fork_instruction_policy,
                controlling_acceptor,
                member_live_host,
                // Cold resume already bound the preview handle before any
                // member registration or reconciliation could execute work.
                None,
                start_destroy_admission,
                Some(boot_replay),
            )
            .await
        }
        .await;
        if start_result.is_err() {
            // The resume failed before its actor ran (the actor is spawned
            // last, and nothing after it fails), so no actor will ever
            // record how it ended. The preview handle a pre-activation hook
            // kept reads as a mob that stopped, never as a live one: a host
            // binding that refuses to replace a live mob's binding admits a
            // later resume of the same store.
            resume_lifecycle_observations.record_actor_task_end(super::ActorTaskEnd::Lost);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let handle = supervisor_startup_guard.settle(start_result).await?;
        #[cfg(target_arch = "wasm32")]
        let handle = start_result?;
        // A created entry owed its seat (a build that predates created
        // entries retired its member) is seated again once the mob runs, and
        // a store-owned update's role migration a crash left owed is carried
        // out.
        handle
            .carry_out_store_owned_rows_at_start(
                recovered_created_rows.role_migrations_owed,
                recovered_created_rows.pending_constructions,
            )
            .await;
        Ok(handle)
    }

    async fn sync_definition_with_spec_store(
        storage: &MobStorage,
        definition: &MobDefinition,
        definition_epoch: u64,
    ) -> Result<(), MobError> {
        storage
            .converge_definition_projection(definition, definition_epoch)
            .await
            .map(|_| ())
    }

    async fn ensure_supervisor_authority(
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
        mob_id: MobId,
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    ) -> Result<(), MobError> {
        let default_protocol_version =
            super::bridge_protocol::supervisor_bridge_default_protocol_version();
        match runtime_metadata.load_supervisor_authority(&mob_id).await? {
            None => {
                let record =
                    crate::store::SupervisorAuthorityRecord::generate(default_protocol_version);
                let mut prepared =
                    crate::machines::mob_machine::MobMachineAuthority::recover_from_state(
                        authority.state().clone(),
                    )
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "could not prepare supervisor authority provision: {error}"
                        ))
                    })?;
                let transition = crate::machines::mob_machine::MobMachineMutator::apply(
                    &mut prepared,
                    record.dsl_provision_input(),
                )
                .map_err(|error| {
                    MobError::Internal(format!(
                        "generated supervisor authority rejected provision: {error}"
                    ))
                })?;
                let persistence_authority =
                    crate::store::SupervisorAuthorityPersistenceAuthority::from_transition(
                        &record,
                        &transition,
                    )?;
                let inserted = runtime_metadata
                    .put_supervisor_authority_if_absent(&mob_id, &record, &persistence_authority)
                    .await?;
                if inserted {
                    *authority = prepared;
                } else {
                    let Some(existing) =
                        runtime_metadata.load_supervisor_authority(&mob_id).await?
                    else {
                        return Err(MobError::Internal(format!(
                            "supervisor authority initialization for mob '{mob_id}' lost the insert race but no record is present"
                        )));
                    };
                    if !existing.protocol_version.is_supported() {
                        return Err(MobError::WiringError(format!(
                            "unsupported supervisor bridge protocol version {} (supported {:?}; default {})",
                            existing.protocol_version,
                            super::bridge_protocol::supervisor_bridge_supported_protocol_versions(),
                            default_protocol_version
                        )));
                    }
                    Self::recover_supervisor_authority(
                        authority,
                        &existing,
                        "resume_after_insert_race",
                    )?;
                }
            }
            Some(record) if record.protocol_version.is_supported() => {
                Self::recover_supervisor_authority(authority, &record, "resume")?;
            }
            Some(record) => {
                return Err(MobError::WiringError(format!(
                    "unsupported supervisor bridge protocol version {} (supported {:?}; default {})",
                    record.protocol_version,
                    super::bridge_protocol::supervisor_bridge_supported_protocol_versions(),
                    default_protocol_version
                )));
            }
        }

        Ok(())
    }

    fn recover_supervisor_authority(
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
        record: &crate::store::SupervisorAuthorityRecord,
        context: &str,
    ) -> Result<(), MobError> {
        authority
            .apply_signal(record.dsl_recover_signal())
            .map(|_| ())
            .map_err(|error| {
                MobError::Internal(format!(
                    "generated supervisor authority rejected recovery ({context}): {error}"
                ))
            })
    }

    /// Recover unfinished controller BindHost ceremonies before placed
    /// carrier recovery. A Started-only row restores the exact pending
    /// ordinary/replacement region from event truth. A Confirmed ACK is
    /// sufficient to insert the byte-exact local authority record without a
    /// bootstrap-token replay; conflict never overwrites. Once that record is
    /// durable, the existing host-record recovery restores Bound and this
    /// helper closes the structural operation with Completed.
    async fn prepare_recovered_host_binds(
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
        event_store: Arc<dyn crate::store::MobEventStore>,
        mob_id: &MobId,
        mob_events: &mut Vec<crate::event::MobEvent>,
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    ) -> Result<(), MobError> {
        let epoch_start = mob_events
            .iter()
            .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
            .map_or(0, |position| position + 1);
        let epoch_events = &mob_events[epoch_start..];
        let anchors = super::actor::pending_host_bind_anchors(epoch_events)?;
        if anchors.is_empty() {
            return Ok(());
        }
        if epoch_events
            .iter()
            .any(|event| matches!(event.kind, MobEventKind::MobDestroyStorageFinalizing))
        {
            return Err(MobError::Internal(format!(
                "mob '{mob_id}' entered destroy storage finalization with unfinished host-bind authority"
            )));
        }

        for anchor in anchors {
            match anchor.confirmed_authority {
                Some(record) => {
                    let recovery_authority =
                        crate::store::MobHostAuthorityPersistenceAuthority::from_confirmed_bind_anchor(
                            &anchor.request,
                            &record,
                        )?;
                    match runtime_metadata
                        .load_mob_host_authority(mob_id, &record.host_id)
                        .await?
                    {
                        Some(existing) if existing == record => {}
                        Some(_) => {
                            return Err(MobError::Internal(format!(
                                "confirmed host bind '{}' conflicts with the durable authority row for host '{}'",
                                anchor.operation_id, record.host_id
                            )));
                        }
                        None => {
                            let inserted = runtime_metadata
                                .put_mob_host_authority_if_absent(
                                    mob_id,
                                    &record,
                                    &recovery_authority,
                                )
                                .await?;
                            if !inserted {
                                let existing = runtime_metadata
                                    .load_mob_host_authority(mob_id, &record.host_id)
                                    .await?;
                                if existing.as_ref() != Some(&record) {
                                    return Err(MobError::Internal(format!(
                                        "confirmed host bind '{}' lost an insert race to conflicting authority for host '{}'",
                                        anchor.operation_id, record.host_id
                                    )));
                                }
                            }
                        }
                    }
                    let completed = event_store
                        .append(crate::event::NewMobEvent {
                            mob_id: mob_id.clone(),
                            timestamp: None,
                            kind: MobEventKind::RemoteHostBindCompleted {
                                operation_id: anchor.operation_id,
                                host_id: record.host_id,
                                authority_epoch: record.authority_epoch,
                                binding_generation: record.binding_generation,
                            },
                        })
                        .await?;
                    mob_events.push(completed);
                }
                None => {
                    if runtime_metadata
                        .load_mob_host_authority(mob_id, &anchor.request.host_id)
                        .await?
                        .is_some()
                    {
                        return Err(MobError::Internal(format!(
                            "unconfirmed host bind '{}' conflicts with an active durable authority row for host '{}'",
                            anchor.operation_id, anchor.request.host_id
                        )));
                    }
                    authority
                        .apply_signal(
                            crate::machines::mob_machine::MobMachineSignal::RecoverHostBindRequest {
                                host_id: crate::machines::mob_machine::HostId::from(
                                    anchor.request.host_id.clone(),
                                ),
                                expected_endpoint: crate::machines::mob_machine::PeerAddress::from(
                                    anchor.request.endpoint.clone(),
                                ),
                                binding_generation: anchor.request.binding_generation,
                                replacement: anchor.request.replacement,
                            },
                        )
                        .map(|_| ())
                        .map_err(|error| {
                            MobError::Internal(format!(
                                "generated host bind request rejected recovery for host '{}' operation '{}' : {error}",
                                anchor.request.host_id, anchor.operation_id
                            ))
                        })?;
                }
            }
        }
        Ok(())
    }

    async fn prepare_recovered_host_revocations(
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
        event_store: Arc<dyn crate::store::MobEventStore>,
        mob_id: &MobId,
        epoch_events: &[crate::event::MobEvent],
    ) -> Result<Vec<String>, MobError> {
        let anchors = super::actor::pending_host_revoke_anchors(epoch_events)?;
        let mut retry_hosts = Vec::new();
        for anchor in anchors {
            let current = runtime_metadata
                .load_mob_host_authority(mob_id, &anchor.host_id)
                .await?;
            if current.as_ref().is_some_and(|record| {
                record.authority_epoch == anchor.epoch
                    && record.binding_generation == anchor.binding_generation
            }) {
                retry_hosts.push(anchor.host_id);
                continue;
            }
            if !anchor.confirmed {
                return Err(MobError::Internal(format!(
                    "unfinished host revoke '{}' lost its host authority record before a durable remote confirmation",
                    anchor.operation_id,
                )));
            }
            // The local authority row is already absent (or a later binding
            // replaced it), so the old operation's local terminal holds. Close
            // the exact anchor synchronously before exposing the resumed handle;
            // this prevents it from targeting a later same-epoch rebind.
            event_store
                .append(crate::event::NewMobEvent {
                    mob_id: mob_id.clone(),
                    timestamp: None,
                    kind: MobEventKind::RemoteHostRevokeCompleted {
                        operation_id: anchor.operation_id,
                        host_id: anchor.host_id,
                        epoch: anchor.epoch,
                        binding_generation: anchor.binding_generation,
                    },
                })
                .await?;
        }
        Ok(retry_hosts)
    }

    /// Restore controlling-side host binding facts (FLAG-3(a)) from the
    /// durable `MobHostAuthorityRecord` family into the generated MobMachine
    /// authority via the `RecoverHostBinding` signal — the exact sibling of
    /// [`Self::recover_supervisor_authority`]. Without this, a controlling
    /// restart orphans bound hosts into an operator dead-end (the host says
    /// `AlreadyBound`; the controlling side forgot the host existed, §9).
    async fn recover_host_bindings(
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
        mob_id: &MobId,
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
        context: &str,
    ) -> Result<(), MobError> {
        for (host_id, binding_generation) in runtime_metadata
            .list_mob_host_binding_generation_highwaters(mob_id)
            .await?
        {
            if binding_generation == 0 {
                continue;
            }
            authority
                .apply_signal(
                    crate::machines::mob_machine::MobMachineSignal::RecoverHostBindingGenerationHighwater {
                        host_id: crate::machines::mob_machine::HostId::from(host_id.clone()),
                        binding_generation,
                    },
                )
                .map(|_| ())
                .map_err(|error| {
                    MobError::Internal(format!(
                        "generated durable host binding generation highwater rejected recovery for host '{host_id}' ({context}): {error}"
                    ))
                })?;
        }
        for record in runtime_metadata.list_mob_host_authorities(mob_id).await? {
            authority
                .apply_signal(record.dsl_recover_signal())
                .map(|_| ())
                .map_err(|error| {
                    MobError::Internal(format!(
                        "generated host binding authority rejected recovery for host '{}' ({context}): {error}",
                        record.host_id
                    ))
                })?;
        }
        Ok(())
    }

    /// Restore the controller-side generation tombstones retained by durable
    /// revoke intents. `RemoteHostRevokeStarted` is the earliest durable
    /// point at which a generation has been consumed remotely, so every such
    /// row contributes to the per-host highwater even when the active host
    /// authority row was later deleted.
    fn recover_host_binding_generation_highwaters(
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
        events: &[crate::event::MobEvent],
        context: &str,
    ) -> Result<(), MobError> {
        let mut highwaters = BTreeMap::<String, u64>::new();
        let epoch_start = events
            .iter()
            .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
            .map_or(0, |position| position + 1);
        for event in &events[epoch_start..] {
            let tuple = match &event.kind {
                MobEventKind::RemoteHostBindStarted { request, .. } => {
                    Some((&request.host_id, request.binding_generation))
                }
                MobEventKind::RemoteHostRevokeStarted {
                    host_id,
                    binding_generation,
                    ..
                } => Some((host_id, *binding_generation)),
                _ => None,
            };
            let Some((host_id, binding_generation)) = tuple else {
                continue;
            };
            if binding_generation == 0 {
                continue;
            }
            highwaters
                .entry(host_id.clone())
                .and_modify(|current| *current = (*current).max(binding_generation))
                .or_insert(binding_generation);
        }
        for (host_id, binding_generation) in highwaters {
            authority
                .apply_signal(
                    crate::machines::mob_machine::MobMachineSignal::RecoverHostBindingGenerationHighwater {
                        host_id: crate::machines::mob_machine::HostId::from(host_id.clone()),
                        binding_generation,
                    },
                )
                .map(|_| ())
                .map_err(|error| {
                    MobError::Internal(format!(
                        "generated host binding generation highwater rejected recovery for host '{host_id}' ({context}): {error}"
                    ))
                })?;
        }
        Ok(())
    }

    /// Restore only authenticated revoke terminals. A Started/highwater row
    /// fences reuse but is not proof that a committed G carrier was disposed;
    /// dormant ordinary retire/destroy requires this exact tombstone.
    fn recover_confirmed_host_binding_revocations(
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
        events: &[crate::event::MobEvent],
        context: &str,
    ) -> Result<(), MobError> {
        let tombstones = events
            .iter()
            .filter_map(|event| match &event.kind {
                MobEventKind::RemoteHostRevokeConfirmed {
                    host_id,
                    binding_generation,
                    ..
                }
                | MobEventKind::RemoteHostRevokeCompleted {
                    host_id,
                    binding_generation,
                    ..
                } if *binding_generation > 0 => Some((host_id.clone(), *binding_generation)),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        for (host_id, binding_generation) in tombstones {
            authority
                .apply_signal(
                    crate::machines::mob_machine::MobMachineSignal::RecoverConfirmedHostBindingRevocation {
                        host_id: crate::machines::mob_machine::HostId::from(host_id.clone()),
                        binding_generation,
                    },
                )
                .map(|_| ())
                .map_err(|error| {
                    MobError::Internal(format!(
                        "generated confirmed host binding revocation rejected recovery for host '{host_id}' generation {binding_generation} ({context}): {error}"
                    ))
                })?;
        }
        Ok(())
    }

    /// Restore principal control-scope grants (§8) from the durable
    /// [`crate::store::MobOperatorGrantRecord`] rows into the generated
    /// MobMachine authority — the sibling of [`Self::recover_host_bindings`].
    ///
    /// The frozen catalog has no grant recovery SIGNAL; recovery rides the
    /// live `GrantOperatorScopes` input (the placed-member posture: recovery
    /// rides the same admission ladder the live write walked). The caller
    /// must invoke this while the seeded authority is still `Running` —
    /// BEFORE `seed_mob_authority_sync_from_events` replays lifecycle events
    /// — because the grant transition guards `lifecycle_phase == Running`.
    /// Expiry replays verbatim: only the enforcement seam evaluates it, so a
    /// restored mob's expired grants stay expired with zero persisted
    /// derived state.
    async fn recover_operator_grants(
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
        mob_id: &MobId,
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    ) -> Result<(), MobError> {
        for record in runtime_metadata.list_mob_operator_grants(mob_id).await? {
            apply_seeded_mob_input(
                authority,
                record.dsl_grant_input(),
                "recover_operator_grant",
            )?;
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn normalize_sessionless_backend_runtime_modes(roster: &mut Roster) {
        let identities = roster
            .list_all()
            .map(|entry| entry.agent_identity.clone())
            .collect::<Vec<_>>();
        for identity in identities {
            if let Some(entry) = roster.get_by_identity_mut(&identity) {
                entry.runtime_mode = Self::normalize_runtime_mode_for_member_ref(
                    entry.runtime_mode,
                    Some(&entry.member_ref),
                );
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn normalize_runtime_mode_for_member_ref(
        runtime_mode: crate::MobRuntimeMode,
        member_ref: Option<&crate::event::MemberRef>,
    ) -> crate::MobRuntimeMode {
        match member_ref {
            Some(crate::event::MemberRef::BackendPeer {
                session_id: None, ..
            }) => crate::MobRuntimeMode::TurnDriven,
            _ => runtime_mode,
        }
    }

    #[cfg(feature = "runtime-adapter")]
    #[allow(clippy::too_many_arguments)]
    async fn reconcile_resume(
        definition: &Arc<MobDefinition>,
        epoch_events: &[crate::event::MobEvent],
        roster: &mut Roster,
        session_service: &Arc<dyn MobSessionService>,
        provisioner: &MultiBackendProvisioner,
        runtime_adapter: &RuntimeAdapterOption,
        composition_binding: &super::composition::MobCompositionBinding,
        supervisor_bridge: Arc<MobSupervisorBridge>,
        notify_orchestrator_on_resume: bool,
        default_llm_client: Option<Arc<dyn LlmClient>>,
        tool_consequence_policy_registry: Option<&Arc<meerkat_core::ToolConsequencePolicyRegistry>>,
        tool_bundles: &BTreeMap<String, Arc<dyn AgentToolDispatcher>>,
        dsl_authority: &mut crate::machines::mob_machine::MobMachineAuthority,
        topology_epoch: &Arc<std::sync::atomic::AtomicU64>,
        tool_handle: &MobHandle,
        default_external_tools_provider: &Option<crate::ExternalToolsProvider>,
        spawn_member_customizer: &Option<Arc<dyn super::SpawnMemberCustomizer>>,
        realm_profile_store: Option<Arc<dyn crate::store::RealmProfileStore>>,
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
        per_spawn_external_tools_seed: &mut super::fork_build::RetainedOverlays,
        restore_concurrency: usize,
        member_residency: &super::boot_plan::MemberResidencyConfig,
        incarnation: meerkat_core::service::MobIncarnationId,
    ) -> Result<
        (
            bool,
            Vec<OrchestratorResumeNotification>,
            super::boot_plan::BootPlanOutcome,
        ),
        MobError,
    > {
        let recovered_direct_member_adoption_pending = runtime_metadata
            .list_external_binding_overlays(&definition.id)
            .await?
            .iter()
            .any(|record| {
                record.status == crate::store::ExternalBindingOverlayStatus::DirectBindPending
            });
        let legacy_recovered_session_bindings =
            recovered_session_bindings_without_endpoint(epoch_events);
        let recorded_continuity = recorded_continuity_intents(epoch_events);
        let operator_instruction_bodies =
            super::operator_instruction_delivery::OperatorInstructionBodies::from_events(
                epoch_events,
            );
        let mut new_recovered_session_bindings_without_endpoint = HashSet::new();
        let listed_sessions = session_service
            .list(meerkat_core::service::SessionQuery::default())
            .await?;
        // Successor search scans the realm at most once for all members.
        let mut successor_index: Option<PersistedMemberSessionIndex> = None;
        // Live bridge existence is session-service-owned truth. Do not infer it
        // from SessionSummary presence or `is_active`, because persisted-only
        // summaries are not live and idle live sessions are not "active".
        let mut active_ids = std::collections::HashSet::new();
        for summary in &listed_sessions {
            if session_service
                .live_session_actor_registered(&summary.session_id)
                .await?
            {
                active_ids.insert(summary.session_id.clone());
            }
        }

        let mut roster_entries = roster.list().cloned().collect::<Vec<_>>();
        let member_bound_sessions = roster_entries
            .iter()
            .filter_map(|entry| entry.member_ref.bridge_session_id().cloned())
            .collect::<std::collections::HashSet<_>>();
        // A fork-derived member seated with its source's overlay is restored
        // with the overlay its source is restored with, so every source is
        // restored before its forks (and a fork before the forks of it).
        super::fork_build::order_fork_sources_first(&mut roster_entries, &definition.id, |entry| {
            entry
        });
        // The per-spawn overlay each member was restored with in this pass,
        // keyed by member: what a fork of that member is restored with.
        let mut restored_overlays: BTreeMap<AgentIdentity, Option<Arc<dyn AgentToolDispatcher>>> =
            BTreeMap::new();
        let machine_state = dsl_authority.state();
        let host_owned_runtime_ids = machine_state
            .member_placement
            .keys()
            .filter_map(|identity| machine_state.identity_to_runtime.get(identity))
            .cloned()
            .collect::<HashSet<_>>();
        let machine_session_ids = machine_state
            .member_session_bindings
            .iter()
            // Host-materialized session ids belong to the remote member host
            // and must not suppress controller-local orphan reconciliation.
            .filter(|(identity, _)| !machine_state.member_placement.contains_key(*identity))
            .map(|(_, session_id)| session_id)
            // A releasing retirement-start deliberately removes the ordinary
            // member binding, but its exact session remains machine-owned by
            // the durable pending-retirement obligation. Treat that session as
            // claimed during resume so orphan reconciliation cannot archive it
            // before the routed retirement retry runs.
            .chain(
                machine_state
                    .runtime_retire_pending_sessions
                    .iter()
                    .filter(|(runtime_id, _)| !host_owned_runtime_ids.contains(*runtime_id))
                    .map(|(_, session_id)| session_id),
            )
            .map(|session_id| {
                meerkat_core::types::SessionId::parse(&session_id.0).map_err(|error| {
                    MobError::Internal(format!(
                        "resume census found invalid machine-owned session binding '{}': {error}",
                        session_id.0
                    ))
                })
            })
            .collect::<Result<std::collections::HashSet<_>, MobError>>()?;

        // Archive orphan sessions that are active but not present in
        // MobMachine's recovered identity→session binding authority.
        for session_id in active_ids.difference(&machine_session_ids) {
            if session_service
                .session_belongs_to_mob(session_id, &definition.id)
                .await
                && let Err(error) = session_service
                    .archive_with_mob_lifecycle_authority(session_id)
                    .await
                && !matches!(error, meerkat_core::service::SessionError::NotFound { .. })
            {
                return Err(error.into());
            }
        }
        // This start's member plan: MobMachine decides, from its typed facts
        // and one store-wide runtime obligation scan, which seated members
        // are materialized now (the boot set). Every other member stays
        // Dormant: no session read, no provision, no registration.
        let obligations = super::boot_plan::scan_boot_obligations(
            runtime_adapter.as_ref(),
            dsl_authority.state(),
            &definition.id,
            incarnation,
        )
        .await?;
        let notified_orchestrators = super::boot_plan::notified_orchestrators(
            definition,
            notify_orchestrator_on_resume,
            dsl_authority.state(),
        );
        let boot_plan = super::boot_plan::apply_boot_materialization_plan(
            dsl_authority,
            member_residency,
            &obligations,
            &notified_orchestrators,
            "resume_plan_boot_materialization",
        )?;
        // Recreate the sessions of the boot set: each member's reads and
        // provision running alongside other members' (at most
        // `restore_concurrency` at a time) and every write applied in roster
        // order. See `restore_resumed_members`.
        let restore_set = resume_restore_set(
            &roster_entries,
            roster,
            dsl_authority.state(),
            &definition.id,
            &boot_plan.materialize,
        );
        // The host's build preparer reads through this restore's own handle,
        // the launch's owner authority, as every wake's preparation does.
        let host_read_handle = tool_handle.read_handle();
        // The restored sessions are built with the accept of their comms
        // listeners held. Each restore hands this guard the member's comms
        // runtime; the listeners are released once the trust batch below has
        // run, and on every earlier way out of this start.
        let held_member_listeners = RestoredMemberListeners::default();
        let restore_context = ResumeMemberRestoreContext {
            definition,
            session_service,
            provisioner,
            restored_listeners: Some(&held_member_listeners),
            active_ids: &active_ids,
            recorded_continuity: &recorded_continuity,
            spawn_member_customizer,
            tool_bundles,
            tool_handle,
            default_external_tools_provider,
            realm_profile_store: realm_profile_store.as_ref(),
            default_llm_client: default_llm_client.as_ref(),
            tool_consequence_policy_registry,
            member_build_preparer: member_residency.build_preparer.as_ref(),
            host_build_preparation_bound: member_residency.wake_timeout,
            host_read_handle: &host_read_handle,
            unreadable_view_is_retryable: false,
            operator_instruction_bodies: &operator_instruction_bodies,
            operator_instruction_journal: Some(epoch_events),
            operator_instruction_member_rows: None,
        };
        // The restore pass is built in a frame of its own; what it writes
        // through is named first, so the pass borrows values this frame owns.
        let mut restore_commit = MemberRestoreCommit {
            authority: &mut *dsl_authority,
            roster: RestoreRoster::Building(&mut *roster),
            per_spawn_external_tools_seed: RestoreOverlays::Building(
                &mut *per_spawn_external_tools_seed,
            ),
            restored_overlays: &mut restored_overlays,
            tool_handle,
            composition_binding,
        };
        let mut successor_search = MemberSuccessorSearch {
            listed_sessions: &listed_sessions,
            member_bound_sessions: &member_bound_sessions,
            index: &mut successor_index,
            recovered_without_endpoint: &mut new_recovered_session_bindings_without_endpoint,
        };
        meerkat_runtime::stack_relief::box_in_own_frame(|| {
            restore_resumed_members(
                &restore_context,
                restore_set,
                restore_concurrency,
                &mut restore_commit,
                &mut successor_search,
            )
        })
        .await?;
        // `on_demand_verified`: one read-only durable verdict for each member
        // the plan leaves Dormant, before the mob reports ready. A member whose
        // durable session cannot be resumed is Broken through the machine, as
        // an eager restore would leave it, with nothing materialized.
        verify_planned_dormant_members(
            &boot_plan,
            &roster_entries,
            dsl_authority,
            tool_handle,
            &super::boot_plan::VerifiedPassContext {
                mob_id: &definition.id,
                session_service,
                listed_sessions: &listed_sessions,
                member_bound_sessions: &member_bound_sessions,
                concurrency: restore_concurrency,
                progress: None,
            },
            &mut successor_index,
        )
        .await?;

        // Refresh live endpoint projections before the shared topology repair.
        // Roster replay supplies member metadata, but MobMachine remains the
        // behavior authority for trust repair and pruning.
        let entries = roster.list().cloned().collect::<Vec<_>>();
        let restore_diagnostics_snapshot = tool_handle.restore_diagnostics.read().await.clone();
        seed_mob_authority_restore_failures(dsl_authority, &restore_diagnostics_snapshot)?;
        let broken_members = restore_diagnostics_snapshot
            .keys()
            .cloned()
            .collect::<HashSet<_>>();
        #[cfg(feature = "runtime-adapter")]
        {
            for entry in &entries {
                if broken_members.contains(&entry.agent_identity) {
                    continue;
                }
                if super::member_runtime_is_host_owned(dsl_authority.state(), &entry.agent_identity)
                {
                    // The member host owns the projected session binding and
                    // its operation-owner context. `active_ids` is local-only.
                    continue;
                }
                let Some(bridge_session_id) = entry.member_ref.bridge_session_id() else {
                    continue;
                };
                if !active_ids.contains(bridge_session_id) {
                    continue;
                }
                let Some(adapter) = runtime_adapter.as_ref() else {
                    return Err(MobError::Internal(format!(
                        "resume operation owner binding for active member '{}' requires MeerkatMachine runtime authority",
                        entry.agent_identity
                    )));
                };
                bind_seeded_session_operation_owner_context(
                    provisioner,
                    adapter,
                    dsl_authority,
                    entry,
                    bridge_session_id,
                    "resume_active_member_operation_owner_binding",
                )
                .await?;
            }
        }
        for entry in &entries {
            let dsl_identity =
                crate::machines::mob_machine::AgentIdentity::from_domain(&entry.agent_identity);
            if recovered_endpoint_runtime_is_retiring(dsl_authority.state(), &dsl_identity) {
                // Retirement replay restored the exact endpoint from the
                // durable start marker. Never replace it with a freshly
                // materialized runtime identity during resume: reciprocal
                // cleanup must target the trust row for the retiring runtime.
                continue;
            }
            if super::member_runtime_is_host_owned(dsl_authority.state(), &entry.agent_identity) {
                // Cross-host recovery owns the exact member endpoint. Never
                // derive it from the controller's local session backend.
                continue;
            }
            if broken_members.contains(&entry.agent_identity) {
                let _ = roster.set_comms_identity(&entry.agent_identity, None, None);
                continue;
            }
            // A Dormant member has no comms runtime in this process: its
            // durable endpoint stands (the topology reconcile projects it),
            // and its wake checks the endpoint it materializes against it.
            if super::boot_plan::domain_member_is_dormant(
                dsl_authority.state(),
                &entry.agent_identity,
            ) {
                continue;
            }
            if let Some(comms_a) = provisioner.comms_runtime(&entry.member_ref).await {
                // Per-member isolation (#1262): an unusable or changed live
                // endpoint breaks only this member, never the whole boot.
                let (Some(peer_id_a), Some(key_a)) = (comms_a.peer_id(), comms_a.public_key())
                else {
                    record_seeded_member_endpoint_broken(
                        dsl_authority,
                        roster,
                        &tool_handle.restore_diagnostics,
                        entry,
                        member_endpoint_broken_reason(
                            &entry.agent_identity,
                            "its live comms runtime exposes no peer id or public key",
                        ),
                    )
                    .await?;
                    continue;
                };
                let name_a = super::actor::render_member_comms_name(
                    definition.id.as_str(),
                    entry.role.as_str(),
                    entry.agent_identity.as_str(),
                )?;
                let spec = provisioner
                    .trusted_peer_spec(&entry.member_ref, &name_a, &key_a)
                    .await?;
                let recovered_binding_without_endpoint = entry
                    .member_ref
                    .bridge_session_id()
                    .is_some_and(|bridge_session_id| {
                        new_recovered_session_bindings_without_endpoint
                            .contains(&entry.agent_identity)
                            || legacy_recovered_session_bindings
                                .get(&entry.agent_identity)
                                .is_some_and(|(runtime_id, recovered_session_id)| {
                                    runtime_id == &entry.agent_runtime_id
                                        && recovered_session_id == bridge_session_id
                                })
                    });
                if !recovered_binding_without_endpoint {
                    let candidate = crate::machines::mob_machine::MemberPeerEndpoint::from(&spec);
                    if let Some(durable) = dsl_authority
                        .state()
                        .member_peer_endpoints
                        .get(&dsl_identity)
                        .filter(|durable| *durable != &candidate)
                        .cloned()
                    {
                        record_seeded_member_endpoint_broken(
                            dsl_authority,
                            roster,
                            &tool_handle.restore_diagnostics,
                            entry,
                            member_endpoint_broken_reason(
                                &entry.agent_identity,
                                &member_endpoint_mismatch_detail(&candidate, &durable),
                            ),
                        )
                        .await?;
                        continue;
                    }
                }
                let _ = roster.set_comms_identity(
                    &entry.agent_identity,
                    Some(peer_id_a),
                    Some(key_a.clone()),
                );
                if recovered_binding_without_endpoint {
                    let bridge_session_id =
                        entry.member_ref.bridge_session_id().ok_or_else(|| {
                            MobError::Internal(format!(
                                "recovered endpoint upgrade for '{}' lost its bridge session",
                                entry.agent_identity
                            ))
                        })?;
                    // MobMachine may refuse the endpoint the member's session
                    // came up with. While another member holds its transport
                    // key, that breaks this member alone, as a refused
                    // registration below does; every other refusal fails
                    // the start, as before.
                    let recovered_event = match append_recovered_session_binding(
                        dsl_authority,
                        &tool_handle.events,
                        &definition.id,
                        entry,
                        bridge_session_id,
                        Some(spec.clone()),
                        "resume_upgrade_recovered_member_peer_endpoint",
                    )
                    .await
                    {
                        Ok(event) => event,
                        Err(error) => {
                            let Some(reason) = seeded_member_endpoint_key_held_reason(
                                dsl_authority.state(),
                                &definition.id,
                                &entry.agent_identity,
                                &spec,
                            ) else {
                                return Err(error);
                            };
                            record_seeded_member_endpoint_broken(
                                dsl_authority,
                                roster,
                                &tool_handle.restore_diagnostics,
                                entry,
                                reason,
                            )
                            .await?;
                            continue;
                        }
                    };
                    roster.apply(&recovered_event);
                    tool_handle
                        .roster
                        .write()
                        .await
                        .apply_event(&recovered_event);
                } else if dsl_authority
                    .state()
                    .member_peer_endpoints
                    .contains_key(&dsl_identity)
                {
                    // The durable endpoint equals the live one (checked
                    // above): this incarnation re-admits it. A refusal
                    // breaks this member alone.
                    if let Err(error) = register_seeded_member_peer(
                        dsl_authority,
                        &entry.agent_identity,
                        &entry.agent_runtime_id,
                        entry.generation,
                        entry.fence_token,
                        &spec,
                        "resume_register_member_peer",
                    ) {
                        let reason = seeded_member_endpoint_refused_reason(
                            dsl_authority.state(),
                            &definition.id,
                            entry,
                            &spec,
                            &error.to_string(),
                        );
                        record_seeded_member_endpoint_broken(
                            dsl_authority,
                            roster,
                            &tool_handle.restore_diagnostics,
                            entry,
                            reason,
                        )
                        .await?;
                        continue;
                    }
                } else if let Err(detail) = record_first_seeded_member_endpoint(
                    dsl_authority,
                    roster,
                    tool_handle,
                    &definition.id,
                    entry,
                    &spec,
                )
                .await
                {
                    let reason = seeded_member_endpoint_refused_reason(
                        dsl_authority.state(),
                        &definition.id,
                        entry,
                        &spec,
                        &detail,
                    );
                    record_seeded_member_endpoint_broken(
                        dsl_authority,
                        roster,
                        &tool_handle.restore_diagnostics,
                        entry,
                        reason,
                    )
                    .await?;
                    continue;
                }
            } else if let MemberRef::BackendPeer {
                peer_id,
                session_id: None,
                ..
            } = &entry.member_ref
            {
                // New journals already restored the exact backend endpoint
                // from MemberSpawned. Keep that generation-bound descriptor:
                // the peer-only provisioner may project a different display
                // name while reconciling transport, but it is not a second
                // endpoint authority. Legacy journals still fall through and
                // recover from the live backend observation below.
                if dsl_authority
                    .state()
                    .member_peer_endpoints
                    .contains_key(&dsl_identity)
                {
                    continue;
                }
                let name = super::actor::render_member_comms_name(
                    definition.id.as_str(),
                    entry.role.as_str(),
                    entry.agent_identity.as_str(),
                )?;
                let spec = provisioner
                    .trusted_peer_spec(&entry.member_ref, &name, peer_id)
                    .await?;
                register_seeded_member_peer(
                    dsl_authority,
                    &entry.agent_identity,
                    &entry.agent_runtime_id,
                    entry.generation,
                    entry.fence_token,
                    &spec,
                    "resume_register_backend_member_peer",
                )?;
            }
        }
        reconcile_resume_topology(
            definition,
            roster,
            provisioner,
            &supervisor_bridge,
            &runtime_metadata,
            dsl_authority,
            topology_epoch,
            &tool_handle.restore_diagnostics,
        )
        .await?;
        // The trust batch restored the rows of the edges MobMachine holds:
        // the restored members' listeners begin to accept.
        drop(held_member_listeners);
        // The boot set settled (each member is bound or Broken) and every
        // legacy member's endpoint is recovered: seal the plan. From here on
        // every Dormant or Waking member has a durable endpoint or owes one,
        // so every one is peer-wakeable; the seal rebuilds the wake routes.
        // A refused seal fails no start: the mob runs with the plan unsealed,
        // and the actor rebuilds every wake route from machine state when it
        // starts, as it does after every seal.
        let mut boot_plan = boot_plan;
        match super::boot_plan::seal_boot_materialization_plan(
            dsl_authority,
            "resume_seal_boot_materialization_plan",
        ) {
            Ok(effects) => boot_plan.residency_effects.extend(effects),
            Err(error) => tracing::warn!(
                mob_id = %definition.id,
                %error,
                "MobMachine refused to seal the boot materialization plan; the mob starts with it unsealed"
            ),
        }
        let mut deferred_orchestrator_resume_notifications = Vec::new();
        if notify_orchestrator_on_resume && let Some(orchestrator) = &definition.orchestrator {
            let orchestrator_entries = dsl_authority
                .state()
                .active_member_identities_for_profile(&orchestrator.profile)
                .into_iter()
                .map(|orchestrator_identity| {
                    roster
                        .get(&orchestrator_identity)
                        .cloned()
                        .ok_or_else(|| {
                            MobError::Internal(format!(
                                "active MobMachine orchestrator '{orchestrator_identity}' has no mechanical roster entry during resume"
                            ))
                        })
                })
                .collect::<Result<Vec<_>, MobError>>()?;
            for orchestrator_entry in orchestrator_entries {
                // Planned now, so a typed planning failure still fails the
                // resume. A notification that runs the orchestrator's turn is
                // not awaited here: its model and tool work may need the very
                // restore this resume is part of (a mob tool that lists or
                // restores mobs). The actor's lifecycle owner holds it from
                // actor startup, like every orchestrator lifecycle delivery.
                let Some(plan) = plan_orchestrator_resume_notification(
                    definition,
                    &orchestrator_entry,
                    dsl_authority,
                )?
                else {
                    continue;
                };
                if plan.realizes_without_a_turn() {
                    // The notification is injected into the orchestrator's
                    // inbox before the actor exists. The marks this build
                    // hands to its actor are already made (the preview
                    // handle carries them): the session's object is marked
                    // for the idle scan before and after, as the actor's own
                    // resume step marks it (see `idle_marks`).
                    let notified_session = plan.session_id().clone();
                    super::idle_marks::note_session_inbox_handover(
                        &tool_handle.idle_marks,
                        provisioner,
                        &notified_session,
                        super::idle_marks::HandoverSite::ResumeNotification,
                    )
                    .await;
                    let realized = realize_planned_orchestrator_resume_notification(
                        plan,
                        session_service.as_ref(),
                        provisioner,
                    )
                    .await;
                    super::idle_marks::note_session_inbox_handover(
                        &tool_handle.idle_marks,
                        provisioner,
                        &notified_session,
                        super::idle_marks::HandoverSite::ResumeNotification,
                    )
                    .await;
                    realized?;
                } else {
                    deferred_orchestrator_resume_notifications.push(plan);
                }
            }
        }
        Ok((
            recovered_direct_member_adoption_pending,
            deferred_orchestrator_resume_notifications,
            super::boot_plan::BootPlanOutcome {
                awaiting_ready: super::boot_plan::BootPlanOutcome::awaiting_ready_of(
                    dsl_authority.state(),
                    &boot_plan.materialize,
                ),
                residency_effects: boot_plan.residency_effects,
                basis: obligations.basis,
            },
        ))
    }

    #[cfg(feature = "runtime-adapter")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn start_runtime(
        definition: Arc<MobDefinition>,
        incarnation: meerkat_core::service::MobIncarnationId,
        initial_roster: Roster,
        mut dsl_authority: Box<crate::machines::mob_machine::MobMachineAuthority>,
        events: Arc<dyn MobEventStore>,
        run_store: Arc<dyn MobRunStore>,
        runtime_metadata: Arc<dyn crate::store::MobRuntimeMetadataStore>,
        identity: Arc<dyn crate::store::MobIdentityStore>,
        identity_member: Option<Arc<dyn crate::store::MobIdentityMemberStore>>,
        identity_status: Arc<dyn crate::store::MobIdentityStatusStore>,
        #[cfg(not(target_arch = "wasm32"))]
        identity_status_projection_order: super::actor::IdentityStatusProjectionOrder,
        supervisor_bridge: Arc<MobSupervisorBridge>,
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: RuntimeAdapterOption,
        member_runtime_registration_hook: Option<Arc<dyn super::MemberRuntimeRegistrationHook>>,
        durable_resume_gate: Option<Arc<dyn super::DurableResumeGate>>,
        workgraph_service: Option<meerkat::WorkGraphService>,
        tool_bundles: BTreeMap<String, Arc<dyn AgentToolDispatcher>>,
        default_llm_client: Option<Arc<dyn LlmClient>>,
        tool_consequence_policy_registry: Option<Arc<meerkat_core::ToolConsequencePolicyRegistry>>,
        default_external_tools_provider: Option<crate::ExternalToolsProvider>,
        identity_local_external_tools_provider: Option<
            Arc<dyn super::IdentityLocalExternalToolsProvider>,
        >,
        spawn_base_prompt_source: Option<Arc<dyn super::spec_compiler::SpawnBasePromptSource>>,
        spawn_member_customizer: Option<Arc<dyn super::SpawnMemberCustomizer>>,
        realm_profile_store: Option<Arc<dyn crate::store::RealmProfileStore>>,
        forked_participant_store: Option<Arc<dyn crate::store::ForkedParticipantStore>>,
        notify_orchestrator_on_resume: bool,
        realtime_session_factory: Option<Arc<dyn meerkat_client::RealtimeSessionFactory>>,
        fork_instruction_policy: meerkat_core::ForkInstructionPolicy,
        controlling_acceptor: Option<ControllingAcceptorConfig>,
        member_live_host: Option<Arc<dyn meerkat_runtime::member_live::MemberLiveHost>>,
        before_activation: Option<MobBeforeActivation>,
        member_residency: super::boot_plan::MemberResidencyConfig,
    ) -> RuntimeStartFuture {
        Box::pin(async move {
            // Row #320 seed: the orphan budget is machine state, seeded once from the
            // definition's `max_orphaned_turns` limit. Covers both the create and
            // resume runtime-start paths (both route through `start_runtime`).
            let max_orphaned_turns = definition
                .limits
                .as_ref()
                .and_then(|limits| limits.max_orphaned_turns)
                .unwrap_or(8) as u64;
            apply_seeded_mob_input(
                dsl_authority.as_mut(),
                crate::machines::mob_machine::MobMachineInput::SeedOrphanBudget {
                    budget: max_orphaned_turns,
                },
                "seed_orphan_budget",
            )?;
            let (machine_state_watch_tx, _machine_state_watch_rx) =
                tokio::sync::watch::channel(dsl_authority.state().clone());
            let (phase_watch_tx, _) =
                tokio::sync::watch::channel(seeded_mob_public_phase(dsl_authority.state()));
            let (command_tx, command_rx) = mpsc::channel(MOB_COMMAND_CHANNEL_CAPACITY);
            // The actor's shared work guard: one counter, handed to the
            // signal receiver, the provisioner, the handles and the actor.
            let work_guards = super::work_guard::WorkGuardCounter::new();
            let (composition_binding, composition_signal_dispatcher) =
                super::composition::binding_for_actor(
                    &runtime_adapter,
                    command_tx.clone(),
                    work_guards.clone(),
                );
            let provisioner = MultiBackendProvisioner::new(
                session_service.clone(),
                runtime_adapter.clone(),
                workgraph_service,
                definition.backend.external.clone(),
                Arc::clone(&supervisor_bridge),
            )
            .with_binding_persistence(definition.id.clone(), runtime_metadata.clone())
            .with_composition_signal_dispatcher(composition_signal_dispatcher)
            .with_work_guards(work_guards.clone());
            let provisioner = match member_runtime_registration_hook {
                Some(hook) => provisioner.with_member_runtime_registration_hook(hook),
                None => provisioner,
            };
            let provisioner = Arc::new(match durable_resume_gate {
                Some(gate) => provisioner.with_durable_resume_gate(gate),
                None => provisioner,
            });
            let session_ops_adapter = provisioner.session_ops_adapter();
            let roster = Arc::new(RwLock::new(RosterAuthority::from_roster(initial_roster)));
            let restore_diagnostics = Arc::new(RwLock::new(HashMap::new()));
            let wiring = RuntimeWiring {
                roster,
                dsl_authority,
                machine_state_watch_tx,
                phase_watch_tx,
                reachability_observations: Arc::new(
                    super::handle::ReachabilityObservations::default(),
                ),
                restore_diagnostics,
                runtime_metadata,
                identity,
                identity_member,
                identity_status,
                #[cfg(not(target_arch = "wasm32"))]
                identity_status_projection_order,
                supervisor_bridge,
                command_tx,
                command_rx,
                composition_binding,
                incarnation,
                member_residency,
                // A created mob has no member to plan.
                boot_plan: super::boot_plan::BootPlanOutcome::none(),
                boot_set_basis: super::boot_plan::MobBootSetBasisCell::default(),
                work_guards,
                idle_marks: Arc::default(),
            };
            let flow_target_provisioner = Arc::new(std::sync::RwLock::new(None));
            let explicit_resume_operations =
                Arc::new(super::handle::ResumeOperationRegistry::default());
            let member_admission_backlog =
                Arc::new(super::handle::MemberAdmissionBacklogGauge::default());
            let lifecycle_observations = Arc::new(super::MemberLifecycleObservations::default());

            Self::start_runtime_with_components(
                definition,
                wiring,
                events,
                run_store,
                session_service,
                runtime_adapter,
                provisioner,
                session_ops_adapter,
                tool_bundles,
                default_llm_client,
                tool_consequence_policy_registry,
                default_external_tools_provider,
                identity_local_external_tools_provider,
                spawn_base_prompt_source,
                spawn_member_customizer,
                realm_profile_store,
                forked_participant_store,
                notify_orchestrator_on_resume,
                false,
                Vec::new(),
                Arc::default(),
                HashSet::new(),
                HashSet::new(),
                HashSet::new(),
                BTreeMap::new(),
                BTreeSet::new(),
                Vec::new(),
                Vec::new(),
                1,
                true,
                flow_target_provisioner,
                explicit_resume_operations,
                member_admission_backlog,
                lifecycle_observations,
                realtime_session_factory,
                fork_instruction_policy,
                controlling_acceptor,
                member_live_host,
                before_activation,
                None,
                // A create has no earlier read of its log to hand on.
                None,
            )
            .await
        })
    }

    #[cfg(feature = "runtime-adapter")]
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn start_runtime_with_components(
        definition: Arc<MobDefinition>,
        wiring: RuntimeWiring,
        events: Arc<dyn MobEventStore>,
        run_store: Arc<dyn MobRunStore>,
        session_service: Arc<dyn MobSessionService>,
        runtime_adapter: RuntimeAdapterOption,
        provisioner: Arc<MultiBackendProvisioner>,
        session_ops_adapter: Arc<super::ops_adapter::MobOpsAdapter>,
        tool_bundles: BTreeMap<String, Arc<dyn AgentToolDispatcher>>,
        default_llm_client: Option<Arc<dyn LlmClient>>,
        tool_consequence_policy_registry: Option<Arc<meerkat_core::ToolConsequencePolicyRegistry>>,
        default_external_tools_provider: Option<crate::ExternalToolsProvider>,
        identity_local_external_tools_provider: Option<
            Arc<dyn super::IdentityLocalExternalToolsProvider>,
        >,
        spawn_base_prompt_source: Option<Arc<dyn super::spec_compiler::SpawnBasePromptSource>>,
        spawn_member_customizer: Option<Arc<dyn super::SpawnMemberCustomizer>>,
        realm_profile_store: Option<Arc<dyn crate::store::RealmProfileStore>>,
        forked_participant_store: Option<Arc<dyn crate::store::ForkedParticipantStore>>,
        notify_orchestrator_on_resume: bool,
        recovered_direct_member_adoption_pending: bool,
        deferred_orchestrator_resume_notifications: Vec<OrchestratorResumeNotification>,
        per_spawn_external_tools: super::handle::PerSpawnExternalTools,
        retired_event_index: HashSet<String>,
        retirement_started_event_index: HashSet<String>,
        preserved_respawn_topology_event_index: HashSet<String>,
        rotation_records: BTreeMap<crate::ids::AgentIdentity, super::MemberRotationRecord>,
        recovered_remote_intent_runs: BTreeSet<RunId>,
        recovered_private_remote_turns: Vec<crate::event::RemoteTurnObligationEvent>,
        recovered_host_revocations: Vec<String>,
        recovered_fence_token_floor: u64,
        remote_intent_reconciler_enabled: bool,
        flow_target_provisioner: Arc<
            std::sync::RwLock<Option<super::handle::FlowTargetProvisioner>>,
        >,
        explicit_resume_operations: Arc<super::handle::ResumeOperationRegistry>,
        member_admission_backlog: Arc<super::handle::MemberAdmissionBacklogGauge>,
        lifecycle_observations: Arc<super::MemberLifecycleObservations>,
        realtime_session_factory: Option<Arc<dyn meerkat_client::RealtimeSessionFactory>>,
        fork_instruction_policy: meerkat_core::ForkInstructionPolicy,
        controlling_acceptor: Option<ControllingAcceptorConfig>,
        member_live_host: Option<Arc<dyn meerkat_runtime::member_live::MemberLiveHost>>,
        before_activation: Option<MobBeforeActivation>,
        start_destroy_admission: Option<(
            crate::control_policy::CommandAuthority,
            StartAdmittedDestroyCustodyWatch,
        )>,
        // The whole event log as the caller already read it for this start
        // (a resume: its first read's decode and the events appended
        // since); `None` reads it here.
        boot_replay: Option<Vec<crate::event::MobEvent>>,
    ) -> RuntimeStartFuture {
        Box::pin(async move {
            // The member wake path runs the cold restore recipe, which needs
            // the concrete provisioner; everything else holds the trait.
            let member_wake_provisioner = Arc::clone(&provisioner);
            let provisioner: Arc<dyn MobProvisioner> = provisioner;
            // Recover the actor-local idempotency index from durable public events
            // before spawning any runtime-owned tasks. Private remote-turn custody
            // is then overlaid below from the validated recovery material.
            //
            // Whether this start recovered remote turn rows: read here,
            // before the two recovered values are handed on.
            let start_recovered_remote_turns =
                super::remote_turn_reconciler::start_recovered_remote_turns(
                    &recovered_remote_intent_runs,
                    &recovered_private_remote_turns,
                );
            let durable_events = match boot_replay {
                Some(replayed) => replayed,
                None => events.replay_all().await?,
            };
            #[cfg(test)]
            record_start_log_read_for_test(&definition.id, "actor_start", durable_events.iter());
            #[cfg(test)]
            let actor_runtime_id = register_actor_runtime_for_test(&definition.id);
            let next_fence_token = combine_recovered_fence_token_seeds(
                next_fence_token_seed(wiring.dsl_authority.state()),
                recovered_fence_token_floor,
            );
            // Reverse-lane ingress is an explicit host-process composition fact.
            // Never invent a loopback listener here: publishing it to a different
            // machine would make route installation look converged while the peer
            // dials itself. An absent capability fails the mixed-host route closed.
            let run_store = authority_validating_mob_run_store(run_store);
            let RuntimeWiring {
                roster,
                dsl_authority,
                machine_state_watch_tx,
                phase_watch_tx: phase_watch_tx_actor,
                reachability_observations,
                restore_diagnostics,
                runtime_metadata,
                identity,
                identity_member,
                identity_status,
                #[cfg(not(target_arch = "wasm32"))]
                identity_status_projection_order,
                supervisor_bridge,
                command_tx,
                command_rx,
                composition_binding,
                incarnation,
                member_residency,
                boot_plan,
                boot_set_basis,
                work_guards,
                idle_marks,
            } = wiring;
            let handle_session_service = session_service.clone();
            let wiring_public_phase = seeded_mob_public_phase(dsl_authority.state());
            // Terminal-phase watch: seed with the initial phase so a status()
            // call before any DSL transition returns the right answer.
            phase_watch_tx_actor.send_replace(wiring_public_phase);
            let phase_watch_rx = phase_watch_tx_actor.subscribe();
            // D67: the launched handle is built without the public-owner
            // token, so every clone the actor wiring below takes is
            // non-owning; the token is attached only to the returned handle.
            let ownership = super::admission_close::MobOwnership::new();
            let (admission_closed_tx, admission_closed_rx) = tokio::sync::watch::channel(None);
            // The actor task's end guard closes admission if the task is lost.
            let task_end_ownership = Arc::clone(&ownership);
            let task_end_admission_closed_tx = admission_closed_tx.clone();
            // The operator-instruction delivery owner's bookkeeping, shared by
            // the launched handle (its status read) and the actor (a retiring
            // member's release waits on the member's delivery lock).
            let operator_instruction_delivery =
                super::operator_instruction_delivery::OperatorInstructionDeliveryShared::new(
                    definition.id.clone(),
                    member_residency.instruction_delivery_concurrency,
                );
            let handle = MobHandle {
                // Explicit launch-site mint (A16): the launching process IS the
                // owning operator — not ambient inference (gotcha #19).
                command_authority: crate::control_policy::CommandAuthority::principal(
                    crate::control_policy::MobControlPrincipal::Owner,
                ),
                command_tx: command_tx.clone(),
                roster: roster.clone(),
                definition: definition.clone(),
                events: events.clone(),
                identity_member: identity_member.clone(),
                identity: Arc::clone(&identity),
                // Starts from the fold of the log this start already
                // decoded, so the handle's first member binding history
                // reads only the journal's tail.
                member_binding_fold: Arc::new(
                    super::delivery_scope::MemberBindingFoldCache::seeded(
                        &durable_events,
                        &definition.id,
                    ),
                ),
                run_store: run_store.clone(),
                runtime_metadata: runtime_metadata.clone(),
                flow_streams: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
                session_service: handle_session_service.clone(),
                runtime_adapter: runtime_adapter.clone(),
                restore_diagnostics: restore_diagnostics.clone(),
                supervisor_bridge: supervisor_bridge.clone(),
                machine_state_watch_rx: machine_state_watch_tx.subscribe(),
                operator_instruction_delivery: Arc::clone(&operator_instruction_delivery),
                reachability_observations: Arc::clone(&reachability_observations),
                phase_watch_rx,
                realtime_session_factory,
                fork_instruction_policy,
                flow_target_provisioner: Arc::clone(&flow_target_provisioner),
                explicit_resume_operations: Arc::clone(&explicit_resume_operations),
                member_admission_backlog: Arc::clone(&member_admission_backlog),
                lifecycle_observations: Arc::clone(&lifecycle_observations),
                per_spawn_external_tools: Arc::clone(&per_spawn_external_tools),
                public_owner: None,
                ownership: Arc::clone(&ownership),
                admission_closed_rx,
                incarnation,
                registered_tool_bundles: Arc::new(tool_bundles.keys().cloned().collect()),
                realm_profile_store: realm_profile_store.clone(),
                boot_set_basis: boot_set_basis.clone(),
                member_session_authorities: provisioner
                    .member_session_authorities()
                    .unwrap_or_default(),
                member_grant_mint: member_residency.member_grant_mint.clone(),
                member_tool_audience: member_residency.member_tool_audience.clone(),
                member_build_preparer: member_residency.build_preparer.clone(),
                work_guards: work_guards.clone(),
                idle_marks: Arc::clone(&idle_marks),
            };
            if let Some(hook) = before_activation {
                hook(handle.read_handle()).await?;
            }
            // Row #320: the orphan budget is MobMachine state (seeded once in
            // `start_runtime` from `definition.limits.max_orphaned_turns`); the
            // executor no longer holds a shell-side budget.
            let actor_flow_executor =
                ActorFlowTurnExecutor::new(handle.non_owning(), provisioner.clone());
            // Phase 6 (§7.4): the member event pump manager — one detached
            // `PollMemberEvents` loop per placed member, durable cursors in the
            // runtime metadata store (DEC-P6E-9/10/11).
            let member_event_pumps = Arc::new(super::event_pump::MemberEventPumpManager::new(
                definition.id.clone(),
                supervisor_bridge.clone(),
                runtime_metadata.clone(),
                Arc::new(super::event_pump::HandleHostRuntimeIncarnationObserver {
                    handle: handle.non_owning(),
                }),
            ));
            member_event_pumps
                .install_reachability_observations(Arc::clone(&reachability_observations));
            // Cross-lane hook wiring (ADJ-P6-10, FLAG-P6F-5): ONE
            // RemoteFlowTicketRegistry per mob, shared by the executor
            // (arm/disarm) and the pump (rows-then-sidecar feed); the A17
            // pump-liveness hook routes through the actor's machine-fact
            // material derivation.
            member_event_pumps
                .install_outcome_sink(actor_flow_executor.remote_flow_ticket_registry());
            member_event_pumps.install_obligation_probe(Arc::new(
                super::event_pump::HandleObligationProbe {
                    handle: handle.non_owning(),
                },
            ));
            actor_flow_executor.install_remote_turn_obligation_pump(Arc::new(
                super::event_pump::HandleObligationPump {
                    handle: handle.non_owning(),
                },
            ));
            // The actor holds the SAME registry Arc for member-lifetime
            // boundaries (disposal lane drop, placed-respawn rematerializing
            // mark).
            let remote_flow_tickets = actor_flow_executor.remote_flow_ticket_registry();
            let intent_reconciler_provisioner = provisioner.clone();
            let intent_reconciler_tickets = remote_flow_tickets.clone();
            let kickoff_reconciler_provisioner = provisioner.clone();
            let kickoff_reconciler_metadata = runtime_metadata.clone();
            let completion_reconciler_provisioner = provisioner.clone();
            let flow_executor: Arc<dyn FlowTurnExecutor> = Arc::new(actor_flow_executor);
            let topology_service = Arc::new(super::topology::MobTopologyService::new(
                definition.topology.clone(),
            ));
            // Normalize public phase: fresh creation + stale Creating restores both
            // become Running. Persisted Stopped/Completed/Destroyed are preserved.
            let public_phase = match wiring_public_phase {
                MobState::Creating => MobState::Running,
                phase => phase,
            };
            // Plain mobs (orchestrator: None in the definition) skip orchestrator
            // guards entirely. The coordinator-bound fact is MobMachine state
            // (see `coordinator_bound` in the mob DSL), initialized to `true`
            // by the machine's init block; no shell-side bind is needed.
            let has_orchestrator = definition.orchestrator.is_some();
            let flow_engine = FlowEngine::new(
                flow_executor,
                handle.non_owning(),
                run_store.clone(),
                events.clone(),
                topology_service,
            );
            let spawn_policy = Arc::new(super::spawn_policy::SpawnPolicyService::with_policy(
                super::spawn_policy::policy_from_definition_config(
                    definition.spawn_policy.as_ref(),
                ),
            ));

            let dsl_topology_epoch = Arc::new(std::sync::atomic::AtomicU64::new(
                dsl_authority.state().topology_epoch,
            ));
            let dsl_authority_owner_token = dsl_authority.generated_authority_owner_token();

            // DEC-U3: the member-operator upcall responder is spawned next to
            // the actor and owned BY the actor (shut down when its run loop
            // exits, Drop-abort backstop). It serves member upcalls arriving on
            // the supervisor bridge runtime's inbox.
            #[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
            let upcall_responder = Some(super::upcall_responder::spawn_upcall_responder(
                handle.non_owning(),
                runtime_metadata.clone(),
            ));

            // Detached host I/O is actor-local, so recovered bound hosts start a
            // fresh volatile binding incarnation. Every later successful
            // bind/rebind/revoke boundary advances this fence and purges release
            // reservations minted by its predecessor.
            let host_binding_incarnations = dsl_authority
                .state()
                .host_bind_phase
                .iter()
                .filter(|(_, phase)| **phase == mob_dsl::HostBindPhase::Bound)
                .map(|(host_id, _)| (host_id.clone(), 1_u64))
                .collect();
            let placed_completion_durable_index = Arc::new(std::sync::Mutex::new(
                super::actor::PlacedCompletionDurableIndex::recover_with_private_remote_turns(
                    &durable_events,
                    &definition.id,
                    &recovered_private_remote_turns,
                )?,
            ));
            let placed_completion_quiesce_marker =
                super::actor::quiesce_marker_fold::PlacedCompletionQuiesceMarkerFold::seeded(
                    &durable_events,
                    &definition.id,
                );
            let identity_reconcile_holder_id = format!("mob:{}", definition.id);
            let identity_reconcile_incarnation_id =
                super::identity_incarnation_custody::mint_incarnation_id(
                    identity.incarnation_custody_store(),
                );
            let recovered_member_status_observed_at_ms = dsl_authority
                .state()
                .member_last_observed_at_ms
                .values()
                .copied()
                .max()
                .unwrap_or(0);
            let (_, next_member_status_observed_at_ms) =
                super::actor::advance_member_status_observation_clock(
                    recovered_member_status_observed_at_ms,
                    super::actor::member_status_wall_clock_ms()?,
                )?;

            let member_wakes = super::actor::member_wake::MemberWakes::new(
                member_wake_provisioner,
                &definition.id,
                command_tx.clone(),
                machine_state_watch_tx.subscribe(),
                admission_closed_tx.subscribe(),
                &durable_events,
                // The host's build preparer reads through the launch's own
                // handle on every wake, as the preactivation hook above and
                // a boot restore do.
                handle.read_handle(),
            )?;
            let actor_task_sets_mob_id = definition.id.clone();
            let mut actor = MobActor {
                definition,
                incarnation: handle.live_incarnation(),
                roster,
                events,
                placed_completion_durable_index,
                placed_completion_quiesce_marker,
                run_store,
                provisioner,
                session_ops_adapter,
                flow_engine,
                has_orchestrator,
                notify_orchestrator_on_resume,
                member_residency,
                operator_instructions:
                    super::operator_instruction_delivery::OperatorInstructionShell::new(
                        super::operator_instruction_delivery::OperatorInstructionBodies::from_events(
                            &durable_events,
                        ),
                        Arc::clone(&operator_instruction_delivery),
                    ),
                boot_set_basis,
                startup_boot_attempts: boot_plan.awaiting_ready,
                run_tasks: BTreeMap::new(),
                run_cancel_tokens: BTreeMap::new(),
                flow_exact_operations: BTreeMap::new(),
                flow_streams: handle.flow_streams.clone(),
                command_tx,
                flow_target_provisioner,
                explicit_resume_operations,
                tool_bundles,
                default_llm_client,
                tool_consequence_policy_registry,
                retired_event_index: Arc::new(RwLock::new(retired_event_index)),
                retirement_started_event_index: Arc::new(RwLock::new(
                    retirement_started_event_index,
                )),
                preserved_respawn_topology_event_index: Arc::new(RwLock::new(
                    preserved_respawn_topology_event_index,
                )),
                autonomous_initial_turns: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
                autonomous_stop_interrupts: BTreeMap::new(),
                autonomous_stop_interrupted: BTreeMap::new(),
                stop_member_outcomes: BTreeMap::new(),
                #[cfg(test)]
                resume_readiness_fault: None,
                #[cfg(test)]
                unreadable_name_at_ladder_open: None,
                pending_autonomous_stop: None,
                next_autonomous_stop_ticket: 0,
                pending_autonomous_stop_controls: VecDeque::new(),
                retained_actor_completions: VecDeque::new(),
                shutdown_exit: None,
                admission_closed: None,
                admission_closed_tx,
                ownership,
                public_owner_released: false,
                public_owner_release_backlog: 0,
                autonomous_stop_interrupt_cursor: 0,
                next_spawn_ticket: 0,
                // ADJ-8 (multi-host fence reseed): the shell fence counter must
                // sort ABOVE every replayed fence after a controlling restart —
                // the member-host dedup ladder is ORDER-comparing (StaleFence on
                // a tuple below the recorded row), so a reset-to-1 counter would
                // draw spurious permanent rejects for legitimate re-issues. The
                // machine still owns every fence guard; this is a mechanical
                // monotonicity seed over both recovered machine maxima and every
                // canonical placed carrier loaded at startup. Pending/terminal
                // carriers may already have been exactly cleaned, so the explicit
                // floor preserves their fence high-water after their machine maps
                // are intentionally resolved.
                next_fence_token: std::sync::atomic::AtomicU64::new(next_fence_token),
                pending_spawns: PendingSpawnLineage::new(),
                spawn_preparations: super::actor::spawn_preparation::SpawnPreparations::new(),
                pending_spawn_cleanup_anchors: BTreeMap::new(),
                edge_locks: Arc::new(super::edge_locks::EdgeLockRegistry::new()),
                lifecycle_tasks: tokio::task::JoinSet::new(),
                pending_lifecycle_delivery_error: None,
                actor_tasks: super::actor_task_sets::ActorTaskSets::new(actor_task_sets_mob_id),
                work_guards,
                #[cfg(feature = "runtime-adapter")]
                idle_scan_state: Default::default(),
                idle_marks,
                member_status_observations: BTreeMap::new(),
                member_status_observation_capacity: Arc::new(tokio::sync::Semaphore::new(
                    super::actor::member_status_lane::MAX_CONCURRENT_MEMBER_STATUS_OBSERVATIONS,
                )),
                member_status_view_reads:
                    super::actor::member_status_lane::MemberStatusViewReads::default(),
                #[cfg(feature = "openai-live")]
                live_durable_source_loads:
                    super::actor::live_durable_source_loads::LiveDurableSourceLoads::default(),
                next_member_status_observed_at_ms,
                member_live_mutation_tasks: tokio::task::JoinSet::new(),
                member_effect_tasks: tokio::task::JoinSet::new(),
                member_effect_queued: super::actor::member_effect_lane::ActorCustody::new(
                    std::collections::VecDeque::new(),
                ),
                member_effect_shutdown: false,
                member_effect_inflight: super::actor::member_effect_lane::ActorCustody::new(
                    BTreeMap::new(),
                ),
                member_wake_effects: tokio::sync::watch::Sender::new(BTreeSet::new()),
                next_member_effect_ticket: 0,
                retirements: BTreeMap::new(),
                stuck_retirements: BTreeMap::new(),
                rotation_records,
                shutdown_report: super::MobShutdownReport::default(),
                shutdown_deadline: None,
                #[cfg(feature = "runtime-adapter")]
                shutdown_queued_inputs: super::QueuedInputsOnShutdown::Stop,
                pending_shutdown_teardown: None,
                pending_stuck_redrives: std::collections::VecDeque::new(),
                next_retirement_ticket: 0,
                retirement_batch: None,
                wiring_io_tasks: tokio::task::JoinSet::new(),
                wiring_io_queued: std::collections::VecDeque::new(),
                wiring_io_inflight: BTreeMap::new(),
                next_wiring_io_ticket: 0,
                member_live_open_cleanup_obligations: BTreeMap::new(),
                member_live_open_cleanup_inflight: BTreeSet::new(),
                next_member_live_open_cleanup_ticket: 0,
                orphan_release_reservations: BTreeMap::new(),
                external_peer_reciprocal_trust_targets: BTreeMap::new(),
                host_binding_incarnations,
                host_runtime_incarnations: BTreeMap::new(),
                next_peer_delivery_ticket: 0,
                peer_delivery_tasks: tokio::task::JoinSet::new(),
                peer_delivery_inflight: BTreeMap::new(),
                peer_delivery_permits: Arc::new(tokio::sync::Semaphore::new(
                    super::actor::MAX_PENDING_PEER_DELIVERIES,
                )),
                session_service: handle_session_service,
                #[cfg(feature = "runtime-adapter")]
                runtime_adapter,
                #[cfg(feature = "runtime-adapter")]
                shutdown_runtime_unregister_observers: HashMap::new(),
                restore_diagnostics,
                member_revival_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
                member_admission_lanes: HashMap::new(),
                next_member_admission_ticket: Default::default(),
                pending_spawn_activations: std::collections::BTreeMap::new(),
                next_spawn_activation_ticket: Default::default(),
                retained_spawn_activation_cleanups: Vec::new(),
                policy_spawn_waiters: HashMap::new(),
                spawn_cleanup_waiters: Vec::new(),
                member_admission_backlog,
                lifecycle_observations,
                inline_step_watchdog: super::actor::ActorInlineStepWatchdog::new(),
                pending_resume_lifecycle: None,
                explicit_resume_boot_dispatch: None,
                #[cfg(feature = "runtime-adapter")]
                explicit_resume_held_listeners: RestoredMemberListeners::default(),
                pending_resume_controls: std::collections::VecDeque::new(),
                retained_resume_cleanup: Vec::new(),
                unproven_resume_cleanup: Vec::new(),
                pending_resume_rollback: None,
                resume_post_commit_member_tasks: std::collections::BTreeSet::new(),
                #[cfg(feature = "runtime-adapter")]
                resume_topology_effect_custody: Default::default(),
                #[cfg(feature = "runtime-adapter")]
                retained_resume_topology_effects: Vec::new(),
                next_resume_lifecycle_ticket: Default::default(),
                runtime_metadata,
                identity,
                identity_member,
                member_binding_fold: handle.member_binding_fold.clone(),
                identity_status,
                #[cfg(not(target_arch = "wasm32"))]
                identity_status_projection_order,
                identity_reconcile_queue: VecDeque::new(),
                identity_reconcile_enqueued: BTreeSet::new(),
                identity_admission_closed: BTreeSet::new(),
                identity_active_intent_revisions: BTreeMap::new(),
                identity_reconcile_safety_cursor: None,
                identity_reconcile_failures: Arc::new(RwLock::new(BTreeMap::new())),
                identity_reconcile_backoff: BTreeMap::new(),
                deferred_member_custody: super::actor::DeferredMemberCustodyRegistry::default(),
                #[cfg(feature = "runtime-adapter")]
                startup_member_recoveries: BTreeMap::new(),
                member_wakes,
                #[cfg(feature = "runtime-adapter")]
                host_preparation_holds: BTreeMap::new(),
                identity_reconcile_parked: BTreeMap::new(),
                spawn_panic_log_ledger: Arc::new(
                    super::panic_capture::SpawnPanicLogLedger::default(),
                ),
                identity_reconcile_holder_id,
                identity_reconcile_incarnation_id,
                supervisor_bridge,
                member_live_host,
                member_event_pumps,
                remote_flow_tickets,
                reachability_observations,
                #[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
                upcall_responder,
                spawn_policy,
                dsl_authority: *dsl_authority,
                dsl_topology_epoch,
                dsl_authority_owner_token,
                external_peer_wake_contacts: std::collections::BTreeMap::new(),
                machine_state_watch_tx,
                published_roster_revision: std::sync::atomic::AtomicU64::new(u64::MAX),
                phase_watch_tx: phase_watch_tx_actor,
                default_external_tools_provider,
                identity_local_external_tools_provider,
                per_spawn_external_tools,
                fork_instruction_policy,
                spawn_base_prompt_source,
                spawn_member_customizer,
                realm_profile_store,
                forked_participant_store,
                composition_binding,
                pending_routed_effects: Vec::new(),
                destroy_cleanup_active: false,
                durable_uncertainty_fail_stop: Default::default(),
                #[cfg(any(test, feature = "test-support"))]
                crash_stop_reply_tx: None,
                direct_member_adoption_pending: recovered_direct_member_adoption_pending,
                respawn_topology_reply_withheld: false,
                #[cfg(not(target_arch = "wasm32"))]
                controlling_acceptor: controlling_acceptor
                    .map(super::actor::ControllingAcceptorState::new),
                held_constructions: Default::default(),
            };
            #[cfg(target_arch = "wasm32")]
            let _ = controlling_acceptor;
            // A teardown-only resume admits its destroy here: after the actor
            // exists and before any recovery worker, reconciler or the actor
            // loop starts. Every decision below then reads an admitted
            // destroy, exactly as it does on the recovery of one.
            let (start_destroy_authority, start_destroy_custody) = match start_destroy_admission {
                Some((authority, custody)) => (Some(authority), Some(custody)),
                None => (None, None),
            };
            if let Some(authority) = start_destroy_authority.as_ref()
                && let Err(error) = Box::pin(actor.admit_destroy_before_start(authority)).await
            {
                return Err(match error {
                    super::handle::MobDestroyError::Mob(error) => error,
                    other => MobError::Internal(format!(
                        "destroy admission before start failed: {other}"
                    )),
                });
            }
            // A mob restored with an admitted destroy (its durable
            // MobDestroying marker) starts with admission closed, before its
            // handle escapes: nothing is spawned into it, and no owner lease
            // is granted, before the destroy's retry runs.
            actor.close_admission_if_destroy_admitted();
            // The seated members' wake routes, from this start's member plan,
            // before the actor admits any delivery: a peer send to a member
            // that is not materialized then reaches the actor, never
            // not-found.
            actor.realize_member_residency_effects(&boot_plan.residency_effects);
            // A17 recovery trigger (DEC-P6E-11): obligations survive via event
            // replay, subscriptions do not — re-derive pending remote-turn
            // obligations from recovered machine state and keep their members'
            // pumps alive so recovered flow terminals still drain.
            let recovered_obligations: Vec<crate::ids::AgentIdentity> = actor
                .dsl_authority
                .state()
                .pending_remote_turn_outcomes
                .iter()
                .chain(
                    actor
                        .dsl_authority
                        .state()
                        .committed_remote_turn_outcomes
                        .iter(),
                )
                .chain(
                    actor
                        .dsl_authority
                        .state()
                        .resolved_remote_turn_outcomes
                        .iter(),
                )
                .map(|obligation| {
                    crate::ids::AgentIdentity::from(obligation.agent_identity.0.as_str())
                })
                .chain(
                    actor
                        .dsl_authority
                        .state()
                        .pending_placed_kickoff_outcomes
                        .iter()
                        .chain(
                            actor
                                .dsl_authority
                                .state()
                                .resolved_placed_kickoff_outcomes
                                .iter(),
                        )
                        .map(|obligation| {
                            crate::ids::AgentIdentity::from(obligation.agent_identity.0.as_str())
                        }),
                )
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            // A durable MobDestroying marker is a retry anchor, not a completed
            // destroy. Public authority is already closed by destroy_admitted,
            // but the recovered actor must automatically resume the exact member,
            // host, and storage cleanup rather than waiting for an operator verb.
            // This picks the mechanism (the destroy retry) and cannot disagree
            // with the rule below, which answers Destroy wherever this is true.
            let resume_destroy_cleanup = actor.dsl_authority.state().destroy_admitted
                && actor.dsl_authority.state().lifecycle_phase
                    != crate::machines::mob_machine::MobPhase::Destroyed;
            // What the recovered mob still owes is the one rule its handles
            // observe (`owed_lifecycle_intent`); an admitted destroy is
            // driven by the destroy retry below, any other owed intent by
            // the recovery driver.
            let recovered_lifecycle_retry_intent =
                super::lifecycle_observation::owed_lifecycle_intent(actor.dsl_authority.state());
            // The answer to the first attempt at a recovered Stop or
            // Complete: the start waits for it before it hands the mob back
            // (see its end).
            let mut recovered_phase_intent_first_attempt = None;
            let mut recovered_retirements = if resume_destroy_cleanup {
                Vec::new()
            } else {
                let state = actor.dsl_authority.state();
                state
                    .identity_to_runtime
                    .iter()
                    .filter(|(_, runtime_id)| {
                        matches!(
                            state.member_state_markers.get(*runtime_id),
                            Some(crate::machines::mob_machine::MobMemberState::Retiring)
                        )
                    })
                    .map(|(identity, _)| crate::ids::AgentIdentity::from(identity.0.as_str()))
                    .collect::<Vec<_>>()
            };
            // The interrupted FreshSession rotation of a host-pending member
            // is the host's to finish: the host keeps its own record of it
            // and calls `rotate_member` again, which re-drives it once. The
            // start holds it for the host (recorded stuck with a typed cause)
            // instead of re-driving it; `redrive_retirement` re-drives it
            // too. A same-session rotation is the mob's own and is always
            // re-driven here. The hold is the actor's one predicate
            // (`rotation_held_for_host`).
            let held_for_host = recovered_retirements
                .iter()
                .filter(|identity| actor.rotation_held_for_host(identity))
                .cloned()
                .collect::<Vec<_>>();
            for identity in held_for_host {
                if actor.hold_rotation_for_host(&identity).await {
                    recovered_retirements.retain(|recovered| recovered != &identity);
                }
            }
            // Cold-recovery convergence workers are owned by this actor instance.
            // Register them before moving the actor into its run loop so every
            // terminal path can abort and join them before command-channel closure.
            if !recovered_obligations.is_empty() {
                let pump_handle = handle.non_owning();
                actor.spawn_work("recovered_remote_turn_obligation_pumps", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    for identity in recovered_obligations {
                        if let Err(error) = pump_handle.ensure_pump_for_obligation(&identity).await
                        {
                            tracing::warn!(
                                agent_identity = %identity,
                                error = %error,
                                "recovered remote-turn obligation could not keep its pump alive"
                            );
                        }
                    }
                });
            }
            if !resume_destroy_cleanup {
                for host_id in recovered_host_revocations {
                    let revoke_handle = handle.non_owning();
                    actor.spawn_work("recovered_host_revocation", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    let mut retry_delay = std::time::Duration::from_millis(25);
                    loop {
                        match revoke_handle.revoke_host(&host_id).await {
                            Ok(_) => break,
                            Err(MobError::ActorCommandChannelClosed) => break,
                            Err(error) => {
                                tracing::warn!(
                                    mob_id = %revoke_handle.mob_id(),
                                    host_id = %host_id,
                                    error = %error,
                                    retry_delay_ms = retry_delay.as_millis(),
                                    "automatic recovery of durable host revoke remains incomplete"
                                );
                                tokio::time::sleep(retry_delay).await;
                                retry_delay = retry_delay
                                    .saturating_mul(2)
                                    .min(std::time::Duration::from_secs(2));
                            }
                        }
                    }
                });
                }
            }
            for identity in recovered_retirements {
                let retire_handle = handle.non_owning();
                actor.spawn_work("recovered_member_retirement", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    recover_durable_member_retirement(&retire_handle, identity).await;
                });
            }
            if resume_destroy_cleanup {
                let destroy_handle = handle.non_owning();
                actor.spawn_work("recovered_destroy_cleanup", async move {
                #[cfg(test)]
                let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                // A destroy admitted before start is driven by its caller
                // while the caller holds its custody; the retry takes over
                // whatever remains once that custody is released.
                if let Some(custody) = start_destroy_custody {
                    let _ = custody.released.await;
                }
                let mut retry_delay = std::time::Duration::from_millis(25);
                loop {
                    match destroy_handle.destroy().await {
                        Ok(_) => break,
                        Err(super::handle::MobDestroyError::Mob(
                            MobError::ActorCommandChannelClosed,
                        )) => break,
                        Err(error) => {
                            tracing::warn!(
                                mob_id = %destroy_handle.mob_id(),
                                error = %error,
                                retry_delay_ms = retry_delay.as_millis(),
                                "automatic recovery of admitted destroy cleanup remains incomplete"
                            );
                            tokio::time::sleep(retry_delay).await;
                            retry_delay = retry_delay
                                .saturating_mul(2)
                                .min(std::time::Duration::from_secs(2));
                        }
                    }
                }
            });
            } else if let Some(intent) = recovered_lifecycle_retry_intent {
                let lifecycle_handle = handle.non_owning();
                let first_attempt_answered = if matches!(
                    intent,
                    mob_dsl::PlacedCompletionLifecycleIntentKind::Stop
                        | mob_dsl::PlacedCompletionLifecycleIntentKind::Complete
                ) {
                    let (answered, first_attempt) = tokio::sync::oneshot::channel();
                    recovered_phase_intent_first_attempt = Some(first_attempt);
                    Some(answered)
                } else {
                    None
                };
                actor.spawn_work("recovered_placed_lifecycle_intent", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    drive_recovered_placed_lifecycle_intent(
                        lifecycle_handle,
                        intent,
                        first_attempt_answered,
                    )
                    .await;
                });
            }
            // The operator-instruction delivery owner: delivers every owed
            // member's snapshot for the actor's lifetime. A non-authoritative
            // composition (a host's candidate launch over the shared mob
            // store) may not act on that store, so it delivers nothing: its
            // owed members stay owed for the authoritative launch.
            if actor.dsl_authority.state().composition_authority
                == mob_dsl::CompositionAuthorityKind::Authoritative
            {
                let delivery_task =
                    super::operator_instruction_delivery::OperatorInstructionDeliveryReconciler::run_owned(
                        handle.non_owning(),
                        Arc::clone(&operator_instruction_delivery),
                    );
                actor.spawn_service("operator_instruction_delivery_loop", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    delivery_task.await;
                });
            }
            if remote_intent_reconciler_enabled {
                let completion_reconciler_task =
                    super::placed_completion_reconciler::PlacedCompletionReconciler::run_owned(
                        handle.mob_id().clone(),
                        handle.non_owning(),
                        completion_reconciler_provisioner,
                    );
                actor.spawn_service("placed_completion_reconciler_loop", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    completion_reconciler_task.await;
                });
                let kickoff_reconciler_task =
                    super::placed_kickoff_reconciler::PlacedKickoffReconciler::run_owned(
                        handle.mob_id().clone(),
                        handle.non_owning(),
                        kickoff_reconciler_provisioner,
                        kickoff_reconciler_metadata,
                    );
                actor.spawn_service("placed_kickoff_reconciler_loop", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    kickoff_reconciler_task.await;
                });
                // Seed the reconciler's epoch event cache from the boot
                // replay this function already performed for the idempotency
                // index, so live scans never re-replay the whole multi-mob
                // ledger. Pre-actor Record-projection repair appends land
                // before that replay; anything appended after it is picked up
                // by the first cursor-tailing refresh.
                let remote_turn_event_seed =
                    super::remote_turn_reconciler::RemoteTurnEventSeed::from_boot_replay(
                        &durable_events,
                        handle.mob_id(),
                    );
                let reconciler_task =
                    super::remote_turn_reconciler::RemoteTurnIntentReconciler::run_owned(
                        handle.mob_id().clone(),
                        handle.non_owning(),
                        intent_reconciler_provisioner,
                        intent_reconciler_tickets,
                        recovered_remote_intent_runs,
                        remote_turn_event_seed,
                        // The loop's first-scan guard, taken here, before
                        // the loop is handed to its task, and only by a
                        // start that recovered remote turn rows: the mob
                        // is not closed idle before the first scan has
                        // read them. A create, and a resume whose stores
                        // held no such row, hold none.
                        start_recovered_remote_turns
                            .then(|| actor.work_guards.take("remote_turn_intent_reconciler")),
                        Arc::clone(&actor.idle_marks),
                    );
                actor.spawn_service("remote_turn_intent_reconciler_loop", async move {
                    #[cfg(test)]
                    let _startup_worker_guard = ActorOwnedStartupWorkerGuard::new(actor_runtime_id);
                    reconciler_task.await;
                });
            }
            // Resume notifications that run an orchestrator turn, planned by
            // the resume reconcile: the actor's lifecycle owner holds each one
            // from here (`realize_orchestrator_resume_notification_turn`).
            for plan in deferred_orchestrator_resume_notifications {
                let emitter = super::events::MobEventEmitter::new(
                    Arc::clone(&actor.events),
                    actor.definition.id.clone(),
                );
                actor
                    .lifecycle_tasks
                    .spawn(realize_orchestrator_resume_notification_turn(
                        plan,
                        Arc::clone(&actor.session_service),
                        Arc::clone(&actor.provisioner),
                        emitter,
                    ));
            }
            let actor_task_end = ActorTaskEndGuard {
                observations: Some(Arc::clone(&handle.lifecycle_observations)),
                ownership: task_end_ownership,
                admission_closed_tx: task_end_admission_closed_tx,
            };
            tokio::spawn(async move {
                runtime_actor_future(actor, command_rx).await;
                // The actor future returned: the actor, and every store
                // handle it owned, has dropped.
                actor_task_end.returned();
            });

            let handle = handle.with_root_owner();
            // A Stop or Complete an earlier process durably began and never
            // finished is finished by the recovery driver above. The mob is
            // handed back once the driver's first attempt is answered, so its
            // phase is the one that intent leaves: a host that reads the
            // phase right after the resume, and lifts a stopped mob, lifts it
            // as it does after a completed Stop. Answered in the background,
            // the Stop landed after that read, and the mob stayed Stopped
            // with every member's work refused. The wait is short and bounded
            // (RECOVERED_PHASE_INTENT_FIRST_ATTEMPT_WAIT): an attempt that is
            // refused, or still running when it ends (a Stop held on a member
            // or a placed completion), goes on in the background as before,
            // and a host that must see the phase it leaves waits for it.
            if let Some(first_attempt) = recovered_phase_intent_first_attempt {
                let _ =
                    tokio::time::timeout(RECOVERED_PHASE_INTENT_FIRST_ATTEMPT_WAIT, first_attempt)
                        .await;
            }
            Ok(handle)
        })
    }
}

/// How many members [`MobBuilder::resume`] restores at once unless the host
/// sets another bound ([`MobBuilder::with_resume_restore_concurrency`]).
#[cfg(feature = "runtime-adapter")]
const DEFAULT_RESUME_RESTORE_CONCURRENCY: usize = 16;

/// A member a cold resume restores, with the session MobMachine's recovered
/// state binds it to.
#[cfg(feature = "runtime-adapter")]
pub(super) struct ResumeRestoreCandidate {
    pub(super) entry: RosterEntry,
    pub(super) machine_session_id: crate::machines::mob_machine::SessionId,
    /// The member is restored entirely in its own turn, after every member
    /// before it: a fork of an in-mob source, whose restore follows its
    /// source's, or a member bound to the session an earlier member is bound
    /// to.
    pub(super) in_turn: bool,
    /// What the member's seat carries to the first build of its unborn
    /// session ([`super::SeatBuild`]), or the build a same-session
    /// successor's row carried to its incarnation's builds, set on its
    /// restore request before the customizer is asked. `None` for any other
    /// member whose session a build created.
    pub(super) seat_build: Option<Arc<super::SeatBuild>>,
    /// The role the member's session was last built under, when the
    /// member's incarnation took another one on it (a same-session
    /// successor's declared role migration): its build declares it, unless
    /// the host's customizer declared one itself.
    pub(super) resume_from_role: Option<ProfileName>,
    /// Whether the member's last seat row is still the one its adoption
    /// into store custody found ([`Roster::seat_is_as_adopted`]): a build
    /// of such a member reads its seat's labels from the row an adoption
    /// from a roster spec wrote.
    pub(super) seat_as_adopted: bool,
}

/// The members a cold resume restores, in `entries`' order (every in-mob
/// fork source before its forks): each member of `boot_set` that MobMachine
/// binds to a session this controller hosts.
///
/// `boot_set` is exactly the set the start's `PlanBootMaterialization`
/// emitted (`MaterializeMember`, cause Boot): no shell predicate chooses a
/// member. The set is decided once, from the recovered machine state,
/// before any member is restored. No member's restore writes another
/// member's placement or session binding, so this is the check the restore
/// of each member made in its turn.
#[cfg(feature = "runtime-adapter")]
fn resume_restore_set(
    entries: &[RosterEntry],
    roster: &Roster,
    machine_state: &crate::machines::mob_machine::MobMachineState,
    mob_id: &MobId,
    boot_set: &BTreeSet<AgentIdentity>,
) -> Vec<ResumeRestoreCandidate> {
    let mut bound_sessions = BTreeSet::new();
    entries
        .iter()
        .filter_map(|entry| {
            if !boot_set.contains(&entry.agent_identity) {
                // Dormant: materialized by its first delivery, never here.
                return None;
            }
            let dsl_identity =
                crate::machines::mob_machine::AgentIdentity::from_domain(&entry.agent_identity);
            // §19.L5 placement gate (gotcha 12): HostMaterialized members
            // HAVE machine session bindings (from the materialize ack) and
            // are never in the local census; without this gate they would be
            // locally recreated from a snapshot that does not exist in this
            // realm. Placed members reconcile via the (re)bind HostStatus
            // sweep + ReleaseMember-at-stale-fence + host-autonomous revival.
            if machine_state.member_placement.contains_key(&dsl_identity) {
                return None;
            }
            let machine_session_id = machine_state.member_session_bindings.get(&dsl_identity)?;
            let shares_session = !bound_sessions.insert(machine_session_id.0.clone());
            Some(ResumeRestoreCandidate {
                entry: entry.clone(),
                machine_session_id: machine_session_id.clone(),
                in_turn: shares_session || member_restore_follows_in_mob_source(entry, mob_id),
                seat_build: roster.next_build(&entry.agent_identity),
                resume_from_role: roster.resume_from_role(&entry.agent_identity).cloned(),
                seat_as_adopted: roster.seat_is_as_adopted(&entry.agent_identity),
            })
        })
        .collect()
}

/// The `on_demand_verified` pass of one start: the read-only durable verdict
/// of every member the plan verified (`VerifyMember`), applied to the mob's
/// authority in roster order. A member whose durable session cannot be
/// resumed is recorded Broken through the machine, with the diagnostic its
/// cold wake would record; every other member stays Dormant. Nothing is
/// provisioned or registered.
#[cfg(feature = "runtime-adapter")]
async fn verify_planned_dormant_members(
    boot_plan: &super::boot_plan::BootMaterializationPlan,
    entries: &[RosterEntry],
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    tool_handle: &MobHandle,
    ctx: &super::boot_plan::VerifiedPassContext<'_>,
    successor_index: &mut Option<PersistedMemberSessionIndex>,
) -> Result<(), MobError> {
    if boot_plan.verify.is_empty() {
        return Ok(());
    }
    let targets = entries
        .iter()
        .filter(|entry| boot_plan.verify.contains(&entry.agent_identity))
        .filter_map(|entry| {
            let identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
            let session = authority.state().member_session_bindings.get(&identity)?;
            Some(
                SessionId::parse(&session.0)
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "the verified boot pass found an invalid session binding '{}' for '{}': {error}",
                            session.0, entry.agent_identity
                        ))
                    })
                    .map(|session_id| super::boot_plan::VerifiedMemberTarget {
                        entry: entry.clone(),
                        session_id,
                    }),
            )
        })
        .collect::<Result<Vec<_>, MobError>>()?;
    let verdicts = super::boot_plan::verify_dormant_members(ctx, targets, successor_index).await?;
    for (target, verdict) in &verdicts {
        if let Some(diagnostic) =
            super::boot_plan::apply_verified_member_verdict(authority, target, verdict)?
        {
            record_member_restore_failure(tool_handle, &target.entry, diagnostic).await;
        }
    }
    Ok(())
}

/// What every member's restore reads and nothing in the restore writes.
#[cfg(feature = "runtime-adapter")]
pub(super) struct ResumeMemberRestoreContext<'a> {
    pub(super) definition: &'a Arc<MobDefinition>,
    pub(super) session_service: &'a Arc<dyn MobSessionService>,
    pub(super) provisioner: &'a MultiBackendProvisioner,
    /// A cold resume's guard over the listeners of the members it restores
    /// ([`RestoredMemberListeners`]): each restore hands it the member's
    /// comms runtime as soon as its provision returns. `None` on a wake,
    /// whose own steps release the member's listeners.
    pub(super) restored_listeners: Option<&'a RestoredMemberListeners>,
    /// The sessions with a live actor when the resume began.
    pub(super) active_ids: &'a HashSet<SessionId>,
    pub(super) recorded_continuity: &'a RecordedContinuity,
    pub(super) spawn_member_customizer: &'a Option<Arc<dyn super::SpawnMemberCustomizer>>,
    pub(super) tool_bundles: &'a BTreeMap<String, Arc<dyn AgentToolDispatcher>>,
    pub(super) tool_handle: &'a MobHandle,
    pub(super) default_external_tools_provider: &'a Option<crate::ExternalToolsProvider>,
    pub(super) realm_profile_store: Option<&'a Arc<dyn crate::store::RealmProfileStore>>,
    pub(super) default_llm_client: Option<&'a Arc<dyn LlmClient>>,
    pub(super) tool_consequence_policy_registry:
        Option<&'a Arc<meerkat_core::ToolConsequencePolicyRegistry>>,
    /// The host's build preparation, asked once per member restore before
    /// its provision (every boot-set restore and every wake).
    pub(super) member_build_preparer: Option<&'a Arc<dyn super::MemberBuildPreparer>>,
    /// How long one call of the host's build preparer is awaited: the mob's
    /// wake bound ([`super::MobBuilder::with_member_wake_timeout`]). A call
    /// the host has not answered by then is dropped, and the member's
    /// restore ends retryable with nothing built
    /// ([`RetryableRestoreCause::RestoreUnavailable`]).
    pub(super) host_build_preparation_bound: std::time::Duration,
    /// The read-only view the host's build preparer receives: the mob's own
    /// handle as its launch minted it (the owner's authority), on a boot
    /// restore and on a wake alike. Never `tool_handle` on a wake, whose
    /// authority is the member tools' agent lane: the preparer is the host's
    /// callback, and a read handle issues no actor command.
    pub(super) host_read_handle: &'a super::MobReadHandle,
    /// Whether a member view the store cannot serve now ends the restore
    /// with its typed error ([`restore_error_is_retryable`]): a wake, which
    /// then ends retryable. A start's restore pass fails only that member
    /// with the read failure as its diagnostic (the boot rule).
    pub(super) unreadable_view_is_retryable: bool,
    /// The bodies of the mob's Active operator-instruction records: a member
    /// whose restore mints its session carries its snapshot in it. A wake
    /// hands the shared records' bodies and where the woken member's own
    /// are (`operator_instruction_member_rows`); a start hands what its
    /// journal holds in memory and where each member's own body is in
    /// `operator_instruction_journal`.
    pub(super) operator_instruction_bodies:
        &'a super::operator_instruction_delivery::OperatorInstructionBodies,
    /// The mob's events of the epoch a start replays, in cursor order: a
    /// member-targeted record's body is read from its row there. None for a
    /// wake.
    pub(super) operator_instruction_journal: Option<&'a [crate::event::MobEvent]>,
    /// A wake's own member-targeted records: the mob's journal and the rows
    /// that hold their bodies (slot key, digest, cursor). They are read only
    /// when the restore mints the member's session, off the mob's actor, so
    /// a wake that continues a session reads no journal row for them.
    pub(super) operator_instruction_member_rows: Option<(
        &'a dyn crate::store::MobEventStore,
        &'a [(String, String, u64)],
    )>,
}

/// Everything a member's restore writes, applied in the member's turn.
#[cfg(feature = "runtime-adapter")]
pub(super) struct MemberRestoreCommit<'a> {
    pub(super) authority: &'a mut crate::machines::mob_machine::MobMachineAuthority,
    pub(super) roster: RestoreRoster<'a>,
    pub(super) per_spawn_external_tools_seed: RestoreOverlays<'a>,
    /// The per-spawn overlay each member was restored with in this pass,
    /// keyed by member: what a fork of that member is restored with.
    pub(super) restored_overlays:
        &'a mut BTreeMap<AgentIdentity, Option<Arc<dyn AgentToolDispatcher>>>,
    pub(super) tool_handle: &'a MobHandle,
    pub(super) composition_binding: &'a super::composition::MobCompositionBinding,
}

/// The roster a member restore's turn writes.
///
/// A turn awaits between its writes (the routed runtime binding request
/// above all, which waits until the runtime takes it), so the form says
/// whether anyone else can read the roster meanwhile.
#[cfg(feature = "runtime-adapter")]
pub(super) enum RestoreRoster<'a> {
    /// A boot's own roster: no reader holds it yet, and the turn writes it
    /// directly.
    Building(&'a mut Roster),
    /// The actor's published roster, which the mob's handles read: every
    /// write takes its guard for that write alone, so no guard of it stands
    /// across an await of the turn.
    Published(&'a RwLock<RosterAuthority>),
}

#[cfg(feature = "runtime-adapter")]
impl RestoreRoster<'_> {
    /// A boot's own roster, for the read only a boot's in-turn restore
    /// makes; `None` for the published roster.
    fn building(&self) -> Option<&Roster> {
        match self {
            Self::Building(roster) => Some(roster),
            Self::Published(_) => None,
        }
    }

    /// Record the overrides `identity` is restored with on its entry.
    async fn set_effective_overrides(
        &mut self,
        identity: &AgentIdentity,
        profile_override: Option<crate::profile::Profile>,
        model_override: Option<String>,
    ) {
        let set = |roster: &mut Roster| {
            if let Some(entry) = roster.get_by_identity_mut(identity) {
                entry.effective_profile_override = profile_override;
                entry.effective_model_override = model_override;
            }
        };
        match self {
            Self::Building(roster) => set(roster),
            Self::Published(roster) => set(roster.write().await.restore_projection_mut()),
        }
    }

    /// Apply a journaled row as a replay does.
    async fn apply(&mut self, event: &crate::event::MobEvent) {
        match self {
            Self::Building(roster) => roster.apply(event),
            Self::Published(roster) => roster.write().await.apply_event(event),
        }
    }

    /// Apply the row that repoints a member to its successor session, to
    /// this roster and to the one `handle_roster` publishes: once where the
    /// two are one lock, as they are for the actor's published roster.
    async fn apply_recovered_binding(
        &mut self,
        handle_roster: &RwLock<RosterAuthority>,
        event: &crate::event::MobEvent,
    ) {
        match self {
            Self::Building(roster) => {
                roster.apply(event);
                handle_roster.write().await.apply_event(event);
            }
            Self::Published(roster) => {
                roster.write().await.apply_event(event);
                if !std::ptr::eq(*roster, handle_roster) {
                    handle_roster.write().await.apply_event(event);
                }
            }
        }
    }

    /// Record the session `identity` was restored on.
    async fn set_bridge_session_id(&mut self, identity: &AgentIdentity, session_id: SessionId) {
        let _ = match self {
            Self::Building(roster) => roster.set_bridge_session_id(identity, session_id),
            Self::Published(roster) => roster
                .write()
                .await
                .restore_projection_mut()
                .set_bridge_session_id(identity, session_id),
        };
    }
}

/// The retained per-spawn overlays a member restore's turn writes, in the
/// two forms of [`RestoreRoster`].
#[cfg(feature = "runtime-adapter")]
pub(super) enum RestoreOverlays<'a> {
    /// A boot's own seed: no reader holds it yet.
    Building(&'a mut super::fork_build::RetainedOverlays),
    /// The actor's retained overlays, which the mob's handles read: the
    /// write takes its guard for that write alone.
    Published(&'a RwLock<super::fork_build::RetainedOverlays>),
}

#[cfg(feature = "runtime-adapter")]
impl RestoreOverlays<'_> {
    /// Record the overlay `identity` is restored with, where it came from,
    /// and whether the member is restored under a tool dispatch admission.
    async fn retain_seating(
        &mut self,
        identity: &AgentIdentity,
        overlay: Option<Arc<dyn AgentToolDispatcher>>,
        origin: super::fork_build::RetainedOverlayOrigin,
        dispatch_admission: bool,
    ) {
        let retain = |overlays: &mut super::fork_build::RetainedOverlays| {
            overlays.retain(identity, overlay, origin);
            overlays.retain_dispatch_admission(identity, dispatch_admission);
        };
        match self {
            Self::Building(overlays) => retain(overlays),
            Self::Published(overlays) => retain(&mut *overlays.write().await),
        }
    }
}

/// The successor search for members whose bound session is absent, run in
/// those members' turns.
#[cfg(feature = "runtime-adapter")]
pub(super) struct MemberSuccessorSearch<'a> {
    pub(super) listed_sessions: &'a [meerkat_core::service::SessionSummary],
    pub(super) member_bound_sessions: &'a HashSet<SessionId>,
    /// Successor search scans the realm at most once for all members.
    pub(super) index: &'a mut Option<PersistedMemberSessionIndex>,
    /// Members repointed to a successor whose endpoint was not recovered.
    pub(super) recovered_without_endpoint: &'a mut HashSet<AgentIdentity>,
}

/// A member's restore request, settled before its session is resumed.
#[cfg(feature = "runtime-adapter")]
pub(super) struct SeatedMemberRestore {
    pub(super) restore_spec: super::handle::SpawnMemberSpec,
    pub(super) restore_resume_from_role: Option<ProfileName>,
    /// The per-spawn overlay the member is restored with.
    pub(super) restore_overlay: Option<Arc<dyn AgentToolDispatcher>>,
    /// The host's refusal to compose the seat of a store-owned identity's
    /// member for this build
    /// ([`super::MemberBuildPreparer::prepare_store_owned_seat`]): the
    /// member's provision ends with it, as with a refused build
    /// preparation, before anything is built.
    pub(super) seat_refusal: Option<super::MemberBuildPreparationRefusal>,
    /// Why the row of a store-owned identity could not be read for this
    /// build: the member's provision ends retryable with it, as a store
    /// that cannot serve the member now, before its host is asked and
    /// before anything is built.
    pub(super) row_unavailable: Option<String>,
    /// The host did not answer the composition of a store-owned identity's
    /// seat within the mob's wake bound: the call was dropped with the
    /// request left as it was, and the member's provision ends retryable
    /// with this reason, before its host is asked to prepare the build and
    /// before anything is built.
    pub(super) host_unanswered: Option<String>,
}

/// What a member's restore writes once its request is settled, whatever
/// happens to its session after: the overlay it is restored with and its
/// roster entry's effective overrides.
#[cfg(feature = "runtime-adapter")]
pub(super) struct MemberRestoreSeating {
    overlay: Option<Arc<dyn AgentToolDispatcher>>,
    overlay_origin: super::fork_build::RetainedOverlayOrigin,
    /// Whether the member is restored under a tool dispatch admission.
    dispatch_admission: bool,
    profile_override: Option<crate::profile::Profile>,
    model_override: Option<String>,
}

/// How far a member's restore got before its turn, and what its turn writes.
#[cfg(feature = "runtime-adapter")]
pub(super) enum MemberRestorePlan {
    /// The member's live actor serves its bound session: nothing is
    /// restored and nothing is written.
    Kept,
    /// The member's restore failed before its request was settled.
    Unseated(super::handle::RestoreFailureDiagnostic),
    Seated {
        seating: MemberRestoreSeating,
        outcome: SeatedMemberRestoreOutcome,
    },
}

#[cfg(feature = "runtime-adapter")]
pub(super) enum SeatedMemberRestoreOutcome {
    /// The member's bound session refused its resume without being absent.
    Refused(super::handle::RestoreFailureDiagnostic),
    /// The member's bound session is absent: its turn searches for a
    /// successor.
    SuccessorNeeded {
        bridge_session_id: SessionId,
        seated: Box<SeatedMemberRestore>,
    },
    /// MobMachine authorized the member's profile.
    Provision(Box<MemberRestoreProvision>),
}

/// A member's restore after MobMachine authorized its profile: the profile,
/// which the member's turn authorizes on the mob's authority, and how the
/// provision went.
#[cfg(feature = "runtime-adapter")]
pub(super) struct MemberRestoreProvision {
    pub(super) profile: crate::profile::Profile,
    pub(super) profile_context: &'static str,
    pub(super) outcome: MemberRestoreProvisionOutcome,
}

#[cfg(feature = "runtime-adapter")]
pub(super) enum MemberRestoreProvisionOutcome {
    /// The member's restore failed after its profile was authorized.
    Failed(super::handle::RestoreFailureDiagnostic),
    /// The member's restore is to be retried later (`cause`): nothing was
    /// provisioned, and the member is left dormant.
    Retryable {
        reason: String,
        cause: RetryableRestoreCause,
    },
    /// The member's durable session was resumed.
    Durable {
        bridge_session_id: SessionId,
        receipt: super::handle::MemberSpawnReceipt,
        created_bridge_session_id: SessionId,
    },
    /// Another materialization of the member made its session live while
    /// this provision built it (the build answered the session identity
    /// already active, and the session is live): nothing was provisioned,
    /// and the member is kept on the registration that live session holds,
    /// as a warm revival keeps it. Defensive: unreachable while each member
    /// has one open wake attempt and its effect lane holds a new restore
    /// behind the member's earlier wake, reload and retirement steps; kept
    /// so that a session live on its own registration is adopted, not
    /// rebuilt, should that change.
    AlreadyLive { bridge_session_id: SessionId },
    /// The member's session was created fresh: a nonpersistent service
    /// recreated it, or (`seat_session`) the member's first materialization
    /// created the session its seat named.
    Fresh {
        admitted_bridge_session_id: SessionId,
        receipt: super::handle::MemberSpawnReceipt,
        created_bridge_session_id: SessionId,
        seat_session: bool,
    },
}

/// Why a member's restore ended retryable, with nothing provisioned.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetryableRestoreCause {
    /// The host asked to retry the member's build preparation later
    /// ([`super::MemberBuildPreparationRefusal::Retryable`]).
    BuildPreparation,
    /// A seat's first create met a session store, runtime authority, hosting
    /// claim or provider credential that is unavailable for now
    /// ([`seat_create_failure_is_retryable`]): the member stays Dormant
    /// with its session unborn, and a later delivery wakes it again.
    SeatCreateUnavailable,
    /// The restore met work still in flight on the member's session, or a
    /// store that could not serve it now ([`restore_error_is_retryable`];
    /// the identity store that could not serve a store-owned member's row
    /// for this build, or holds a row of it this build cannot read):
    /// the member stays Dormant with its boot obligation owed, and its retry
    /// joins the work still in flight.
    RestoreUnavailable,
}

#[cfg(feature = "runtime-adapter")]
impl RetryableRestoreCause {
    /// The cause as MobMachine's retryable wake feedback names it.
    pub(super) fn wake_kind(self) -> mob_dsl::MemberWakeRetryableKind {
        match self {
            Self::BuildPreparation => mob_dsl::MemberWakeRetryableKind::BuildPreparationRefused,
            Self::SeatCreateUnavailable | Self::RestoreUnavailable => {
                mob_dsl::MemberWakeRetryableKind::ResumeGateUnavailable
            }
        }
    }

    /// The typed refusal a caller waiting on the wake gets.
    pub(super) fn wake_refusal(self) -> crate::MemberWakeRefusal {
        match self {
            Self::BuildPreparation => crate::MemberWakeRefusal::BuildPreparationRetry,
            Self::SeatCreateUnavailable | Self::RestoreUnavailable => {
                crate::MemberWakeRefusal::ResumeGateUnavailable
            }
        }
    }
}

/// Whether a member's restore failed for a cause that clears on its own,
/// with its authority kept: a lifecycle operation on the member's session
/// (the takeover of its exact attachment) still in flight past the caller's
/// budget or not yet admitted, whose retry joins it, or a session service
/// that cannot serve the member now ([`session_error_is_retryable`]). Such a
/// restore never breaks the member: it ends retryable, and the member stays
/// Dormant with its boot obligation owed. Any other cause breaks only that
/// member, with its typed reason.
pub(super) fn restore_error_is_retryable(error: &MobError) -> bool {
    match error {
        MobError::LifecycleOperationPending { .. }
        | MobError::LifecycleOperationAdmissionPending { .. } => true,
        MobError::SharedLifecycleFailure(inner) => restore_error_is_retryable(inner),
        MobError::SessionError(error) => session_error_is_retryable(error),
        _ => false,
    }
}

/// Whether a session service failure clears on its own: the store could not
/// serve the request now
/// ([`super::actor::SessionStoreFailureClass::Unavailable`]), the session was
/// busy, its runtime authority was unavailable, another runtime owner holds
/// its hosting claim (or the claim cannot be taken now), its external write
/// authority could not be checked without waiting, or the session's build
/// could not get its provider credential now: the facade's typed
/// provider-auth failure names a kind that clears on its own
/// ([`meerkat_core::AuthErrorKind::clears_on_its_own`]: the credential's
/// source or the credential store cannot answer now, or a lookup of the
/// credential is in flight). A malformed or
/// refusing persisted state, a store that refuses the session until its realm
/// is reopened (it answers the same until then), a durable tail held for or
/// refused by its
/// recovery (a hold is reported with the member Broken, so its host sees it),
/// quarantined or diverged durable evidence (which needs its sanctioned
/// repair), an agent fault, a provider-auth failure of any other kind and
/// every other typed cause are terminal. The settlement diagnostics a failure
/// carries never change its class.
pub(super) fn session_error_is_retryable(error: &meerkat_core::service::SessionError) -> bool {
    use meerkat_core::service::SessionError;

    match error {
        SessionError::WithSettlementFailures { error, .. } => session_error_is_retryable(error),
        SessionError::Store(source) => {
            super::actor::session_store_failure_class(source.as_ref())
                == super::actor::SessionStoreFailureClass::Unavailable
        }
        SessionError::RuntimeUnavailable { .. }
        | SessionError::Busy { .. }
        | SessionError::ServedElsewhere { .. }
        | SessionError::HostingUnavailable { .. }
        | SessionError::ExternalWriteFenceBackoff { .. } => true,
        SessionError::FailedWithData { .. } => error
            .provider_auth_failure_data()
            .is_some_and(|failure| failure.kind.clears_on_its_own()),
        SessionError::NotFound { .. }
        | SessionError::PersistenceDisabled
        | SessionError::CompactionDisabled
        | SessionError::NotRunning { .. }
        | SessionError::DurableTailHeldForRecovery { .. }
        | SessionError::DurableTailRecoveryRefused { .. }
        | SessionError::DurableEvidenceQuarantined { .. }
        | SessionError::WholeBlobAuditedEndpointDivergence { .. }
        | SessionError::Agent(_)
        | SessionError::CapabilityUnavailable(_)
        | SessionError::Unsupported(_)
        | SessionError::ExternalWriteFenceConflict { .. }
        | SessionError::ForkInstructionRefused(_) => false,
    }
}

/// Whether a seat's first create failed for a cause that clears on its own
/// ([`session_error_is_retryable`]): the store could not serve the write
/// now, the session was busy, its runtime authority was unavailable, another
/// runtime owner held its hosting claim, or the build could not get its
/// provider credential now. Any other cause (a build the host or the factory
/// refuses, a provider credential that needs an action, a malformed or
/// refusing persisted state, an internal fault) breaks the member.
#[cfg(feature = "runtime-adapter")]
fn seat_create_failure_is_retryable(error: &MobError) -> bool {
    matches!(error, MobError::SessionError(error) if session_error_is_retryable(error))
}

#[cfg(feature = "runtime-adapter")]
impl MemberRestoreProvision {
    fn failed(
        profile: crate::profile::Profile,
        profile_context: &'static str,
        diagnostic: super::handle::RestoreFailureDiagnostic,
    ) -> Self {
        Self {
            profile,
            profile_context,
            outcome: MemberRestoreProvisionOutcome::Failed(diagnostic),
        }
    }
}

/// A member's restore as the bounded stream hands it to the member's turn.
#[cfg(feature = "runtime-adapter")]
enum MemberRestoreStep {
    /// The member is restored in its own turn
    /// ([`ResumeRestoreCandidate::in_turn`]).
    InTurn,
    Planned(MemberRestorePlan),
    /// An earlier member's restore failed the resume before this one
    /// started, so it never started.
    NotStarted,
}

#[cfg(feature = "runtime-adapter")]
const RESUME_EXISTING_MEMBER_PROFILE_AUTHORITY: &str = "resume_existing_member_profile_authority";
#[cfg(feature = "runtime-adapter")]
const RESUME_RECREATE_MEMBER_PROFILE_AUTHORITY: &str = "resume_recreate_member_profile_authority";

/// The diagnostic of a member restore that failed for `reason`, naming the
/// member's session.
#[cfg(feature = "runtime-adapter")]
pub(super) fn member_restore_failure(
    bridge_session_id: &SessionId,
    reason: String,
) -> super::handle::RestoreFailureDiagnostic {
    super::handle::RestoreFailureDiagnostic {
        bridge_session_id: Some(bridge_session_id.clone()),
        reason,
        hold: None,
        cause_data: None,
        registration_refusal: None,
    }
}

#[cfg(feature = "runtime-adapter")]
async fn record_member_restore_failure(
    tool_handle: &MobHandle,
    entry: &RosterEntry,
    diagnostic: super::handle::RestoreFailureDiagnostic,
) {
    tool_handle
        .restore_diagnostics
        .write()
        .await
        .insert(entry.agent_identity.clone(), diagnostic);
}

/// Whether `entry` is a fork of a member of this mob. Its restore reads its
/// source's (the overlay rule follows the source's current build and the
/// overlay the source was restored with), so it runs in its own turn, after
/// its source's. Every other member's overlay rule is its own
/// ([`super::fork_build::fork_overlay_rule`]).
#[cfg(feature = "runtime-adapter")]
fn member_restore_follows_in_mob_source(entry: &RosterEntry, mob_id: &MobId) -> bool {
    entry
        .fork_source
        .as_ref()
        .and_then(|source| super::fork_build::fork_source_in_mob(source, mob_id))
        .is_some()
}

/// The seeded input that admits a durable member's restoration on
/// `authority`, after its session provision owner: its addressability,
/// refreshed from the current profile.
///
/// The member is already Waking under the attempt that authorized this
/// materialization: the start's `PlanBootMaterialization`, a `WakeMember`,
/// or the explicit resume's reservation. Only the attempt-fenced resolution
/// in the member's turn rebinds the placement tuple.
#[cfg(feature = "runtime-adapter")]
fn authorize_durable_member_restoration(
    authority: &mut crate::machines::mob_machine::MobMachineAuthority,
    entry: &RosterEntry,
    external_addressable: bool,
) -> Result<(), MobError> {
    apply_seeded_member_addressability(
        authority,
        &entry.agent_identity,
        &entry.agent_runtime_id,
        entry.fence_token,
        &entry.role,
        entry.runtime_mode,
        external_addressable,
        "resume_recovered_member_addressability",
    )
}

/// A seeded restore input applied again, in the member's turn, to the mob's
/// authority, after it admitted the member's provision on the member's own
/// fork. It reads only the member's own entries and the mob's lifecycle
/// phase, which no other member's restore writes, so it is admitted again;
/// should it ever be refused, the resume fails rather than keep a
/// provisioned member MobMachine does not hold.
#[cfg(feature = "runtime-adapter")]
fn member_restore_reapplied<T>(
    entry: &RosterEntry,
    result: Result<T, MobError>,
) -> Result<T, MobError> {
    result.map_err(|error| {
        MobError::Internal(format!(
            "MobMachine refused, in the restore turn of '{}', a restore input it admitted before the member's provision: {error}",
            entry.agent_identity
        ))
    })
}

/// The comms runtimes of the members a cold resume restored. Their sessions
/// were built with the accept of their comms listeners held
/// (`RuntimeRevivalIntent::ColdRestore`), because the resume restores their
/// trust rows afterwards, in its trust batch. Dropping this releases them
/// (`CommsRuntime::release_held_listeners`). The resume makes it before its
/// first restore and each restore hands it the member's comms runtime as
/// soon as its provision returns; the resume drops it once the trust batch
/// has run, and a resume that fails or is dropped before that drops it on
/// its way out, so a member whose restore handed its runtime over is not
/// left with listeners that are bound and never accept. (A member whose
/// provision is still in flight when the resume is dropped has not been
/// handed over.) A runtime with no held listener is left as it is.
///
/// The actor's rebuilds use the same guard where the step that restores a
/// rebuilt member's trust rows is not the one that built its session: an
/// explicit Resume holds one for its attempt, a registration reload one for
/// its revival, and a spawn's activation one for the session its spawn
/// built. Each releases it by name ([`Self::release`]) once the rows are in,
/// and drops it on every other way out.
///
/// The guard does not keep a runtime alive. A session's comms runtime ends
/// its listeners when the session drops it, and a later session of the same
/// member binds the same address: a guard that held the runtime itself
/// would keep a dead session's listener bound until the guard went. It holds
/// a weak reference, and a runtime that is gone by the release has nothing
/// left to release.
#[cfg(feature = "runtime-adapter")]
#[derive(Default)]
pub(super) struct RestoredMemberListeners(
    std::sync::Mutex<Vec<std::sync::Weak<dyn meerkat_core::agent::CommsRuntime>>>,
);

#[cfg(feature = "runtime-adapter")]
impl RestoredMemberListeners {
    /// Take the comms runtime of the member a restore just provisioned.
    pub(super) async fn take(&self, provisioner: &dyn MobProvisioner, member_ref: &MemberRef) {
        if let Some(comms) = provisioner.comms_runtime(member_ref).await {
            self.hold(comms);
        }
    }

    /// Remember `comms` until this guard is released or dropped.
    pub(super) fn hold(&self, comms: Arc<dyn meerkat_core::agent::CommsRuntime>) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Arc::downgrade(&comms));
    }

    /// Release the listeners of every runtime taken so far that still
    /// lives. The guard remembers none of them afterwards and can take
    /// others.
    pub(super) fn release(&self) {
        let runtimes = std::mem::take(
            &mut *self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for comms in runtimes.iter().filter_map(std::sync::Weak::upgrade) {
            comms.release_held_listeners();
        }
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for RestoredMemberListeners {
    fn drop(&mut self) {
        self.release();
    }
}

/// Restore `restore_set` (see [`resume_restore_set`]) in a cold resume.
///
/// Each member's restore runs alongside other members': its reads and its
/// provision, the store round trips that made a serial restore grow with the
/// fleet and the store's latency. Those steps write nothing another member's
/// restore reads: the member's MobMachine inputs are applied to its own fork
/// of the recovered authority. Everything a restore writes (the mob's
/// authority, roster and restore diagnostics, the overlay maps, the member's
/// runtime binding, a repointed binding's journal event) is applied in the
/// member's turn, in `restore_set`'s order, with the inputs the member's own
/// fork admitted. Each of those inputs reads only the member's own entries
/// and the mob's lifecycle phase, and writes only the member's own entries
/// and the topology epoch, which none of them reads, so the mob's authority,
/// roster and diagnostics end exactly as a restore of one member at a time
/// leaves them.
///
/// A member counts against `concurrency` from the start of its restore until
/// its turn returns: it takes a permit before it restores, and the permit is
/// dropped when its turn returns. So at most `concurrency` members are
/// between the start of their restore and the end of their turn, and at
/// concurrency 1 each member is restored and applied before the next one's
/// restore starts. The stream first polls the restores in roster order and
/// the semaphore hands its permits out in the order they were asked for, so
/// the next member to apply always holds a permit or is the first in line
/// for one.
///
/// Some members restore entirely in their turns: a fork of an in-mob source
/// (its restore follows its source's), a member bound to the session an
/// earlier member is bound to, and, from its successor search on, a member
/// whose bound session is absent (the search repoints its binding in the
/// journal before its provision).
///
/// The first error in `restore_set`'s order is returned, after every member
/// before it was applied, as a restore of one member at a time returns it.
/// Once any restore or turn has failed the resume, no further member's
/// restore starts. The restores already running finish (a provision is not
/// cancelled half way); then every member restored but not applied (at most
/// `concurrency - 1`) has its provision released, one after another
/// ([`release_unapplied_member_restore`]), so no live session is left that
/// no authority holds; and only then is the error returned. Detaching a
/// resumed session waits at its turn boundary, so a turn that session is
/// already running holds the error until the turn ends.
///
/// A resume dropped before it returns (no production caller cancels one)
/// drops the restores in flight at their await points, as the serial restore
/// dropped its one: at most `concurrency` members, provisioned or part way
/// through their provision, without a release.
#[cfg(feature = "runtime-adapter")]
async fn restore_resumed_members(
    ctx: &ResumeMemberRestoreContext<'_>,
    restore_set: Vec<ResumeRestoreCandidate>,
    concurrency: usize,
    commit: &mut MemberRestoreCommit<'_>,
    successors: &mut MemberSuccessorSearch<'_>,
) -> Result<(), MobError> {
    use futures::StreamExt as _;
    use std::sync::atomic::{AtomicBool, Ordering};

    // Every independent member's restore forks the authority as recovered:
    // what it reads there no other member's restore writes. Its overlay is
    // its own, so it reads no other member's restored overlay.
    //
    // A fork, here or in a member's turn, does not check the state against
    // the MobMachine invariants. The restore of one member at a time rebuilt
    // each member's provision authority with `recover_from_state`, which
    // does: on a recovered state that broke an invariant, it left a durable
    // member unrestored with a restore failure and failed the resume on a
    // recreated member. Each member is now restored on such a state as on
    // any other.
    let recovered = commit.authority.fork();
    let no_restored_overlays: BTreeMap<AgentIdentity, Option<Arc<dyn AgentToolDispatcher>>> =
        BTreeMap::new();
    let admission_open = AtomicBool::new(true);
    let permits = Arc::new(tokio::sync::Semaphore::new(concurrency.max(1)));
    #[cfg(test)]
    let probe = restore_pass_probe::probe_for(&ctx.definition.id);
    #[cfg(test)]
    let probe = probe.as_ref();
    let (base, no_restored_overlays, admission) =
        (&recovered, &no_restored_overlays, &admission_open);
    // The stream owns its candidates: a restore future that borrowed its
    // stream item would leave the resume future Send for one lifetime only.
    let restores = futures::stream::iter(restore_set)
        .map(move |candidate| {
            let permits = Arc::clone(&permits);
            async move {
                #[cfg(test)]
                if let Some(probe) = probe {
                    probe.record(restore_pass_probe::RestorePassEvent::PermitRequested(
                        candidate.entry.agent_identity.clone(),
                    ));
                }
                let Ok(permit) = permits.acquire_owned().await else {
                    return (
                        candidate,
                        Err(MobError::Internal(
                            "the resume's member restore permits were closed".to_string(),
                        )),
                        None,
                    );
                };
                // A restore starts only while no restore or turn has failed
                // the resume. One that does not start comes after the failed
                // one in roster order, whose error the resume returns first.
                if !admission.load(Ordering::Acquire) {
                    return (candidate, Ok(MemberRestoreStep::NotStarted), Some(permit));
                }
                #[cfg(test)]
                if let Some(probe) = probe {
                    probe.record(restore_pass_probe::RestorePassEvent::RestoreStarted(
                        candidate.entry.agent_identity.clone(),
                    ));
                }
                let step = if candidate.in_turn {
                    Ok(MemberRestoreStep::InTurn)
                } else {
                    restore_resumed_member(
                        ctx,
                        &candidate,
                        base,
                        super::fork_build::ForkOverlayRule::Own,
                        no_restored_overlays,
                        None,
                    )
                    .await
                    .map(MemberRestoreStep::Planned)
                };
                if step.is_err() {
                    admission.store(false, Ordering::Release);
                }
                #[cfg(test)]
                if let Some(probe) = probe {
                    probe.record(restore_pass_probe::RestorePassEvent::RestoreFinished(
                        candidate.entry.agent_identity.clone(),
                    ));
                }
                (candidate, step, Some(permit))
            }
        })
        .buffered(concurrency.max(1));
    let mut restores = std::pin::pin!(restores);
    let mut ready = VecDeque::new();
    let mut exhausted = false;
    loop {
        let (candidate, step, permit) = match ready.pop_front() {
            Some(next) => next,
            None if exhausted => break,
            None => match restores.next().await {
                Some(next) => next,
                None => break,
            },
        };
        let applied = match step {
            Ok(step) => {
                let turn = Box::pin(apply_member_restore_turn(
                    ctx, commit, successors, &candidate, step,
                ));
                keep_member_restores_moving(turn, &mut restores, &mut ready, &mut exhausted).await
            }
            Err(error) => Err(error),
        };
        // The member's turn has returned: its permit lets the next member's
        // restore start.
        drop(permit);
        if let Err(error) = applied {
            admission.store(false, Ordering::Release);
            // Nothing after the failed member is applied. Collect every
            // restore that finished or is still running (each drops its
            // permit at once, so a restore waiting for one ends without
            // starting), and only then release the provisions, with nothing
            // left in flight.
            let mut unapplied = Vec::new();
            for (candidate, step, permit) in ready.drain(..) {
                drop(permit);
                unapplied.push((candidate, step));
            }
            while let Some((candidate, step, permit)) = restores.next().await {
                drop(permit);
                unapplied.push((candidate, step));
            }
            for (candidate, step) in unapplied {
                release_unapplied_member_restore(ctx.provisioner, &candidate, step).await;
            }
            return Err(error);
        }
    }
    Ok(())
}

/// Release the provision of a member the resume restored but does not apply,
/// because a member before it failed the resume: the restore of one member at
/// a time never started it. Its resumed session is detached and returned to
/// durable idle with its durable session kept, and a session a nonpersistent
/// service created for it is retired, as a failed spawn's provision is rolled
/// back. A release that fails is logged: the next resume retires that
/// session's attachment before it restores the member.
#[cfg(feature = "runtime-adapter")]
async fn release_unapplied_member_restore(
    provisioner: &MultiBackendProvisioner,
    candidate: &ResumeRestoreCandidate,
    step: Result<MemberRestoreStep, MobError>,
) {
    let Ok(MemberRestoreStep::Planned(MemberRestorePlan::Seated {
        outcome: SeatedMemberRestoreOutcome::Provision(provision),
        ..
    })) = step
    else {
        return;
    };
    let receipt = match &provision.outcome {
        MemberRestoreProvisionOutcome::Durable { receipt, .. }
        | MemberRestoreProvisionOutcome::Fresh { receipt, .. } => receipt,
        // Nothing was provisioned.
        MemberRestoreProvisionOutcome::Failed(_)
        | MemberRestoreProvisionOutcome::Retryable { .. }
        | MemberRestoreProvisionOutcome::AlreadyLive { .. } => return,
    };
    let released = match receipt.session_origin {
        super::provisioner::ProvisionSessionOrigin::Fresh => {
            super::provisioner::MobProvisioner::retire_member(provisioner, &receipt.member_ref)
                .await
                .map(|_| ())
        }
        super::provisioner::ProvisionSessionOrigin::ResumedDurable
        | super::provisioner::ProvisionSessionOrigin::RevivedRetired => {
            match receipt.rollback_authority.as_ref() {
                Some(rollback_authority) => {
                    super::provisioner::MobProvisioner::restore_resumed_member(
                        provisioner,
                        &receipt.member_ref,
                        &receipt.operation_id,
                        receipt.session_origin,
                        rollback_authority,
                        // The member stays seated.
                        super::provisioner::RollbackOrigin::RevivalOrRebuild,
                    )
                    .await
                }
                None => Err(MobError::Internal(format!(
                    "the restored provision of '{}' carries no rollback authority",
                    candidate.entry.agent_identity
                ))),
            }
        }
    };
    if let Err(error) = released {
        tracing::warn!(
            member = %candidate.entry.agent_identity,
            %error,
            "a failed resume could not release the provision of a member it restored but did \
             not apply; the next resume retires its session's attachment"
        );
    }
}

/// Await `turn` while the member restores in flight go on: whatever they
/// finish is queued in `ready`, in order. A restore waits for a turn only
/// for its permit, and a turn never waits for a restore that is not being
/// polled.
#[cfg(feature = "runtime-adapter")]
async fn keep_member_restores_moving<T, W, S>(
    mut turn: W,
    restores: &mut S,
    ready: &mut VecDeque<S::Item>,
    exhausted: &mut bool,
) -> T
where
    W: std::future::Future<Output = T> + Unpin,
    S: futures::Stream + Unpin,
{
    use futures::StreamExt as _;

    std::future::poll_fn(move |cx| {
        if let std::task::Poll::Ready(output) = std::pin::Pin::new(&mut turn).poll(cx) {
            return std::task::Poll::Ready(output);
        }
        while !*exhausted {
            match restores.poll_next_unpin(cx) {
                std::task::Poll::Ready(Some(item)) => ready.push_back(item),
                std::task::Poll::Ready(None) => *exhausted = true,
                std::task::Poll::Pending => break,
            }
        }
        std::task::Poll::Pending
    })
    .await
}

/// What a test sees of the parallel restore pass of a mob's resume, and the
/// turns it holds or fails there. Compiled only for this crate's tests.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(super) mod restore_pass_probe {
    use super::*;

    /// One step of the restore pass, in the order the pass took them.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum RestorePassEvent {
        /// The member's restore asked for its permit.
        PermitRequested(AgentIdentity),
        /// The member's restore started: it holds its permit and no restore
        /// has failed the resume.
        RestoreStarted(AgentIdentity),
        /// The member's restore finished (up to and including its
        /// provision).
        RestoreFinished(AgentIdentity),
        /// The member's turn started.
        TurnStarted(AgentIdentity),
        /// The member's turn returned.
        TurnFinished(AgentIdentity),
    }

    pub(crate) struct RestorePassProbe {
        events: tokio::sync::watch::Sender<Vec<RestorePassEvent>>,
        held_turns: std::sync::Mutex<BTreeMap<AgentIdentity, Arc<tokio::sync::Semaphore>>>,
        failing_turns: std::sync::Mutex<BTreeSet<AgentIdentity>>,
    }

    /// The probes, keyed by mob: tests in one process watch their own mobs.
    static PROBES: std::sync::Mutex<BTreeMap<MobId, Arc<RestorePassProbe>>> =
        std::sync::Mutex::new(BTreeMap::new());

    /// Watch the restore passes of `mob_id`'s resumes from now on.
    pub(crate) fn install(mob_id: &MobId) -> Arc<RestorePassProbe> {
        let probe = Arc::new(RestorePassProbe {
            events: tokio::sync::watch::Sender::new(Vec::new()),
            held_turns: std::sync::Mutex::new(BTreeMap::new()),
            failing_turns: std::sync::Mutex::new(BTreeSet::new()),
        });
        PROBES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(mob_id.clone(), Arc::clone(&probe));
        probe
    }

    pub(super) fn probe_for(mob_id: &MobId) -> Option<Arc<RestorePassProbe>> {
        PROBES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(mob_id)
            .cloned()
    }

    impl RestorePassProbe {
        pub(super) fn record(&self, event: RestorePassEvent) {
            self.events.send_modify(|events| events.push(event));
        }

        /// Every event so far.
        pub(crate) fn events(&self) -> Vec<RestorePassEvent> {
            self.events.borrow().clone()
        }

        /// Forget the events so far (between two resumes of one mob).
        pub(crate) fn clear(&self) {
            self.events.send_replace(Vec::new());
        }

        /// Wait until the events so far satisfy `until`.
        pub(crate) async fn wait_for(&self, mut until: impl FnMut(&[RestorePassEvent]) -> bool) {
            let mut events = self.events.subscribe();
            let _ = events.wait_for(|events| until(events)).await;
        }

        /// Hold `identity`'s next turn at its start until
        /// [`Self::release_turn`].
        pub(crate) fn hold_turn(&self, identity: &AgentIdentity) {
            self.held_turns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(identity.clone(), Arc::new(tokio::sync::Semaphore::new(0)));
        }

        pub(crate) fn release_turn(&self, identity: &AgentIdentity) {
            if let Some(hold) = self
                .held_turns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(identity)
            {
                hold.add_permits(1);
            }
        }

        /// Fail `identity`'s turns with an injected error that fails the
        /// resume, until [`Self::stop_failing_turns`].
        pub(crate) fn fail_turn(&self, identity: &AgentIdentity) {
            self.failing_turns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(identity.clone());
        }

        pub(crate) fn stop_failing_turns(&self) {
            self.failing_turns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        }

        pub(super) async fn turn_started(&self, identity: &AgentIdentity) -> Result<(), MobError> {
            self.record(RestorePassEvent::TurnStarted(identity.clone()));
            let hold = self
                .held_turns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(identity)
                .cloned();
            if let Some(hold) = hold {
                let _released = hold.acquire().await;
            }
            if self
                .failing_turns
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains(identity)
            {
                return Err(MobError::Internal(format!(
                    "injected restore turn failure for '{identity}'"
                )));
            }
            Ok(())
        }
    }
}

/// A member's turn: restore a member that is restored in its own turn now,
/// as the members before it left the mob (for a fork, its source), then
/// apply what the member's restore writes.
#[cfg(feature = "runtime-adapter")]
async fn apply_member_restore_turn(
    ctx: &ResumeMemberRestoreContext<'_>,
    commit: &mut MemberRestoreCommit<'_>,
    successors: &mut MemberSuccessorSearch<'_>,
    candidate: &ResumeRestoreCandidate,
    step: MemberRestoreStep,
) -> Result<(), MobError> {
    #[cfg(not(test))]
    {
        apply_member_restore_step(ctx, commit, successors, candidate, step).await
    }
    #[cfg(test)]
    {
        let probe = restore_pass_probe::probe_for(&ctx.definition.id);
        if let Some(probe) = &probe {
            probe.turn_started(&candidate.entry.agent_identity).await?;
        }
        let applied = apply_member_restore_step(ctx, commit, successors, candidate, step).await;
        if let Some(probe) = &probe {
            probe.record(restore_pass_probe::RestorePassEvent::TurnFinished(
                candidate.entry.agent_identity.clone(),
            ));
        }
        applied
    }
}

#[cfg(feature = "runtime-adapter")]
async fn apply_member_restore_step(
    ctx: &ResumeMemberRestoreContext<'_>,
    commit: &mut MemberRestoreCommit<'_>,
    successors: &mut MemberSuccessorSearch<'_>,
    candidate: &ResumeRestoreCandidate,
    step: MemberRestoreStep,
) -> Result<(), MobError> {
    let plan = match step {
        MemberRestoreStep::NotStarted => {
            return Err(MobError::Internal(format!(
                "the restore of '{}' did not start, but no earlier member restore failed the resume",
                candidate.entry.agent_identity
            )));
        }
        MemberRestoreStep::Planned(plan) => plan,
        MemberRestoreStep::InTurn => {
            let Some(roster) = commit.roster.building() else {
                return Err(MobError::Internal(format!(
                    "the restore of '{}' was left to its turn, which only a boot's own roster serves",
                    candidate.entry.agent_identity
                )));
            };
            let fork_rule = super::fork_build::fork_overlay_rule(
                &candidate.entry,
                &ctx.definition.id,
                |identity| roster.get(identity),
                commit.authority.state(),
            );
            Box::pin(restore_resumed_member(
                ctx,
                candidate,
                commit.authority,
                fork_rule,
                commit.restored_overlays,
                None,
            ))
            .await?
        }
    };
    apply_member_restore_plan(ctx, commit, successors, &candidate.entry, plan).await
}

/// Restore one member up to and including its provision, writing nothing
/// another member's restore reads. Its MobMachine inputs are applied to its
/// own fork of `base`; the plan says what its turn writes.
///
/// `fork_rule` is the member's overlay rule, and `restored_overlays` the
/// overlays the members restored before it in this pass were restored with,
/// which a rule that follows the member's source reads. `retained` is the
/// overlay this process last built the member with (a wake of a member it
/// built before), which the member keeps, as its warm revival does, unless
/// its source is gone. That holds for a member's own overlay too: an
/// in-process wake leaves its tools as they were while it was live, as a
/// member that stayed live keeps them until a respawn or a restart, and the
/// customizer is not asked for them again. A restore of members this process
/// never built passes `None`.
#[cfg(feature = "runtime-adapter")]
pub(super) async fn restore_resumed_member(
    ctx: &ResumeMemberRestoreContext<'_>,
    candidate: &ResumeRestoreCandidate,
    base: &crate::machines::mob_machine::MobMachineAuthority,
    fork_rule: super::fork_build::ForkOverlayRule,
    restored_overlays: &BTreeMap<AgentIdentity, Option<Arc<dyn AgentToolDispatcher>>>,
    retained: Option<&super::fork_build::RetainedMemberOverlay>,
) -> Result<MemberRestorePlan, MobError> {
    // The body is built in a frame of its own: a caller holds this
    // function's arguments and a pointer, not the body's whole future.
    meerkat_runtime::stack_relief::box_in_own_frame(|| {
        restore_resumed_member_body(ctx, candidate, base, fork_rule, restored_overlays, retained)
    })
    .await
}

/// [`restore_resumed_member`]'s body, built in a frame of its own.
#[cfg(feature = "runtime-adapter")]
async fn restore_resumed_member_body(
    ctx: &ResumeMemberRestoreContext<'_>,
    candidate: &ResumeRestoreCandidate,
    base: &crate::machines::mob_machine::MobMachineAuthority,
    fork_rule: super::fork_build::ForkOverlayRule,
    restored_overlays: &BTreeMap<AgentIdentity, Option<Arc<dyn AgentToolDispatcher>>>,
    retained: Option<&super::fork_build::RetainedMemberOverlay>,
) -> Result<MemberRestorePlan, MobError> {
    let entry = &candidate.entry;
    let definition = ctx.definition;
    let session_service = ctx.session_service;
    let spawn_member_customizer = ctx.spawn_member_customizer;
    let machine_session_id = &candidate.machine_session_id;
    let bridge_session_id = SessionId::parse(&machine_session_id.0).map_err(|error| {
        MobError::Internal(format!(
            "resume restore found invalid current session binding '{}' for '{}': {error}",
            machine_session_id.0, entry.agent_identity
        ))
    })?;
    // Every durable local session crosses the explicit replacement seam,
    // even when the service actor is already absent: the machine can still
    // retain the old exact attachment and a fresh provisioner must never
    // adopt it. The roster may already carry a BackendPeer endpoint
    // alongside this local session binding, so the machine-owned session id
    // above, not the projection variant, is the ownership fact.
    // Runtime-less/nonpersistent services retain an existing live
    // realization as before.
    let replaced_for_explicit_resume = if session_service.supports_persistent_sessions() {
        ctx.provisioner
            .retire_exact_attachment_for_explicit_resume(&bridge_session_id)
            .await?
    } else {
        false
    };
    // A live actor this restore would keep: kept as before when no host spec
    // names a binding for the member (a fork-derived member, or no
    // customizer); otherwise kept only once the spec below is known and the
    // actor runs its binding.
    let keeps_live_actor =
        ctx.active_ids.contains(&bridge_session_id) && !replaced_for_explicit_resume;
    if keeps_live_actor && (entry.fork_source.is_some() || spawn_member_customizer.is_none()) {
        return Ok(MemberRestorePlan::Kept);
    }

    // The host's spawn customizer makes an ordinary member's restore
    // request; a fork-derived member's is its own durable records, like its
    // first build (see `fork_build`). What the bound session holds, read
    // once, for the customizer's resume view (an ordinary member only; a
    // fork-derived member's rebuild is not customized). A failed read fails
    // this member's restore, like any other per-member restore failure; on a
    // wake, a read the store cannot serve now ends the restore with its typed
    // error instead, and the wake ends retryable.
    let restore_view = if entry.fork_source.is_none() && spawn_member_customizer.is_some() {
        match super::fork_build::load_resumed_member_view(
            session_service.as_ref(),
            &bridge_session_id,
        )
        .await
        {
            Ok(view) => view,
            Err(error)
                if ctx.unreadable_view_is_retryable && restore_error_is_retryable(&error) =>
            {
                return Err(error);
            }
            Err(error) => {
                return Ok(MemberRestorePlan::Unseated(member_restore_failure(
                    &bridge_session_id,
                    error.to_string(),
                )));
            }
        }
    } else {
        super::handle::ResumedMemberView::new(bridge_session_id.clone(), None)
    };
    // A seat that built nothing named a session no build has created yet:
    // its first materialization creates that session, as a spawn creates
    // its own, under the id the seat named.
    let seat_session_unborn =
        super::boot_plan::domain_member_seat_session_unborn(base.state(), &entry.agent_identity);
    // A seat's build inputs are set on the request before the customizer,
    // as a spawn's caller sets a spawn's: the customizer runs over them.
    let mut restore_request = super::fork_build::seat_resume_request(
        entry,
        &restore_view.session_id,
        candidate.seat_build.as_deref(),
    );
    // A store-owned identity's member is seated from its row, with no host
    // step: its host composes this build's request first, as it composes
    // the spec of a member it spawns itself. Every build asks it; the first
    // build of the member's session takes everything it composed, a later
    // one only its profile and model overrides. A refusal ends this
    // member's restore where a refused build preparation does, before its
    // provision (`prepare_member_build_before_provision`), with the request
    // left as it was. A live actor that is kept builds nothing and asks
    // nothing.
    let store_owned_seat = !keeps_live_actor
        && entry.fork_source.is_none()
        && super::created_identity::host_composes_seat(base.state(), &entry.agent_identity);
    let mut seat_refusal = None;
    // A build of a store-owned member must carry exactly its seat's labels.
    // Which labels are the seat's is read here, in one point read of the
    // identity's row at every such build. A row that records its seat is
    // owed a label restamp (an update committed while the member's seat
    // row carried other labels, and no seat row has carried the row's
    // labels since) makes the row's labels the seat's: the host is asked
    // with them, and the comparison below is made with them, so a host
    // that answers the row is not refused and a label the row lacks is
    // refused as ever. A row an adoption wrote from a roster spec, whose
    // member's last seat row is still the one the adoption found, is read
    // the same way: the adoption made the row the identity's record and
    // seated nothing. The record stays as it is: a build writes no seat
    // row, so it settles nothing, and the next build after a restart reads
    // the same. Any other row leaves the seat's labels the member's own,
    // as its last seat row seated them: a label only the seat carries is
    // kept or refused by the comparison, never dropped here. A row the
    // store cannot serve now, or holds in a form this build cannot read,
    // ends this build for a retry as a store that cannot serve the member
    // (never as its host's refusal): the member is not built, or refused
    // for good, on labels its row may not hold, and its host is not asked.
    let mut row_unavailable = None;
    let mut owed_row_labels = None;
    if store_owned_seat && let Some(store) = ctx.tool_handle.identity_member.as_ref() {
        use super::identity_change::StoreOwnedSeatRow;
        match super::identity_change::store_owned_seat_row(
            store.as_ref(),
            &definition.id,
            &entry.agent_identity,
        )
        .await
        {
            Ok(StoreOwnedSeatRow::Row {
                labels,
                label_restamp_owed,
                adopted_from_roster,
            }) if label_restamp_owed || (adopted_from_roster && candidate.seat_as_adopted) => {
                owed_row_labels = Some(labels);
            }
            Ok(StoreOwnedSeatRow::Row { .. } | StoreOwnedSeatRow::Absent) => {}
            Ok(StoreOwnedSeatRow::Unreadable) => {
                row_unavailable = Some(format!(
                    "the identity store holds a row of store-owned '{}' that this build cannot \
                     read, so the member's build waits until the row reads again",
                    entry.agent_identity
                ));
            }
            Err(error) => {
                row_unavailable = Some(format!(
                    "the identity store could not serve the row of store-owned '{}' now, so \
                     the member's build waits for the store and is tried again: {error}",
                    entry.agent_identity
                ));
            }
        }
    }
    let seat_labels = owed_row_labels.as_ref().unwrap_or(&entry.labels);
    if owed_row_labels.is_some() {
        restore_request.labels = Some(seat_labels.clone());
    }
    // The host's answer is awaited for the mob's wake bound and no longer: a
    // composition it has not answered by then is dropped (it changes the
    // request only once the host answered), and this build ends for a retry
    // that asks it again.
    let mut host_unanswered = None;
    if store_owned_seat
        && row_unavailable.is_none()
        && let Some(preparer) = ctx.member_build_preparer
    {
        match tokio::time::timeout(
            ctx.host_build_preparation_bound,
            meerkat_runtime::stack_relief::box_in_own_frame(|| {
                super::member_build_preparer::compose_store_owned_seat(
                    preparer.as_ref(),
                    ctx.host_read_handle.clone(),
                    &mut restore_request,
                    seat_session_unborn,
                )
            }),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(refusal)) => seat_refusal = Some(refusal),
            Err(_elapsed) => {
                host_unanswered = Some(super::member_build_preparer::host_unanswered_reason(
                    &entry.agent_identity,
                    "the composition of its seat",
                    ctx.host_build_preparation_bound,
                ));
            }
        }
    }
    // A customizer refusal (a host policy that is not configured, say) fails
    // this member's restore with the refusal as its diagnostic; the rest of
    // the mob still comes up, and the member is restored once the customizer
    // admits it.
    let mut restore_spec = match super::fork_build::customize_seat_resume_request(
        &definition.id,
        spawn_member_customizer.as_ref(),
        entry,
        &restore_view,
        restore_request,
    ) {
        Ok(spec) => spec,
        Err(error) => {
            return Ok(MemberRestorePlan::Unseated(member_restore_failure(
                &bridge_session_id,
                error.to_string(),
            )));
        }
    };
    if restore_spec.identity != entry.agent_identity {
        return Err(MobError::Internal(format!(
            "spawn customizer cannot change resume restore identity from '{}' to '{}'",
            entry.agent_identity, restore_spec.identity
        )));
    }
    // A store-owned member carries its seat's labels and no others: the
    // labels this build carries are compared with them here, once the
    // host's spawn customizer ran, so a label the customizer set, dropped
    // or changed is refused as one its composition answered is, for good,
    // whether or not a build preparer is configured.
    if store_owned_seat && row_unavailable.is_none() && seat_refusal.is_none() {
        seat_refusal = super::MemberBuildPreparationRefusal::seat_labels_differ(
            &entry.agent_identity,
            seat_labels,
            restore_spec.labels.as_ref().unwrap_or(seat_labels),
        );
        // A customizer that named no labels left the seat's: the build
        // carries the labels the comparison was made with, the row's for a
        // seat owed its restamp, never the roster entry's by a fallback.
        if owed_row_labels.is_some() && restore_spec.labels.is_none() {
            restore_spec.labels = Some(seat_labels.clone());
        }
    }
    if restore_spec.role_name != entry.role {
        return Err(MobError::Internal(format!(
            "spawn customizer cannot change resume restore profile for '{}' from '{}' to '{}'",
            entry.agent_identity, entry.role, restore_spec.role_name
        )));
    }
    let crate::launch::MemberLaunchMode::Resume {
        bridge_session_id: customized_session_id,
        resume_from_role: restore_resume_from_role,
    } = &restore_spec.launch_mode
    else {
        return Err(MobError::Internal(format!(
            "spawn customizer removed the resume launch for '{}'",
            entry.agent_identity
        )));
    };
    if customized_session_id != &bridge_session_id {
        return Err(MobError::Internal(format!(
            "spawn customizer cannot change resume session for '{}' from '{}' to '{}'",
            entry.agent_identity, bridge_session_id, customized_session_id
        )));
    }
    if keeps_live_actor {
        // The live actor runs the binding the spec names, or it is not
        // reused: this member's restore fails, typed, nothing is built, and
        // the live actor is retired so no surface reaches the old binding.
        if let Some(requested) = restore_spec.auth_binding.as_ref()
            && let Err(conflict) = super::live_actor_binding::verify_live_actor_auth_binding(
                session_service.as_ref(),
                &entry.agent_identity,
                &bridge_session_id,
                requested,
            )
            .await
        {
            let reason = super::live_actor_binding::refuse_conflicting_live_actor(
                session_service.as_ref(),
                &bridge_session_id,
                &conflict,
            )
            .await;
            return Ok(MemberRestorePlan::Unseated(member_restore_failure(
                &bridge_session_id,
                reason,
            )));
        }
        return Ok(MemberRestorePlan::Kept);
    }
    // A same-session successor under another role declares the role its
    // session was last built under (its seat row records it), unless the
    // host's customizer declared one itself.
    let restore_resume_from_role = restore_resume_from_role
        .clone()
        .or_else(|| candidate.resume_from_role.clone());
    // The tool dispatch admission the member is restored under: the host's,
    // derived for this build. MobMachine decides it from the member's
    // recorded lineage on a fork of the authority that is never committed: a
    // member whose lineage runs under an admission is restored under the one
    // the host derives now, or not at all (its restore fails with the typed
    // refusal as its diagnostic), and never runs ungated (see `fork_build`).
    let mut restore_spec = restore_spec;
    let mut verdicts = base.fork();
    restore_spec.tool_dispatch_admission = match super::fork_build::rebuild_dispatch_admission(
        &definition.id,
        spawn_member_customizer.as_ref(),
        entry,
        &bridge_session_id,
        &restore_spec,
        |identity, lineage, host_answer| {
            super::fork_build::resolve_dispatch_admission_on(
                &mut verdicts,
                identity,
                lineage,
                host_answer,
            )
        },
    ) {
        Ok(admission) => admission,
        Err(error) => {
            return Ok(MemberRestorePlan::Unseated(member_restore_failure(
                &bridge_session_id,
                error.to_string(),
            )));
        }
    };
    // The overlay this member is restored with: the customizer's overlay for
    // its own identity, except for a fork-derived member seated with its
    // source's overlay whose source (and every in-mob ancestor that overlay
    // came through) is still the build it was forked from, which gets the
    // overlay its source was restored with in this pass (see `fork_build`).
    let own_overlay = || {
        super::fork_build::rebuild_own_overlay(
            &definition.id,
            spawn_member_customizer.as_ref(),
            entry,
            &bridge_session_id,
            &restore_spec,
        )
    };
    let mut restore_overlay_origin = super::fork_build::RetainedOverlayOrigin::Own;
    // A member this process built before keeps the overlay it was built
    // with, as its warm revival does (`fork_build`): the customizer is asked
    // only for a member nothing is retained for. A fork whose source is gone
    // or replaced is the exception: it takes the overlay for its own
    // identity, below.
    let retained = retained.filter(|_| {
        !matches!(
            fork_rule,
            super::fork_build::ForkOverlayRule::SourceUnavailable(_)
        )
    });
    let restore_overlay = if let Some(retained) = retained {
        restore_overlay_origin = retained.origin;
        Some(Arc::clone(&retained.overlay))
    } else {
        match fork_rule {
            super::fork_build::ForkOverlayRule::Own => own_overlay()?,
            super::fork_build::ForkOverlayRule::Caller => {
                let own = own_overlay()?;
                if own.is_none() {
                    super::fork_build::warn_caller_overlay_not_resupplied(&definition.id, entry);
                }
                own
            }
            super::fork_build::ForkOverlayRule::FollowSource(source) => {
                match restored_overlays.get(&source).cloned() {
                    Some(source_overlay) => {
                        restore_overlay_origin =
                            super::fork_build::RetainedOverlayOrigin::Inherited;
                        source_overlay
                    }
                    None => {
                        let own = own_overlay()?;
                        super::fork_build::warn_fork_source_unavailable(
                            &definition.id,
                            entry,
                            &super::fork_build::ForkSourceUnavailable::NotRebuilt,
                            own.is_some(),
                        );
                        own
                    }
                }
            }
            super::fork_build::ForkOverlayRule::SourceUnavailable(reason) => {
                let own = own_overlay()?;
                super::fork_build::warn_fork_source_unavailable(
                    &definition.id,
                    entry,
                    &reason,
                    own.is_some(),
                );
                own
            }
        }
    };
    // The member's turn seeds the actor's retention map with the overlay
    // the member is actually restored with: a later machine-authorized
    // revival recomposes it, and a fork of the member inherits it (and
    // persists whether it was the member's own).
    let seating = MemberRestoreSeating {
        overlay: restore_overlay.clone(),
        overlay_origin: restore_overlay_origin,
        dispatch_admission: restore_spec.tool_dispatch_admission.is_some(),
        profile_override: restore_spec.override_profile.clone(),
        model_override: restore_spec.model_override.clone(),
    };
    let seated = SeatedMemberRestore {
        restore_spec,
        restore_resume_from_role,
        restore_overlay,
        seat_refusal,
        row_unavailable,
        host_unanswered,
    };

    let outcome = if matches!(entry.member_ref, MemberRef::Session { .. })
        && session_service.supports_persistent_sessions()
    {
        // Typed observation FIRST: Active and Revivable both flow into the
        // resumed provisioning/revival transaction below; only a genuinely
        // ABSENT session may trigger the replacement search, or the create
        // of a seat's unborn session;
        // archived-but-not-revivable is a typed refusal (the transcript is
        // intact on disk; rotating to a replacement session would silently
        // abandon it).
        match session_service
            .materialize_session_resume_verdict(&bridge_session_id)
            .await
            .inspect_err(|error| {
                // #1813: the start refuses, typed, rather than recover a
                // session another runtime owner hosts. The error names the
                // session; this names the member and the remedy.
                if matches!(
                    error,
                    meerkat_core::service::SessionError::ServedElsewhere { .. }
                        | meerkat_core::service::SessionError::HostingUnavailable { .. }
                ) {
                    tracing::error!(
                        member = %entry.agent_identity,
                        session_id = %bridge_session_id,
                        %error,
                        "this runtime owner cannot host an active member's session; the \
                         mob start refuses rather than recover it. Stop the runtime owner \
                         that hosts the session, or wait until it releases it, then start \
                         the mob again"
                    );
                }
            })? {
            verdict @ super::session_service::SessionResumeVerdict::ResumeAuthorized { .. } => {
                let authorized_resume = verdict.into_authorized().expect("authorized verdict");
                SeatedMemberRestoreOutcome::Provision(Box::new(
                    provision_durable_member_restore(
                        ctx,
                        entry,
                        &seated,
                        &bridge_session_id,
                        authorized_resume,
                        base,
                    )
                    .await?,
                ))
            }
            super::session_service::SessionResumeVerdict::Rejected(rejection)
                if rejection.kind != super::session_service::ResumeRejectionKind::Absent =>
            {
                let hold = rejection.durable_resume_hold();
                SeatedMemberRestoreOutcome::Refused(super::handle::RestoreFailureDiagnostic {
                    hold,
                    ..member_restore_failure(&bridge_session_id, rejection.detail)
                })
            }
            super::session_service::SessionResumeVerdict::Rejected(_) if seat_session_unborn => {
                SeatedMemberRestoreOutcome::Provision(Box::new(
                    provision_fresh_member_restore(
                        ctx,
                        entry,
                        &seated,
                        &bridge_session_id,
                        base,
                        FreshRestoreSession::UnbornSeat,
                    )
                    .await?,
                ))
            }
            super::session_service::SessionResumeVerdict::Rejected(_) => {
                SeatedMemberRestoreOutcome::SuccessorNeeded {
                    bridge_session_id: bridge_session_id.clone(),
                    seated: Box::new(seated),
                }
            }
        }
    } else {
        // Ephemeral services can still fall back to fresh-create; a seat's
        // unborn session is created under the id the seat named.
        let session = if seat_session_unborn {
            FreshRestoreSession::UnbornSeat
        } else {
            FreshRestoreSession::New
        };
        SeatedMemberRestoreOutcome::Provision(Box::new(
            provision_fresh_member_restore(ctx, entry, &seated, &bridge_session_id, base, session)
                .await?,
        ))
    };
    Ok(MemberRestorePlan::Seated { seating, outcome })
}

/// Remove the run-start hold the host's build preparation staged for the
/// member's next registration (`HoldUntilReleased`) once the provision it
/// was staged for failed: no registration will apply it, and the member's
/// next build is prepared again. Nothing happens without a preparer.
#[cfg(feature = "runtime-adapter")]
async fn unstage_member_build_hold(ctx: &ResumeMemberRestoreContext<'_>, session_id: &SessionId) {
    if ctx.member_build_preparer.is_none() {
        return;
    }
    if let Err(error) = ctx
        .provisioner
        .unstage_member_registration_run_start_hold(
            &MemberRef::from_bridge_session_id(session_id.clone()),
            meerkat_runtime::RunStartHoldReason::ToolsNotPublished,
        )
        .await
    {
        tracing::warn!(
            session_id = %session_id,
            %error,
            "a failed provision's staged run-start hold could not be removed"
        );
    }
}

/// Ask the host's build preparer, when one is configured, before a member's
/// provision. `Ok(None)` proceeds (a requested hold is staged on the member's
/// next registration first); `Ok(Some(outcome))` is the provision outcome a
/// refusal ends the member's restore with. `seat_refusal`, the host's
/// refusal to compose the seat of a store-owned identity's member for this
/// build, ends the restore the same way, and the host is not asked to
/// prepare a build it refused to compose. `row_unavailable`, a row of a
/// store-owned identity that could not be read for this build, ends the
/// restore retryable first, as a store that cannot serve the member now
/// ([`RetryableRestoreCause::RestoreUnavailable`]): the host was asked
/// nothing and is asked nothing.
///
/// The host's answer is awaited for the mob's wake bound
/// (`ctx.host_build_preparation_bound`) and no longer. A preparation it has
/// not answered by then is dropped, and so is `host_unanswered`, a
/// composition of the seat it did not answer: the restore ends retryable the
/// same way, with nothing provisioned, and the host's own retry is not
/// recorded, since it asked for none. The member's next wake asks it again.
#[cfg(feature = "runtime-adapter")]
async fn prepare_member_build_before_provision(
    ctx: &ResumeMemberRestoreContext<'_>,
    entry: &RosterEntry,
    bridge_session_id: &SessionId,
    authority: &crate::machines::mob_machine::MobMachineAuthority,
    seated: &SeatedMemberRestore,
) -> Result<Option<MemberRestoreProvisionOutcome>, MobError> {
    if let Some(reason) = seated
        .row_unavailable
        .as_ref()
        .or(seated.host_unanswered.as_ref())
    {
        return Ok(Some(MemberRestoreProvisionOutcome::Retryable {
            reason: reason.clone(),
            cause: RetryableRestoreCause::RestoreUnavailable,
        }));
    }
    let seat_refusal = seated.seat_refusal.as_ref();
    let refused = |refusal: super::MemberBuildPreparationRefusal| match refusal {
        super::MemberBuildPreparationRefusal::Retryable { reason } => {
            MemberRestoreProvisionOutcome::Retryable {
                reason,
                cause: RetryableRestoreCause::BuildPreparation,
            }
        }
        super::MemberBuildPreparationRefusal::Final { reason } => {
            MemberRestoreProvisionOutcome::Failed(member_restore_failure(
                bridge_session_id,
                format!("the host refused to prepare the member's build: {reason}"),
            ))
        }
    };
    if let Some(refusal) = seat_refusal {
        return Ok(Some(refused(refusal.clone())));
    }
    let Some(preparer) = ctx.member_build_preparer else {
        return Ok(None);
    };
    let request = super::member_build_preparer::MemberBuildPreparation {
        agent_identity: entry.agent_identity.clone(),
        session_id: bridge_session_id.clone(),
        handle: ctx.host_read_handle.clone(),
        wired_peers: super::member_build_preparer::member_build_wired_peers(
            authority.state(),
            &entry.agent_identity,
        ),
    };
    let Ok(answer) = tokio::time::timeout(
        ctx.host_build_preparation_bound,
        preparer.prepare_member_build(request),
    )
    .await
    else {
        return Ok(Some(MemberRestoreProvisionOutcome::Retryable {
            reason: super::member_build_preparer::host_unanswered_reason(
                &entry.agent_identity,
                "the preparation of its build",
                ctx.host_build_preparation_bound,
            ),
            cause: RetryableRestoreCause::RestoreUnavailable,
        }));
    };
    match answer {
        Ok(super::MemberBuildPrepared::Prepared) => Ok(None),
        Ok(super::MemberBuildPrepared::HoldUntilReleased) => {
            ctx.provisioner
                .stage_member_registration_run_start_hold_only(
                    &MemberRef::from_bridge_session_id(bridge_session_id.clone()),
                    meerkat_runtime::RunStartHoldReason::ToolsNotPublished,
                )
                .await?;
            Ok(None)
        }
        Err(refusal) => Ok(Some(refused(refusal))),
    }
}

/// Resume `entry`'s durable session `bridge_session_id`, as
/// `authorized_resume` admits it, on the member's own fork of `base`.
#[cfg(feature = "runtime-adapter")]
pub(super) async fn provision_durable_member_restore(
    ctx: &ResumeMemberRestoreContext<'_>,
    entry: &RosterEntry,
    seated: &SeatedMemberRestore,
    bridge_session_id: &SessionId,
    authorized_resume: super::session_service::AuthorizedSessionResume,
    base: &crate::machines::mob_machine::MobMachineAuthority,
) -> Result<MemberRestoreProvision, MobError> {
    // The body is built in a frame of its own: a caller holds this
    // function's arguments and a pointer, not the body's whole future.
    meerkat_runtime::stack_relief::box_in_own_frame(|| {
        provision_durable_member_restore_body(
            ctx,
            entry,
            seated,
            bridge_session_id,
            authorized_resume,
            base,
        )
    })
    .await
}

/// [`provision_durable_member_restore`]'s body, built in a frame of its own.
#[cfg(feature = "runtime-adapter")]
async fn provision_durable_member_restore_body(
    ctx: &ResumeMemberRestoreContext<'_>,
    entry: &RosterEntry,
    seated: &SeatedMemberRestore,
    bridge_session_id: &SessionId,
    authorized_resume: super::session_service::AuthorizedSessionResume,
    base: &crate::machines::mob_machine::MobMachineAuthority,
) -> Result<MemberRestoreProvision, MobError> {
    const PROFILE_CONTEXT: &str = RESUME_EXISTING_MEMBER_PROFILE_AUTHORITY;
    let definition = ctx.definition;
    let restore_spec = &seated.restore_spec;
    let restore_profile_override = restore_spec.override_profile.clone();
    let restore_model_override = restore_spec.model_override.clone();
    let restore_labels = restore_spec
        .labels
        .clone()
        .unwrap_or_else(|| entry.labels.clone());
    let stored_session = *authorized_resume.session.clone();
    // Prefer customizer/roster effective_profile_override on restore for lifecycle safety.
    let mut profile = if let Some(ref p) = restore_profile_override {
        p.clone()
    } else {
        definition
            .resolve_profile(&entry.role, ctx.realm_profile_store)
            .await?
    };
    if let Some(model) = restore_model_override.as_ref() {
        profile.model.clone_from(model);
    }
    super::fork_build::apply_resume_provider_params(
        &mut profile,
        restore_spec.resume_provider_params.as_ref(),
    );
    if restore_spec.inherited_tool_filter.is_some() && restore_profile_override.is_none() {
        build::open_profile_tool_categories_for_inherited_filter(&mut profile);
    }
    // The member's own fork of the recovered authority stands in for the
    // provision authority: its turn applies the same inputs to the mob's.
    let mut authority = base.fork();
    authorize_spawn_profile_material(
        &mut authority,
        &entry.agent_identity,
        &entry.role,
        &profile,
        None,
        PROFILE_CONTEXT,
    )?;
    let default_ext = ctx
        .default_external_tools_provider
        .as_ref()
        .and_then(|p| p());
    let build_profile = super::member_grant_gate::member_build_profile(
        ctx.tool_handle.identity.as_ref(),
        definition,
        ctx.realm_profile_store,
        &entry.agent_identity,
        &entry.role,
        &profile,
    )
    .await?;
    let resumed_config = build::build_resumed_agent_config(build::BuildResumedAgentConfigParams {
        base: build::BuildAgentConfigParams {
            mob_id: &definition.id,
            profile_name: &entry.role,
            agent_identity: &entry.agent_identity,
            profile: &build_profile,
            definition,
            realm_profile_store: ctx.realm_profile_store,
            external_tools: compose_external_tools_for_profile(
                &profile,
                ctx.tool_bundles,
                ctx.tool_handle.clone(),
                default_ext,
                seated.restore_overlay.clone(),
                None,
            )?,
            compaction_curator_override: restore_spec.compaction_curator_override.clone(),
            context: restore_spec.context.clone(),
            labels: Some(restore_labels.clone()),
            additional_instructions: restore_spec.additional_instructions.clone(),
            shell_env: restore_spec.shell_env.clone(),
            mob_tool_authority_context: None,
            mob_incarnation: Some(ctx.tool_handle.live_incarnation()),
            inherited_tool_filter: restore_spec.inherited_tool_filter.clone(),
            tool_access_policy: restore_spec.tool_access_policy.clone(),
            system_prompt_override: restore_spec.system_prompt_override.clone(),
        },
        expected_session_id: bridge_session_id,
        resume_from_role: seated.restore_resume_from_role.as_ref(),
        resumed_session: stored_session,
    })
    .await;
    let mut resumed_config = match resumed_config {
        Ok(config) => config,
        Err(error) => {
            return Ok(MemberRestoreProvision::failed(
                profile,
                PROFILE_CONTEXT,
                member_restore_failure(bridge_session_id, error.to_string()),
            ));
        }
    };
    super::tools::attach_declared_bundle_tools(
        &mut resumed_config,
        super::tools::resolve_profile_bundle_tools(&profile, ctx.tool_bundles),
    );
    apply_restore_spec_build_inputs(&mut resumed_config, restore_spec);
    resumed_config.keep_alive = entry.runtime_mode == crate::MobRuntimeMode::AutonomousHost;
    // A fork-derived member is rebuilt with its persisted lineage.
    resumed_config.fork_source = entry.fork_source.clone();
    if let Some(ref auth_binding) = restore_spec.auth_binding {
        resumed_config.auth_binding = Some(auth_binding.clone());
    }
    // The restore spec's policy choice (the host customizer's, for an
    // ordinary member) wins over the durable binding; no choice keeps it.
    // The current registry realizes either: a durable Provider binding
    // cannot carry the process-local registry.
    build::apply_application_tool_policy_choice(
        &mut resumed_config,
        restore_spec.application_tool_policy.clone(),
    );
    resumed_config.tool_consequence_policy_registry = ctx.tool_consequence_policy_registry.cloned();
    if let Some(reconcile_client) = ctx.default_llm_client.cloned() {
        resumed_config.llm_client_override = Some(reconcile_client);
    }
    let prompt = format!(
        "You have been spawned as '{}' (role: {}) in mob '{}'.",
        entry.agent_identity, entry.role, definition.id
    );
    let mut req = build::to_create_session_request(&resumed_config, prompt.into());
    apply_restore_spec_budget_limits(&mut req, restore_spec);
    let peer_name = match super::actor::render_member_comms_name(
        definition.id.as_str(),
        entry.role.as_str(),
        entry.agent_identity.as_str(),
    ) {
        Ok(name) => name,
        Err(error) => {
            return Ok(MemberRestoreProvision::failed(
                profile,
                PROFILE_CONTEXT,
                member_restore_failure(
                    bridge_session_id,
                    format!(
                        "failed to render comms name for resumed member '{}': {error}",
                        entry.agent_identity
                    ),
                ),
            ));
        }
    };
    let generated_self_owned_operation_owner =
        match authorize_seeded_session_provision_operation_owner(
            &mut authority,
            &entry.agent_identity,
            &entry.agent_runtime_id,
            bridge_session_id,
            "resume_existing_member_session_provision_owner",
        ) {
            Ok(owner) => owner,
            Err(error) => {
                return Ok(MemberRestoreProvision::failed(
                    profile,
                    PROFILE_CONTEXT,
                    member_restore_failure(
                        bridge_session_id,
                        format!(
                            "failed to authorize recovered session provision owner '{}': {error}",
                            entry.agent_identity
                        ),
                    ),
                ));
            }
        };
    if let Err(error) =
        authorize_durable_member_restoration(&mut authority, entry, profile.external_addressable)
    {
        return Ok(MemberRestoreProvision::failed(
            profile,
            PROFILE_CONTEXT,
            member_restore_failure(
                bridge_session_id,
                format!("MobMachine refused durable member restoration: {error}"),
            ),
        ));
    }
    // A durable worker is restored with its resume gate.
    let continuity_intent = match entry_continuity_intent(ctx.recorded_continuity, entry) {
        Ok(intent) => intent,
        Err(reason) => {
            return Ok(MemberRestoreProvision::failed(
                profile,
                PROFILE_CONTEXT,
                member_restore_failure(bridge_session_id, reason),
            ));
        }
    };
    // The host prepares the member's build before its provision.
    if let Some(outcome) =
        prepare_member_build_before_provision(ctx, entry, bridge_session_id, &authority, seated)
            .await?
    {
        return Ok(MemberRestoreProvision {
            profile,
            profile_context: PROFILE_CONTEXT,
            outcome,
        });
    }
    let outcome = match ctx
        .provisioner
        .provision_member(super::provisioner::ProvisionMemberRequest {
            create_session: req,
            authorized_resume: Some(authorized_resume),
            session_origin: super::provisioner::ProvisionSessionOrigin::ResumedDurable,
            binding: crate::RuntimeBinding::Session,
            peer_name,
            owner_bridge_session_id: None,
            direct_member_incarnation: None,
            ops_registry: None,
            generated_self_owned_operation_owner: Some(generated_self_owned_operation_owner),
            runtime_revival_intent: super::provisioner::RuntimeRevivalIntent::ColdRestore,
            held_bound: None,
            continuity_intent,
        })
        .await
    {
        Ok(receipt) => {
            if let Some(held) = ctx.restored_listeners {
                held.take(ctx.provisioner, &receipt.member_ref).await;
            }
            let created_bridge_session_id = receipt
                .member_ref
                .bridge_session_id()
                .cloned()
                .ok_or_else(|| {
                    MobError::Internal(format!(
                        "resume reconciliation provisioned non-session member for '{}'",
                        entry.agent_identity
                    ))
                })?;
            MemberRestoreProvisionOutcome::Durable {
                bridge_session_id: bridge_session_id.clone(),
                receipt,
                created_bridge_session_id,
            }
        }
        Err(error) => {
            // The build found the member's session identity already active
            // and the session is live: another materialization of the member
            // made it live meanwhile, and it is kept, as a warm revival keeps
            // it, on the binding the restore spec names only, as every reuse
            // of a live actor (`live_actor_binding`).
            let identity_in_use = matches!(
                &error,
                MobError::SessionError(meerkat_core::service::SessionError::Agent(
                    meerkat_core::error::AgentError::SessionIdentityInUse(session_id),
                )) if session_id == bridge_session_id
            );
            let already_live = identity_in_use
                && matches!(
                    ctx.session_service
                        .has_live_session(bridge_session_id)
                        .await,
                    Ok(true)
                );
            unstage_member_build_hold(ctx, bridge_session_id).await;
            if already_live {
                // A live actor on another binding is never adopted: the
                // member's restore fails with the conflict, and the actor is
                // retired so no surface reaches the old binding.
                let conflict = match restore_spec.auth_binding.as_ref() {
                    Some(requested) => super::live_actor_binding::verify_live_actor_auth_binding(
                        ctx.session_service.as_ref(),
                        &entry.agent_identity,
                        bridge_session_id,
                        requested,
                    )
                    .await
                    .err(),
                    None => None,
                };
                match conflict {
                    Some(conflict) => {
                        let reason = super::live_actor_binding::refuse_conflicting_live_actor(
                            ctx.session_service.as_ref(),
                            bridge_session_id,
                            &conflict,
                        )
                        .await;
                        MemberRestoreProvisionOutcome::Failed(member_restore_failure(
                            bridge_session_id,
                            reason,
                        ))
                    }
                    None => MemberRestoreProvisionOutcome::AlreadyLive {
                        bridge_session_id: bridge_session_id.clone(),
                    },
                }
            } else {
                // The provision's refusal slot is the only source of this
                // typed refusal; the seed records its code, and the
                // transaction's own rollback already removed the registration
                // the host was asked about. The member's record keeps the
                // host's own reason: a later answer of the recorded refusal
                // (the member's wake, an `ensure_member_live`) is the refusal
                // its host gave, not that refusal nested in this restore's
                // diagnostic.
                let (registration_refusal, reason) = match &error {
                    MobError::MemberRegistrationRefused { call, reason, .. } => {
                        (Some(*call), reason.clone())
                    }
                    _ => (
                        None,
                        format!("failed to restore durable session '{bridge_session_id}': {error}"),
                    ),
                };
                MemberRestoreProvisionOutcome::Failed(super::handle::RestoreFailureDiagnostic {
                    bridge_session_id: Some(bridge_session_id.clone()),
                    reason,
                    hold: None,
                    cause_data: error.structured_data(),
                    registration_refusal,
                })
            }
        }
    };
    Ok(MemberRestoreProvision {
        profile,
        profile_context: PROFILE_CONTEXT,
        outcome,
    })
}

/// The restore spec's build inputs a spawn's build takes and the restore's
/// build parameters do not carry: the tool dispatch admission and the web
/// search override. For an unborn seat they are the seat's (see
/// `fork_build::rebuild_seat_resume_spec`); for any member the customizer's
/// resume request may set them, as a spawn's caller does.
#[cfg(feature = "runtime-adapter")]
fn apply_restore_spec_build_inputs(
    config: &mut meerkat::AgentBuildConfig,
    restore_spec: &super::handle::SpawnMemberSpec,
) {
    config
        .tool_dispatch_admission
        .clone_from(&restore_spec.tool_dispatch_admission);
    crate::build::apply_spawn_web_search_override(
        config,
        restore_spec.tool_category_overrides.web_search,
    );
}

/// The restore spec's budget limits on the build of `req`, as a spawn sets
/// its own; none leaves the build's limits as they are.
#[cfg(feature = "runtime-adapter")]
fn apply_restore_spec_budget_limits(
    req: &mut meerkat_core::service::CreateSessionRequest,
    restore_spec: &super::handle::SpawnMemberSpec,
) {
    if let Some(limits) = restore_spec.budget_limits.clone() {
        req.build
            .get_or_insert_with(meerkat_core::service::SessionBuildOptions::default)
            .budget_limits = Some(limits);
    }
}

/// The session a fresh restore creates.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FreshRestoreSession {
    /// A new session under a new id, which the member is then bound to: a
    /// session service that keeps no durable sessions lost the bound one.
    New,
    /// The session the member's seat named and no build has created yet,
    /// under the id the seat named: the member's binding, its journal row
    /// and its stored comms key already name it.
    UnbornSeat,
}

/// Create `entry`'s session fresh, on the member's own fork of `base`: a new
/// one on a service that keeps no durable sessions, or the one its seat
/// named and no build created yet (`session`). Either way the provision is
/// a spawn's: the host's build preparation first, then the registration the
/// host may refuse, typed.
#[cfg(feature = "runtime-adapter")]
async fn provision_fresh_member_restore(
    ctx: &ResumeMemberRestoreContext<'_>,
    entry: &RosterEntry,
    seated: &SeatedMemberRestore,
    bridge_session_id: &SessionId,
    base: &crate::machines::mob_machine::MobMachineAuthority,
    session: FreshRestoreSession,
) -> Result<MemberRestoreProvision, MobError> {
    // The body is built in a frame of its own: a caller holds this
    // function's arguments and a pointer, not the body's whole future.
    meerkat_runtime::stack_relief::box_in_own_frame(|| {
        provision_fresh_member_restore_body(ctx, entry, seated, bridge_session_id, base, session)
    })
    .await
}

/// [`provision_fresh_member_restore`]'s body, built in a frame of its own.
#[cfg(feature = "runtime-adapter")]
async fn provision_fresh_member_restore_body(
    ctx: &ResumeMemberRestoreContext<'_>,
    entry: &RosterEntry,
    seated: &SeatedMemberRestore,
    bridge_session_id: &SessionId,
    base: &crate::machines::mob_machine::MobMachineAuthority,
    session: FreshRestoreSession,
) -> Result<MemberRestoreProvision, MobError> {
    const PROFILE_CONTEXT: &str = RESUME_RECREATE_MEMBER_PROFILE_AUTHORITY;
    let definition = ctx.definition;
    let restore_spec = &seated.restore_spec;
    let restore_profile_override = restore_spec.override_profile.clone();
    let restore_model_override = restore_spec.model_override.clone();
    let restore_labels = restore_spec
        .labels
        .clone()
        .unwrap_or_else(|| entry.labels.clone());
    let mut profile = if let Some(ref p) = restore_profile_override {
        p.clone()
    } else {
        definition
            .resolve_profile(&entry.role, ctx.realm_profile_store)
            .await?
    };
    if let Some(model) = restore_model_override.as_ref() {
        profile.model.clone_from(model);
    }
    super::fork_build::apply_resume_provider_params(
        &mut profile,
        restore_spec.resume_provider_params.as_ref(),
    );
    if restore_spec.inherited_tool_filter.is_some() && restore_profile_override.is_none() {
        build::open_profile_tool_categories_for_inherited_filter(&mut profile);
    }
    let outcome = match provision_fresh_member_session(
        ctx,
        entry,
        seated,
        bridge_session_id,
        base,
        session,
        &profile,
        restore_labels,
    )
    .await
    {
        Ok(outcome) => outcome,
        // A seat's first create ends only its own member's restore, whatever
        // refused it: a start or a wake goes on with every other member. A
        // cause that clears on its own leaves the member Dormant with its
        // session unborn, for a later delivery to wake; any other breaks it.
        Err(error) if session == FreshRestoreSession::UnbornSeat => {
            let reason = format!(
                "failed to create the session of member '{}': {error}",
                entry.agent_identity
            );
            if seat_create_failure_is_retryable(&error) {
                MemberRestoreProvisionOutcome::Retryable {
                    reason,
                    cause: RetryableRestoreCause::SeatCreateUnavailable,
                }
            } else {
                MemberRestoreProvisionOutcome::Failed(super::handle::RestoreFailureDiagnostic {
                    cause_data: error.structured_data(),
                    ..member_restore_failure(bridge_session_id, reason)
                })
            }
        }
        Err(error) => return Err(error),
    };
    Ok(MemberRestoreProvision {
        profile,
        profile_context: PROFILE_CONTEXT,
        outcome,
    })
}

/// The create of [`provision_fresh_member_restore`] once the member's
/// profile is resolved: its build, its preparation by the host and its
/// provision. A refusal the outcome carries ends the member's restore; an
/// error is the caller's to classify.
#[cfg(feature = "runtime-adapter")]
#[allow(clippy::too_many_arguments)]
async fn provision_fresh_member_session(
    ctx: &ResumeMemberRestoreContext<'_>,
    entry: &RosterEntry,
    seated: &SeatedMemberRestore,
    bridge_session_id: &SessionId,
    base: &crate::machines::mob_machine::MobMachineAuthority,
    session: FreshRestoreSession,
    profile: &crate::profile::Profile,
    restore_labels: BTreeMap<String, String>,
) -> Result<MemberRestoreProvisionOutcome, MobError> {
    const PROFILE_CONTEXT: &str = RESUME_RECREATE_MEMBER_PROFILE_AUTHORITY;
    let definition = ctx.definition;
    let restore_spec = &seated.restore_spec;
    // The member's own fork of the recovered authority stands in for the
    // provision authority: its turn applies the same inputs to the mob's.
    let mut authority = base.fork();
    authorize_spawn_profile_material(
        &mut authority,
        &entry.agent_identity,
        &entry.role,
        profile,
        None,
        PROFILE_CONTEXT,
    )?;
    let default_ext_fresh = ctx
        .default_external_tools_provider
        .as_ref()
        .and_then(|p| p());
    let build_profile = super::member_grant_gate::member_build_profile(
        ctx.tool_handle.identity.as_ref(),
        definition,
        ctx.realm_profile_store,
        &entry.agent_identity,
        &entry.role,
        profile,
    )
    .await?;
    let mut config = build::build_agent_config(build::BuildAgentConfigParams {
        mob_id: &definition.id,
        profile_name: &entry.role,
        agent_identity: &entry.agent_identity,
        profile: &build_profile,
        definition,
        realm_profile_store: ctx.realm_profile_store,
        external_tools: compose_external_tools_for_profile(
            profile,
            ctx.tool_bundles,
            ctx.tool_handle.clone(),
            default_ext_fresh,
            seated.restore_overlay.clone(),
            None,
        )?,
        compaction_curator_override: restore_spec.compaction_curator_override.clone(),
        context: restore_spec.context.clone(),
        labels: Some(restore_labels),
        additional_instructions: restore_spec.additional_instructions.clone(),
        shell_env: restore_spec.shell_env.clone(),
        mob_tool_authority_context: None,
        mob_incarnation: Some(ctx.tool_handle.live_incarnation()),
        inherited_tool_filter: restore_spec.inherited_tool_filter.clone(),
        tool_access_policy: restore_spec.tool_access_policy.clone(),
        system_prompt_override: restore_spec.system_prompt_override.clone(),
    })
    .await?;
    super::tools::attach_declared_bundle_tools(
        &mut config,
        super::tools::resolve_profile_bundle_tools(profile, ctx.tool_bundles),
    );
    apply_restore_spec_build_inputs(&mut config, restore_spec);
    config.keep_alive = entry.runtime_mode == crate::MobRuntimeMode::AutonomousHost;
    config.fork_source = entry.fork_source.clone();
    if let Some(ref auth_binding) = restore_spec.auth_binding {
        config.auth_binding = Some(auth_binding.clone());
    }
    build::apply_application_tool_policy_choice(
        &mut config,
        restore_spec.application_tool_policy.clone(),
    );
    config.tool_consequence_policy_registry = ctx.tool_consequence_policy_registry.cloned();
    // An explicitly supplied host client remains a mechanical test or
    // embedding override. Otherwise restoration re-enters the canonical
    // factory/provider path; it must never install a long-lived synthetic
    // client as provider identity.
    if let Some(reconcile_client) = ctx.default_llm_client.cloned() {
        config.llm_client_override = Some(reconcile_client);
    }
    let prompt = format!(
        "You have been spawned as '{}' (role: {}) in mob '{}'.",
        entry.agent_identity, entry.role, definition.id
    );
    let mut req = build::to_create_session_request(&config, prompt.into());
    apply_restore_spec_budget_limits(&mut req, restore_spec);
    let peer_name = super::actor::render_member_comms_name(
        definition.id.as_str(),
        entry.role.as_str(),
        entry.agent_identity.as_str(),
    )?;
    let continuity_intent = match entry_continuity_intent(ctx.recorded_continuity, entry) {
        Ok(intent) => intent,
        Err(reason) => {
            return Ok(MemberRestoreProvisionOutcome::Failed(
                member_restore_failure(bridge_session_id, reason),
            ));
        }
    };
    let mut provision_request = super::provisioner::ProvisionMemberRequest {
        create_session: req,
        authorized_resume: None,
        session_origin: super::provisioner::ProvisionSessionOrigin::Fresh,
        binding: crate::RuntimeBinding::Session,
        peer_name,
        owner_bridge_session_id: None,
        direct_member_incarnation: None,
        ops_registry: None,
        generated_self_owned_operation_owner: None,
        // A host refusal of the recreated member's registration comes back
        // typed, as on the durable arm.
        runtime_revival_intent: super::provisioner::RuntimeRevivalIntent::ColdRestore,
        held_bound: None,
        continuity_intent,
    };
    if session == FreshRestoreSession::UnbornSeat {
        provision_request
            .create_session
            .build
            .get_or_insert_with(meerkat_core::service::SessionBuildOptions::default)
            .mint_session_with_id(bridge_session_id.clone());
    }
    let admitted_bridge_session_id =
        super::actor::admit_bridge_session_for_spawn(&mut provision_request.create_session);
    // The session this restore mints is born with the member's operator
    // instruction snapshot (an unborn seat's first wake, a recreated
    // session). A wake's own member-targeted bodies are read from their
    // journal rows here, and only for a build that carries the snapshot.
    let member_bodies = match ctx.operator_instruction_member_rows {
        Some((events, rows))
            if !rows.is_empty()
                && super::operator_instruction_delivery::birth_carries_member_instructions(
                    &provision_request.create_session,
                    base.state(),
                ) =>
        {
            let read =
                super::operator_instruction_delivery::read_journaled_bodies(events, rows.to_vec())
                    .await?;
            Some(ctx.operator_instruction_bodies.for_member(read))
        }
        _ => None,
    };
    // The member is seated: its fork lineage root is MobMachine's own.
    let lineage_root = super::operator_instruction_delivery::member_lineage_root(
        base.state(),
        &entry.agent_identity,
    );
    super::operator_instruction_delivery::carry_member_instruction_birth(
        &mut provision_request.create_session,
        base.state(),
        member_bodies
            .as_ref()
            .unwrap_or(ctx.operator_instruction_bodies),
        ctx.operator_instruction_journal,
        &definition.id,
        &entry.agent_identity,
        entry.role.as_str(),
        lineage_root.as_ref(),
    )?;
    provision_request.generated_self_owned_operation_owner =
        Some(authorize_seeded_session_provision_operation_owner(
            &mut authority,
            &entry.agent_identity,
            &entry.agent_runtime_id,
            &admitted_bridge_session_id,
            "resume_fresh_member_session_provision_owner",
        )?);
    // The host prepares the member's build before its provision.
    if let Some(outcome) = prepare_member_build_before_provision(
        ctx,
        entry,
        &admitted_bridge_session_id,
        &authority,
        seated,
    )
    .await?
    {
        return Ok(outcome);
    }
    let receipt = match ctx.provisioner.provision_member(provision_request).await {
        Ok(receipt) => {
            if let Some(held) = ctx.restored_listeners {
                held.take(ctx.provisioner, &receipt.member_ref).await;
            }
            receipt
        }
        Err(error) => {
            unstage_member_build_hold(ctx, &admitted_bridge_session_id).await;
            // A host refusal of this member's registration breaks only this
            // member, as on the durable arm: the seed records the refusal's
            // code, and the transaction's own rollback already removed the
            // registration the host was asked about. Any other failure is
            // the caller's to classify (a seat's first create breaks only its
            // member; a recreation fails the resume).
            let registration_refusal = match &error {
                MobError::MemberRegistrationRefused { call, .. } => *call,
                _ => return Err(error),
            };
            let created = match session {
                FreshRestoreSession::New => "recreate",
                FreshRestoreSession::UnbornSeat => "create",
            };
            return Ok(MemberRestoreProvisionOutcome::Failed(
                super::handle::RestoreFailureDiagnostic {
                    bridge_session_id: Some(bridge_session_id.clone()),
                    reason: format!(
                        "failed to {created} the session of member '{}': {error}",
                        entry.agent_identity
                    ),
                    hold: None,
                    cause_data: None,
                    registration_refusal: Some(registration_refusal),
                },
            ));
        }
    };
    let created_bridge_session_id =
        receipt
            .member_ref
            .bridge_session_id()
            .cloned()
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "resume reconciliation provisioned non-session member for '{}'",
                    entry.agent_identity
                ))
            })?;
    Ok(MemberRestoreProvisionOutcome::Fresh {
        admitted_bridge_session_id,
        receipt,
        created_bridge_session_id,
        seat_session: session == FreshRestoreSession::UnbornSeat,
    })
}

/// Apply, in `entry`'s turn, what its restore writes.
#[cfg(feature = "runtime-adapter")]
pub(super) async fn apply_member_restore_plan(
    ctx: &ResumeMemberRestoreContext<'_>,
    commit: &mut MemberRestoreCommit<'_>,
    successors: &mut MemberSuccessorSearch<'_>,
    entry: &RosterEntry,
    plan: MemberRestorePlan,
) -> Result<(), MobError> {
    // The body is built in a frame of its own: a caller holds this
    // function's arguments and a pointer, not the body's whole future.
    meerkat_runtime::stack_relief::box_in_own_frame(|| {
        apply_member_restore_plan_body(ctx, commit, successors, entry, plan)
    })
    .await
}

/// [`apply_member_restore_plan`]'s body, built in a frame of its own.
#[cfg(feature = "runtime-adapter")]
async fn apply_member_restore_plan_body(
    ctx: &ResumeMemberRestoreContext<'_>,
    commit: &mut MemberRestoreCommit<'_>,
    successors: &mut MemberSuccessorSearch<'_>,
    entry: &RosterEntry,
    plan: MemberRestorePlan,
) -> Result<(), MobError> {
    let (seating, outcome) = match plan {
        // The member's live actor serves its bound session: nothing is
        // provisioned, and the attempt that authorized this materialization
        // resolves bound on the registration the actor already holds.
        MemberRestorePlan::Kept => {
            let Some(session_id) = entry.member_ref.bridge_session_id().cloned() else {
                return resolve_seeded_member_runtime_restoration(
                    commit.authority,
                    &entry.agent_identity,
                    commit.composition_binding,
                )
                .await;
            };
            return resolve_restored_member_bound(commit, entry, &session_id).await;
        }
        MemberRestorePlan::Unseated(diagnostic) => {
            record_member_restore_failure(commit.tool_handle, entry, diagnostic).await;
            return Ok(());
        }
        MemberRestorePlan::Seated { seating, outcome } => (seating, outcome),
    };
    // Seed the actor's retention map with the overlay the member is
    // actually restored with: a later machine-authorized revival recomposes
    // it, and a fork of the member inherits it (and persists whether it was
    // the member's own). And whether it is restored under a tool dispatch
    // admission: what a fork of it observes of its lineage.
    commit
        .per_spawn_external_tools_seed
        .retain_seating(
            &entry.agent_identity,
            seating.overlay.clone(),
            seating.overlay_origin,
            seating.dispatch_admission,
        )
        .await;
    commit
        .restored_overlays
        .insert(entry.agent_identity.clone(), seating.overlay);
    commit
        .roster
        .set_effective_overrides(
            &entry.agent_identity,
            seating.profile_override,
            seating.model_override,
        )
        .await;
    let provision = match outcome {
        SeatedMemberRestoreOutcome::Refused(diagnostic) => {
            record_member_restore_failure(commit.tool_handle, entry, diagnostic).await;
            return Ok(());
        }
        SeatedMemberRestoreOutcome::Provision(provision) => *provision,
        SeatedMemberRestoreOutcome::SuccessorNeeded {
            bridge_session_id,
            seated,
        } => {
            let restored = meerkat_runtime::stack_relief::box_in_own_frame(|| {
                restore_member_on_successor(
                    ctx,
                    commit,
                    successors,
                    entry,
                    bridge_session_id,
                    *seated,
                )
            })
            .await?;
            let Some(provision) = restored else {
                return Ok(());
            };
            provision
        }
    };
    meerkat_runtime::stack_relief::box_in_own_frame(|| {
        apply_member_restore_provision(commit, entry, provision)
    })
    .await
}

/// The successor search of a member whose bound session is absent, in the
/// member's turn: repoint its binding to its latest persisted successor and
/// restore it there. `None` when nothing is left to restore (no successor,
/// a per-member failure the diagnostics already hold, or a live successor
/// the member keeps).
#[cfg(feature = "runtime-adapter")]
async fn restore_member_on_successor(
    ctx: &ResumeMemberRestoreContext<'_>,
    commit: &mut MemberRestoreCommit<'_>,
    successors: &mut MemberSuccessorSearch<'_>,
    entry: &RosterEntry,
    bridge_session_id: SessionId,
    mut seated: SeatedMemberRestore,
) -> Result<Option<MemberRestoreProvision>, MobError> {
    let definition = ctx.definition;
    let session_service = ctx.session_service;
    let index = PersistedMemberSessionIndex::scan_once(
        successors.index,
        session_service.as_ref(),
        successors.listed_sessions,
        successors.member_bound_sessions,
        || {},
    )
    .await?;
    let Some((replacement_session_id, replacement_authorized)) = index
        .latest_for_member(
            session_service.as_ref(),
            &bridge_session_id,
            &definition.id,
            &entry.role,
            &entry.agent_identity,
            seated.restore_resume_from_role.as_ref(),
        )
        .await?
    else {
        // Typed-observation contract: this is only reached for a genuinely
        // ABSENT session (the archived-but-refused case took its typed
        // refusal and never searches for a replacement).
        record_member_restore_failure(
            commit.tool_handle,
            entry,
            member_restore_failure(
                &bridge_session_id,
                format!("missing durable session snapshot for '{bridge_session_id}'"),
            ),
        )
        .await;
        return Ok(None);
    };
    let replacement_rebuilt = ctx
        .provisioner
        .retire_exact_attachment_for_explicit_resume(&replacement_session_id)
        .await?;
    let reuse_active_replacement =
        ctx.active_ids.contains(&replacement_session_id) && !replacement_rebuilt;
    // A live successor is kept only when it runs the binding the member's
    // spec names; otherwise this member's restore fails, typed, before
    // anything is repointed, and the live actor is not reused.
    if reuse_active_replacement
        && let Some(requested) = seated.restore_spec.auth_binding.as_ref()
        && let Err(conflict) = super::live_actor_binding::verify_live_actor_auth_binding(
            session_service.as_ref(),
            &entry.agent_identity,
            &replacement_session_id,
            requested,
        )
        .await
    {
        let reason = super::live_actor_binding::refuse_conflicting_live_actor(
            session_service.as_ref(),
            &replacement_session_id,
            &conflict,
        )
        .await;
        record_member_restore_failure(
            commit.tool_handle,
            entry,
            member_restore_failure(&replacement_session_id, reason),
        )
        .await;
        return Ok(None);
    }
    let recovered_endpoint = if reuse_active_replacement {
        let member_ref = MemberRef::from_bridge_session_id(replacement_session_id.clone());
        let fallback_name = super::actor::render_member_comms_name(
            definition.id.as_str(),
            entry.role.as_str(),
            entry.agent_identity.as_str(),
        )?;
        match ctx.provisioner.comms_runtime(&member_ref).await {
            Some(runtime) => super::provisioner::trusted_peer_spec_from_runtime(
                &fallback_name,
                runtime.as_ref(),
            )?,
            None => None,
        }
    } else {
        None
    };
    let recovered_endpoint_missing = recovered_endpoint.is_none();
    // A live successor the member keeps brings its endpoint with it, and
    // MobMachine may refuse that endpoint. While another member holds its
    // transport key, that breaks this member alone and nothing is repointed;
    // every other refusal fails the restore, as before.
    let recovered_event = match append_recovered_session_binding(
        commit.authority,
        &commit.tool_handle.events,
        &definition.id,
        entry,
        &replacement_session_id,
        recovered_endpoint.clone(),
        "resume_repoint_missing_member_session_binding",
    )
    .await
    {
        Ok(event) => event,
        Err(error) => {
            let key_held = recovered_endpoint.as_ref().and_then(|refused| {
                seeded_member_endpoint_key_held_reason(
                    commit.authority.state(),
                    &definition.id,
                    &entry.agent_identity,
                    refused,
                )
            });
            let Some(reason) = key_held else {
                return Err(error);
            };
            record_member_restore_failure(
                commit.tool_handle,
                entry,
                member_restore_failure(&replacement_session_id, reason),
            )
            .await;
            return Ok(None);
        }
    };
    commit
        .roster
        .apply_recovered_binding(&commit.tool_handle.roster, &recovered_event)
        .await;
    if recovered_endpoint_missing {
        successors
            .recovered_without_endpoint
            .insert(entry.agent_identity.clone());
    }
    let bridge_session_id = replacement_session_id;
    if reuse_active_replacement {
        return Ok(None);
    }
    // The rebuild now runs on the successor: ask the customizer again with
    // what it holds.
    if entry.fork_source.is_none() && ctx.spawn_member_customizer.is_some() {
        let successor_view = match super::fork_build::load_resumed_member_view(
            session_service.as_ref(),
            &bridge_session_id,
        )
        .await
        {
            Ok(view) => view,
            Err(error) => {
                record_member_restore_failure(
                    commit.tool_handle,
                    entry,
                    member_restore_failure(&bridge_session_id, error.to_string()),
                )
                .await;
                return Ok(None);
            }
        };
        seated.restore_spec.resume_provider_params =
            match super::fork_build::successor_resume_provider_params(
                &definition.id,
                ctx.spawn_member_customizer.as_ref(),
                entry,
                &successor_view,
            ) {
                Ok(params) => params,
                Err(error) => {
                    record_member_restore_failure(
                        commit.tool_handle,
                        entry,
                        member_restore_failure(&bridge_session_id, error.to_string()),
                    )
                    .await;
                    return Ok(None);
                }
            };
    }
    // The successor is restored in this turn, on the authority as it now
    // stands (with the repointed binding).
    let provision = Box::pin(provision_durable_member_restore(
        ctx,
        entry,
        &seated,
        &bridge_session_id,
        replacement_authorized,
        commit.authority,
    ))
    .await?;
    Ok(Some(provision))
}

/// Apply, in `entry`'s turn, what its restore wrote on its own fork of the
/// authority and what its provision left: the same inputs, in the same
/// order, on the mob's authority, then the restored member's session
/// binding, runtime binding, roster session and diagnostics.
#[cfg(feature = "runtime-adapter")]
async fn apply_member_restore_provision(
    commit: &mut MemberRestoreCommit<'_>,
    entry: &RosterEntry,
    provision: MemberRestoreProvision,
) -> Result<(), MobError> {
    let MemberRestoreProvision {
        profile,
        profile_context,
        outcome,
    } = provision;
    authorize_spawn_profile_material(
        commit.authority,
        &entry.agent_identity,
        &entry.role,
        &profile,
        None,
        profile_context,
    )?;
    match outcome {
        MemberRestoreProvisionOutcome::Failed(diagnostic) => {
            record_member_restore_failure(commit.tool_handle, entry, diagnostic).await;
        }
        // Nothing was provisioned: the member's attempt resolves bound on the
        // registration its live session already holds, as a kept live actor
        // does.
        MemberRestoreProvisionOutcome::AlreadyLive { bridge_session_id } => {
            if let Err(error) =
                resolve_restored_member_bound(commit, entry, &bridge_session_id).await
            {
                record_member_restore_failure(
                    commit.tool_handle,
                    entry,
                    member_restore_failure(
                        &bridge_session_id,
                        format!("failed to restore member runtime binding: {error}"),
                    ),
                )
                .await;
                return Ok(());
            }
            commit
                .tool_handle
                .restore_diagnostics
                .write()
                .await
                .remove(&entry.agent_identity);
        }
        MemberRestoreProvisionOutcome::Retryable { reason, cause } => {
            // Nothing was provisioned: the member's open wake attempt ends
            // retryable (Waking -> Dormant), and a later delivery, or the
            // owed-boot retry, wakes it again.
            let dsl_identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
            if let Some(attempt) = commit
                .authority
                .state()
                .member_wake_attempts
                .get(&dsl_identity)
                .copied()
            {
                apply_seeded_mob_signal(
                    commit.authority,
                    mob_dsl::MobMachineSignal::ResolveMemberRevivalRetryable {
                        agent_identity: dsl_identity,
                        attempt,
                        kind: cause.wake_kind(),
                    },
                    "resume_member_restore_retryable",
                )?;
            }
            tracing::info!(
                member = %entry.agent_identity,
                ?cause,
                %reason,
                "the member's restore is to be retried; the member stays dormant"
            );
        }
        MemberRestoreProvisionOutcome::Durable {
            bridge_session_id,
            receipt,
            created_bridge_session_id,
        } => {
            member_restore_reapplied(
                entry,
                authorize_seeded_session_provision_operation_owner(
                    commit.authority,
                    &entry.agent_identity,
                    &entry.agent_runtime_id,
                    &bridge_session_id,
                    "resume_existing_member_session_provision_owner",
                ),
            )?;
            member_restore_reapplied(
                entry,
                authorize_durable_member_restoration(
                    commit.authority,
                    entry,
                    profile.external_addressable,
                ),
            )?;
            if let Err(error) = apply_seeded_member_session_binding(
                commit.authority,
                &entry.agent_identity,
                &entry.agent_runtime_id,
                &created_bridge_session_id,
                "resume_recovered_member_session_binding",
            ) {
                record_member_restore_failure(
                    commit.tool_handle,
                    entry,
                    member_restore_failure(
                        &bridge_session_id,
                        format!(
                            "MobMachine rejected recovered bridge session '{created_bridge_session_id}': {error}"
                        ),
                    ),
                )
                .await;
                return Ok(());
            }
            if let Err(error) =
                resolve_restored_member_bound(commit, entry, &created_bridge_session_id).await
            {
                record_member_restore_failure(
                    commit.tool_handle,
                    entry,
                    member_restore_failure(
                        &bridge_session_id,
                        format!("failed to restore member runtime binding: {error}"),
                    ),
                )
                .await;
                return Ok(());
            }
            commit
                .roster
                .set_bridge_session_id(&entry.agent_identity, created_bridge_session_id.clone())
                .await;
            commit
                .tool_handle
                .restore_diagnostics
                .write()
                .await
                .remove(&entry.agent_identity);
            drop(receipt);
        }
        MemberRestoreProvisionOutcome::Fresh {
            admitted_bridge_session_id,
            receipt,
            created_bridge_session_id,
            ..
        } => {
            member_restore_reapplied(
                entry,
                authorize_seeded_session_provision_operation_owner(
                    commit.authority,
                    &entry.agent_identity,
                    &entry.agent_runtime_id,
                    &admitted_bridge_session_id,
                    "resume_fresh_member_session_provision_owner",
                ),
            )?;
            apply_seeded_member_addressability(
                commit.authority,
                &entry.agent_identity,
                &entry.agent_runtime_id,
                entry.fence_token,
                &entry.role,
                entry.runtime_mode,
                profile.external_addressable,
                "resume_fresh_member_addressability",
            )?;
            apply_seeded_member_session_binding(
                commit.authority,
                &entry.agent_identity,
                &entry.agent_runtime_id,
                &created_bridge_session_id,
                "resume_fresh_member_session_binding",
            )?;
            if super::boot_plan::domain_member_seat_session_unborn(
                commit.authority.state(),
                &entry.agent_identity,
            ) {
                // The session the member's seat named was created now: its
                // open wake attempt resolves through that creation, never as
                // a recreation.
                resolve_member_seat_session_created(commit, entry, &created_bridge_session_id)
                    .await?;
            } else {
                // Fresh recreation has no durable snapshot revival verdict.
                // Feed the successful receipt back to the existing member
                // authority so it emits the exact runtime binding before
                // startup readiness.
                // The recreated session is the Bound step of the member's
                // open wake attempt; its Ready follows readiness.
                let dsl_identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
                let attempt = commit
                    .authority
                    .state()
                    .member_wake_attempts
                    .get(&dsl_identity)
                    .copied()
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "the recreated session of '{}' has no open wake attempt",
                            entry.agent_identity
                        ))
                    })?;
                let transition = apply_seeded_mob_signal_transition(
                    commit.authority,
                    mob_dsl::MobMachineSignal::ResolveRecreatedMemberSessionSucceeded {
                        agent_identity: dsl_identity,
                        agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                            &entry.agent_runtime_id,
                        ),
                        fence_token: mob_dsl::FenceToken::from_domain(entry.fence_token),
                        generation: mob_dsl::Generation::from_domain(entry.generation),
                        bridge_session_id: mob_dsl::SessionId::from_domain(
                            &created_bridge_session_id,
                        ),
                        attempt,
                    },
                    "resume_resolve_recreated_member_session",
                )?;
                for effect in transition.effects().iter().cloned() {
                    if let Some(effect) = super::composition::MobSeamEffect::routed(effect) {
                        meerkat_runtime::stack_relief::box_in_own_frame(|| {
                            super::composition::dispatch_routed_effect(
                                commit.composition_binding,
                                effect,
                            )
                        })
                        .await
                        .map_err(super::composition::dispatch_refusal_to_mob_error)?;
                    }
                }
            }
            commit
                .roster
                .set_bridge_session_id(&entry.agent_identity, created_bridge_session_id.clone())
                .await;
            commit
                .tool_handle
                .restore_diagnostics
                .write()
                .await
                .remove(&entry.agent_identity);
            drop(receipt);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{MemberSpawnedEvent, MobEvent, MobEventKind};
    use crate::ids::{Generation, StepId};
    use crate::machines::mob_machine as mob_dsl;
    use crate::roster::{MobMemberKickoffPhase, MobMemberKickoffSnapshot};
    use crate::store::{
        InMemoryMobEventStore, InMemoryMobRunStore, InMemoryMobRuntimeMetadataStore,
        InMemoryMobSpecStore, MobEventStore, MobRuntimeMetadataStore, MobSpecStore,
    };
    use chrono::Utc;
    use meerkat_core::time_compat::UNIX_EPOCH;

    /// A restore provisions every roster entry with the continuity intent of
    /// its own spawn, matched by generation: after a retire and a respawn,
    /// the respawn's intent decides, and a reset carries the spawn's intent
    /// to its new generation. An entry whose own spawn the journal does not
    /// hold is refused, never restored as ephemeral.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn a_restored_member_takes_its_own_spawns_continuity_intent() {
        let identity = AgentIdentity::from("worker-1");
        let durable = crate::runtime::SpawnContinuityIntent::DurableIdentity {
            continuity_key: "worker-1".to_string(),
        };
        let event = |cursor: u64, kind: MobEventKind| MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: MobId::from("restore-mob"),
            kind,
        };
        let spawned = |generation: Generation, intent: crate::runtime::SpawnContinuityIntent| {
            let mut spawned = MemberSpawnedEvent::new(
                identity.clone(),
                generation,
                crate::ids::FenceToken::new(1),
                crate::ids::AgentRuntimeId::new(identity.clone(), generation),
                ProfileName::from("worker"),
            )
            .with_bridge_member_ref(Some(
                crate::event::MemberRef::from_bridge_session_id(
                    meerkat_core::types::SessionId::new(),
                ),
            ));
            spawned.continuity_intent = intent;
            MobEventKind::MemberSpawned(spawned)
        };
        let events = vec![
            event(
                1,
                spawned(
                    Generation::new(0),
                    crate::runtime::SpawnContinuityIntent::Ephemeral,
                ),
            ),
            event(
                2,
                MobEventKind::MemberRetired {
                    agent_identity: identity.clone(),
                    generation: Generation::new(0),
                    role: ProfileName::from("worker"),
                    session_archived: false,
                    facts: crate::event::MemberRetiredFacts::default(),
                },
            ),
            event(3, spawned(Generation::new(1), durable.clone())),
        ];
        let roster = Roster::project(&events);
        let recorded = recorded_continuity_intents(&events);
        let entries = roster.list().cloned().collect::<Vec<_>>();
        assert_eq!(entries.len(), 1, "{entries:?}");
        for entry in &entries {
            assert_eq!(entry.generation, Generation::new(1));
            assert_eq!(
                entry_continuity_intent(&recorded, entry),
                Ok(durable.clone())
            );
        }

        let mut unrecorded = entries[0].clone();
        unrecorded.generation = Generation::new(2);
        let refused = entry_continuity_intent(&recorded, &unrecorded)
            .expect_err("an entry without its own spawn is refused");
        assert!(
            refused.contains("worker-1") && refused.contains("generation 2"),
            "{refused}"
        );

        // A reset keeps the incarnation under a new generation, with no new
        // spawn: the entry takes its spawn's intent across it.
        let reset_events = vec![
            event(1, spawned(Generation::new(0), durable.clone())),
            event(
                2,
                MobEventKind::MemberReset {
                    agent_identity: identity.clone(),
                    previous_generation: Generation::new(0),
                    new_generation: Generation::new(1),
                    fence_token: crate::ids::FenceToken::new(2),
                    agent_runtime_id: crate::ids::AgentRuntimeId::new(
                        identity.clone(),
                        Generation::new(1),
                    ),
                },
            ),
        ];
        let roster = Roster::project(&reset_events);
        let recorded = recorded_continuity_intents(&reset_events);
        let entries = roster.list().cloned().collect::<Vec<_>>();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].generation, Generation::new(1));
        assert_eq!(
            entry_continuity_intent(&recorded, &entries[0]),
            Ok(durable.clone())
        );
        let mut unrecorded = entries[0].clone();
        unrecorded.generation = Generation::new(2);
        assert!(entry_continuity_intent(&recorded, &unrecorded).is_err());
    }

    /// The published form of the roster and the overlays a member restore's
    /// turn writes (a runtime wake's): once a write returned, no guard of
    /// the lock stands, and it counted as one mutation of the projection.
    /// The row that repoints a member to its successor session is applied
    /// once where the handle publishes the same lock, and to both where it
    /// publishes another, as a boot's own roster and its handle take it.
    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn the_published_restore_forms_hold_no_guard_once_a_write_returned() {
        fn free(
            roster: &RwLock<RosterAuthority>,
            identity: &AgentIdentity,
        ) -> (u64, crate::roster::RosterEntry) {
            let roster = roster
                .try_write()
                .expect("no guard of the roster stands once a write returned");
            let entry = roster.get(identity).cloned().expect("the member's entry");
            (roster.revision(), entry)
        }
        fn session(entry: &crate::roster::RosterEntry) -> Option<SessionId> {
            entry.member_ref.bridge_session_id().cloned()
        }

        let identity = AgentIdentity::from("worker-1");
        let runtime_id = crate::ids::AgentRuntimeId::new(identity.clone(), Generation::new(0));
        let bound = SessionId::new();
        let event = |cursor: u64, kind: MobEventKind| MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: MobId::from("restore-mob"),
            kind,
        };
        let recovered = |cursor: u64, session: &SessionId| {
            event(
                cursor,
                MobEventKind::MemberSessionBindingRecovered(
                    crate::event::MemberSessionBindingRecoveredEvent::new(
                        identity.clone(),
                        runtime_id.clone(),
                        session.clone(),
                    ),
                ),
            )
        };
        let seeded = Roster::project(&[event(
            1,
            MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::new(0),
                    crate::ids::FenceToken::new(1),
                    runtime_id.clone(),
                    ProfileName::from("worker"),
                )
                .with_bridge_member_ref(Some(
                    crate::event::MemberRef::from_bridge_session_id(bound.clone()),
                )),
            ),
        )]);
        let published = RwLock::new(RosterAuthority::from_roster(seeded.clone()));
        let (start, entry) = free(&published, &identity);
        assert_eq!(session(&entry), Some(bound.clone()));
        let mut roster = RestoreRoster::Published(&published);
        assert!(
            roster.building().is_none(),
            "the published roster is never read as a boot's own"
        );

        roster
            .set_effective_overrides(&identity, None, Some("gpt-5.5".to_string()))
            .await;
        let (revision, entry) = free(&published, &identity);
        assert_eq!(revision, start + 1, "the overrides are one mutation");
        assert_eq!(entry.effective_model_override.as_deref(), Some("gpt-5.5"));

        let born = event(
            2,
            MobEventKind::MemberSessionBindingRecovered(
                crate::event::MemberSessionBindingRecoveredEvent::seat_session_born(
                    identity.clone(),
                    runtime_id.clone(),
                    bound.clone(),
                ),
            ),
        );
        roster.apply(&born).await;
        let (revision, entry) = free(&published, &identity);
        assert_eq!(revision, start + 2, "a journaled row is one mutation");
        assert_eq!(session(&entry), Some(bound));

        // The handle publishes the same lock (a wake's): the successor's row
        // is applied once.
        let successor = SessionId::new();
        roster
            .apply_recovered_binding(&published, &recovered(3, &successor))
            .await;
        let (revision, entry) = free(&published, &identity);
        assert_eq!(
            revision,
            start + 3,
            "the successor's row is applied once to the one published roster"
        );
        assert_eq!(session(&entry), Some(successor));

        // The handle publishes another lock: both take the row.
        let handle_roster = RwLock::new(RosterAuthority::from_roster(seeded.clone()));
        let (handle_start, _) = free(&handle_roster, &identity);
        let later_successor = SessionId::new();
        roster
            .apply_recovered_binding(&handle_roster, &recovered(4, &later_successor))
            .await;
        let (revision, entry) = free(&published, &identity);
        assert_eq!(revision, start + 4);
        assert_eq!(session(&entry), Some(later_successor.clone()));
        let (handle_revision, handle_entry) = free(&handle_roster, &identity);
        assert_eq!(handle_revision, handle_start + 1);
        assert_eq!(session(&handle_entry), Some(later_successor));

        let restored = SessionId::new();
        roster
            .set_bridge_session_id(&identity, restored.clone())
            .await;
        let (revision, entry) = free(&published, &identity);
        assert_eq!(revision, start + 5, "the restored session is one mutation");
        assert_eq!(session(&entry), Some(restored));

        // A boot's own roster and the roster its handle publishes both take
        // the successor's row.
        let mut own = seeded;
        let boot_successor = SessionId::new();
        RestoreRoster::Building(&mut own)
            .apply_recovered_binding(&handle_roster, &recovered(5, &boot_successor))
            .await;
        assert_eq!(
            own.get(&identity).and_then(session),
            Some(boot_successor.clone())
        );
        let (handle_revision, handle_entry) = free(&handle_roster, &identity);
        assert_eq!(handle_revision, handle_start + 2);
        assert_eq!(session(&handle_entry), Some(boot_successor));

        let retained = RwLock::new(crate::runtime::fork_build::RetainedOverlays::default());
        RestoreOverlays::Published(&retained)
            .retain_seating(
                &identity,
                None,
                crate::runtime::fork_build::RetainedOverlayOrigin::Own,
                true,
            )
            .await;
        let retained = retained
            .try_write()
            .expect("no guard of the overlays stands once the write returned");
        assert_eq!(retained.dispatch_admission(&identity), Some(true));
    }

    /// The seeded restore inputs of six durable members, each admitted on
    /// its own fork of the recovered authority (here last member first) and
    /// then applied to the mob's authority in roster order with the helpers
    /// a member's turn applies them with, leave the authority the serial
    /// restore left: it applied the same inputs to a fork of the authority
    /// as each member's turn found it, and replaced the authority with that
    /// fork. Half the members are restored onto another session than the one
    /// they were bound to, so the topology epoch advances. This pins the
    /// admission on a fork of the recovered state and the inputs' result on
    /// this fixture only: the inputs commute, so it says nothing about the
    /// order the pass applies turns in, which
    /// `turns_apply_in_roster_order_however_the_restores_finish` pins.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn restore_inputs_admitted_on_own_forks_leave_the_serial_restores_authority() {
        let profile = crate::profile::Profile {
            model_fallback: None,
            model: "claude-sonnet-4-5".into(),
            provider: None,
            self_hosted_server_id: None,
            auth_binding: None,
            image_generation_provider: None,
            auto_compact_threshold: None,
            resume_overrides: Vec::new(),
            skills: vec![],
            tools: crate::profile::ToolConfig::default(),
            peer_description: "A worker".into(),
            external_addressable: false,
            backend: None,
            runtime_mode: crate::MobRuntimeMode::TurnDriven,
            max_inline_peer_notifications: None,
            output_schema: None,
            provider_params: None,
            durable: false,
        };
        let mut recovered = mob_dsl::MobMachineAuthority::new();
        // Every member is planned for materialization before any restore
        // begins: under the eager policy each is Waking with its own attempt.
        let residency = super::super::boot_plan::MemberResidencyConfig {
            restore_policy: super::super::MemberRestorePolicy::Eager,
            ..super::super::boot_plan::MemberResidencyConfig::default()
        };
        super::super::boot_plan::seed_member_residency(
            &mut recovered,
            &residency,
            "test_seed_member_residency",
        )
        .expect("seed the member residency");
        let mut events = Vec::new();
        let mut restored_onto = BTreeMap::new();
        for index in 0..6_u64 {
            let identity = AgentIdentity::from(format!("worker-{index}"));
            let runtime_id = crate::ids::AgentRuntimeId::new(identity.clone(), Generation::new(0));
            let session = meerkat_core::types::SessionId::new();
            apply_seeded_member_addressability(
                &mut recovered,
                &identity,
                &runtime_id,
                crate::ids::FenceToken::new(1),
                &ProfileName::from("worker"),
                crate::MobRuntimeMode::TurnDriven,
                false,
                "test_recover_member",
            )
            .expect("recover the member");
            // Each member's durable endpoint, recovered from its spawn as a
            // replay recovers it. A member the boot plan wakes without one is
            // owed its endpoint, and its wake closes Live only once the
            // endpoint is registered.
            let mut pubkey = [0_u8; 32];
            pubkey[0] = index as u8 + 1;
            pubkey[31] = pubkey[0].wrapping_mul(7);
            let name = format!("restore-mob/worker/{identity}");
            let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
                name.clone(),
                PeerId::from_ed25519_pubkey(&pubkey).to_string(),
                pubkey,
                format!("inproc://{name}"),
            )
            .expect("the member's durable endpoint");
            apply_seeded_mob_signal(
                &mut recovered,
                mob_dsl::MobMachineSignal::RecoverSpawnedMemberPeerEndpoint {
                    agent_identity: mob_dsl::AgentIdentity::from_domain(&identity),
                    agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&runtime_id),
                    fence_token: mob_dsl::FenceToken::from_domain(crate::ids::FenceToken::new(1)),
                    generation: mob_dsl::Generation::from_domain(Generation::new(0)),
                    peer_endpoint: mob_dsl::MemberPeerEndpoint::from(&endpoint),
                },
                "test_recover_member_peer_endpoint",
            )
            .expect("recover the member's durable endpoint");
            apply_seeded_member_session_binding(
                &mut recovered,
                &identity,
                &runtime_id,
                &session,
                "test_recover_member_session",
            )
            .expect("recover the member's session binding");
            restored_onto.insert(
                identity.clone(),
                if index % 2 == 0 {
                    session.clone()
                } else {
                    meerkat_core::types::SessionId::new()
                },
            );
            events.push(MobEvent {
                cursor: index + 1,
                timestamp: Utc::now(),
                mob_id: MobId::from("restore-mob"),
                kind: MobEventKind::MemberSpawned(
                    MemberSpawnedEvent::new(
                        identity.clone(),
                        Generation::new(0),
                        crate::ids::FenceToken::new(1),
                        runtime_id,
                        ProfileName::from("worker"),
                    )
                    .with_bridge_member_ref(Some(
                        crate::event::MemberRef::from_bridge_session_id(session),
                    )),
                ),
            });
        }
        let entries = Roster::project(&events).list().cloned().collect::<Vec<_>>();
        assert_eq!(entries.len(), 6, "{entries:?}");
        let plan = super::super::boot_plan::apply_boot_materialization_plan(
            &mut recovered,
            &residency,
            &super::super::boot_plan::BootObligations::none(),
            &BTreeSet::new(),
            "test_plan_boot_materialization",
        )
        .expect("plan the boot materialization");
        assert_eq!(
            plan.materialize.len(),
            6,
            "the eager plan wakes every member"
        );
        let bound = |entry: &RosterEntry| {
            entry
                .member_ref
                .bridge_session_id()
                .cloned()
                .expect("a session-bound member")
        };
        // The open attempt resolves bound, then (readiness settled) Live.
        let resolve_revival = |authority: &mut mob_dsl::MobMachineAuthority,
                               entry: &RosterEntry| {
            let identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
            let attempt = open_member_wake_attempt(authority.state(), &identity)?;
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::ResolveMemberRevivalBound {
                    agent_identity: identity.clone(),
                    attempt,
                },
                "resume_resolve_member_materialization_bound",
            )?;
            apply_seeded_mob_signal(
                authority,
                mob_dsl::MobMachineSignal::ResolveMemberRevivalSucceeded {
                    agent_identity: identity,
                    attempt,
                },
                "resume_resolve_member_materialization_ready",
            )
        };

        // The serial restore: each member's turn authorizes its profile on
        // the authority, forks it for the provision, replaces the authority
        // with the fork, then binds the restored session.
        let mut serial = recovered.fork();
        for entry in &entries {
            authorize_spawn_profile_material(
                &mut serial,
                &entry.agent_identity,
                &entry.role,
                &profile,
                None,
                RESUME_EXISTING_MEMBER_PROFILE_AUTHORITY,
            )
            .expect("serial profile authority");
            let mut provision =
                mob_dsl::MobMachineAuthority::recover_from_state(serial.state().clone())
                    .expect("serial provision authority");
            authorize_seeded_session_provision_operation_owner(
                &mut provision,
                &entry.agent_identity,
                &entry.agent_runtime_id,
                &bound(entry),
                "resume_existing_member_session_provision_owner",
            )
            .expect("serial provision owner");
            authorize_durable_member_restoration(&mut provision, entry, false)
                .expect("serial restoration");
            serial = provision;
            apply_seeded_member_session_binding(
                &mut serial,
                &entry.agent_identity,
                &entry.agent_runtime_id,
                &restored_onto[&entry.agent_identity],
                "resume_recovered_member_session_binding",
            )
            .expect("serial session binding");
            resolve_revival(&mut serial, entry).expect("serial revival");
        }

        // The parallel restore: each member's provision is admitted on its
        // own fork of the recovered authority, last member first ...
        for entry in entries.iter().rev() {
            let mut own = recovered.fork();
            authorize_spawn_profile_material(
                &mut own,
                &entry.agent_identity,
                &entry.role,
                &profile,
                None,
                RESUME_EXISTING_MEMBER_PROFILE_AUTHORITY,
            )
            .expect("own profile authority");
            authorize_seeded_session_provision_operation_owner(
                &mut own,
                &entry.agent_identity,
                &entry.agent_runtime_id,
                &bound(entry),
                "resume_existing_member_session_provision_owner",
            )
            .expect("own provision owner");
            authorize_durable_member_restoration(&mut own, entry, false).expect("own restoration");
        }
        // ... and its turn applies the same inputs to the mob's authority,
        // in roster order.
        let mut parallel = recovered.fork();
        for entry in &entries {
            authorize_spawn_profile_material(
                &mut parallel,
                &entry.agent_identity,
                &entry.role,
                &profile,
                None,
                RESUME_EXISTING_MEMBER_PROFILE_AUTHORITY,
            )
            .expect("turn profile authority");
            member_restore_reapplied(
                entry,
                authorize_seeded_session_provision_operation_owner(
                    &mut parallel,
                    &entry.agent_identity,
                    &entry.agent_runtime_id,
                    &bound(entry),
                    "resume_existing_member_session_provision_owner",
                ),
            )
            .expect("turn provision owner");
            member_restore_reapplied(
                entry,
                authorize_durable_member_restoration(&mut parallel, entry, false),
            )
            .expect("turn restoration");
            apply_seeded_member_session_binding(
                &mut parallel,
                &entry.agent_identity,
                &entry.agent_runtime_id,
                &restored_onto[&entry.agent_identity],
                "resume_recovered_member_session_binding",
            )
            .expect("turn session binding");
            resolve_revival(&mut parallel, entry).expect("turn revival");
        }

        assert_eq!(parallel.state(), serial.state());
        assert_eq!(
            serial.state().topology_epoch,
            recovered.state().topology_epoch + 3,
            "each of the three members restored onto another session advanced the epoch"
        );
    }

    #[cfg(feature = "runtime-adapter")]
    mod cold_runtime_restoration {
        use super::*;

        fn authorized_revival(
            session_id: &meerkat_core::SessionId,
        ) -> (mob_dsl::MobMachineAuthority, AgentIdentity) {
            let identity = AgentIdentity::from("cold-member");
            let runtime_id = crate::ids::AgentRuntimeId::new(identity.clone(), Generation::new(0));
            let mut authority = mob_dsl::MobMachineAuthority::new();
            let residency = super::super::super::boot_plan::MemberResidencyConfig {
                restore_policy: super::super::super::MemberRestorePolicy::Eager,
                ..super::super::super::boot_plan::MemberResidencyConfig::default()
            };
            super::super::super::boot_plan::seed_member_residency(
                &mut authority,
                &residency,
                "test_seed_member_residency",
            )
            .expect("seed the member residency");
            apply_seeded_member_addressability(
                &mut authority,
                &identity,
                &runtime_id,
                crate::ids::FenceToken::new(7),
                &ProfileName::from("worker"),
                crate::MobRuntimeMode::TurnDriven,
                false,
                "test_recover_member",
            )
            .expect("recover member");
            apply_seeded_member_session_binding(
                &mut authority,
                &identity,
                &runtime_id,
                session_id,
                "test_recover_member_session",
            )
            .expect("recover session binding");
            // The cold durable member is planned for materialization: Waking
            // with the attempt its restoration resolves.
            let plan = super::super::super::boot_plan::apply_boot_materialization_plan(
                &mut authority,
                &residency,
                &super::super::super::boot_plan::BootObligations::none(),
                &BTreeSet::new(),
                "test_plan_cold_member",
            )
            .expect("authorize revival");
            assert!(plan.materialize.contains(&identity));
            (authority, identity)
        }

        #[tokio::test]
        async fn missing_registration_refuses_without_creating_runtime_authority() {
            let session_id = meerkat_core::SessionId::new();
            let (mut authority, identity) = authorized_revival(&session_id);
            let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let error = resolve_seeded_member_runtime_restoration(
                &mut authority,
                &identity,
                &super::super::composition::binding_for_actor(
                    &Some(runtime.clone()),
                    mpsc::channel(MOB_COMMAND_CHANNEL_CAPACITY).0,
                    crate::runtime::work_guard::WorkGuardCounter::new(),
                )
                .0,
            )
            .await
            .expect_err("restoration must not synthesize missing local resources");
            assert!(error.to_string().contains("refused routed input"));
            assert!(
                runtime
                    .live_webrtc_runtime_binding(&session_id)
                    .await
                    .is_err()
            );
            assert!(
                runtime
                    .current_executor_attachment_witness(&session_id)
                    .await
                    .is_none(),
                "placement recovery is not an alternate executor attachment owner"
            );
        }

        #[tokio::test]
        async fn conflicting_binding_refuses_without_replacing_current_incarnation() {
            let session_id = meerkat_core::SessionId::new();
            let (mut authority, identity) = authorized_revival(&session_id);
            let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            runtime
                .prepare_bindings(session_id.clone())
                .await
                .expect("bind a different session-owned incarnation");
            let before = runtime
                .live_webrtc_runtime_binding(&session_id)
                .await
                .expect("current binding")
                .expect("current tuple");
            let error = resolve_seeded_member_runtime_restoration(
                &mut authority,
                &identity,
                &super::super::composition::binding_for_actor(
                    &Some(runtime.clone()),
                    mpsc::channel(MOB_COMMAND_CHANNEL_CAPACITY).0,
                    crate::runtime::work_guard::WorkGuardCounter::new(),
                )
                .0,
            )
            .await
            .expect_err("restoration must not overwrite a conflicting placement");
            assert!(error.to_string().contains("refused routed input"));
            let after = runtime
                .live_webrtc_runtime_binding(&session_id)
                .await
                .expect("binding after refusal")
                .expect("original tuple survives");
            assert_eq!(after.generation, before.generation);
            assert_eq!(after.fence, before.fence);
        }

        #[tokio::test]
        async fn unclassified_restoration_refuses_without_binding() {
            let session_id = meerkat_core::SessionId::new();
            let runtime = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
            let mut authority = mob_dsl::MobMachineAuthority::new();
            resolve_seeded_member_runtime_restoration(
                &mut authority,
                &AgentIdentity::from("unknown"),
                &super::super::composition::binding_for_actor(
                    &Some(runtime.clone()),
                    mpsc::channel(MOB_COMMAND_CHANNEL_CAPACITY).0,
                    crate::runtime::work_guard::WorkGuardCounter::new(),
                )
                .0,
            )
            .await
            .expect_err("a successful actor build cannot mint mob revival authority");
            assert!(
                runtime
                    .live_webrtc_runtime_binding(&session_id)
                    .await
                    .is_err()
            );
        }
    }

    fn member_session_metadata(
        mob_id: &str,
        role: &str,
        member: &str,
    ) -> meerkat_core::SessionMetadata {
        meerkat_core::SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "test-model".to_string(),
            max_tokens: 1024,
            structured_output_retries: 0,
            provider: meerkat_core::Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some(format!("{mob_id}/{role}/{member}")),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: mob_id.to_string(),
                role: role.to_string(),
                member: member.to_string(),
            }),
        }
    }

    #[test]
    fn persisted_member_selector_ranks_current_role_before_declared_predecessor() {
        let mob_id = MobId::from("example");
        let current_role = ProfileName::from("automation");
        let predecessor_role = ProfileName::from("domain");
        let member = AgentIdentity::from("mk--rt_cdomain_cautomation_c0");
        let current_comms = "example/automation/mk--rt_cdomain_cautomation_c0";
        let predecessor_comms = "example/domain/mk--rt_cdomain_cautomation_c0";
        let current =
            member_session_metadata(mob_id.as_str(), current_role.as_str(), member.as_str());
        let predecessor =
            member_session_metadata(mob_id.as_str(), predecessor_role.as_str(), member.as_str());
        let unrelated = member_session_metadata("other-mob", "domain", member.as_str());

        assert_eq!(
            persisted_session_member_match_rank(
                Some(&current),
                &mob_id,
                &current_role,
                &member,
                current_comms,
                Some(&predecessor_role),
                Some(predecessor_comms),
            ),
            Some(2),
            "a current-role row must outrank even a newer predecessor row"
        );
        assert_eq!(
            persisted_session_member_match_rank(
                Some(&predecessor),
                &mob_id,
                &current_role,
                &member,
                current_comms,
                Some(&predecessor_role),
                Some(predecessor_comms),
            ),
            Some(1)
        );
        assert_eq!(
            persisted_session_member_match_rank(
                Some(&predecessor),
                &mob_id,
                &current_role,
                &member,
                current_comms,
                None,
                None,
            ),
            None,
            "a predecessor row is invisible without the exact one-shot declaration"
        );
        assert_eq!(
            persisted_session_member_match_rank(
                Some(&unrelated),
                &mob_id,
                &current_role,
                &member,
                current_comms,
                Some(&predecessor_role),
                Some(predecessor_comms),
            ),
            None,
            "mob and member identity never migrate"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    struct NoAcceptorMaterial;

    #[cfg(not(target_arch = "wasm32"))]
    #[async_trait::async_trait]
    impl LocalMemberAcceptorMaterialSource for NoAcceptorMaterial {
        async fn registration_for(
            &self,
            _session_id: &SessionId,
        ) -> Option<MemberAcceptorRegistration> {
            None
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn acceptor_registration(keypair: Arc<meerkat_comms::Keypair>) -> MemberAcceptorRegistration {
        let (_inbox, inbox_sender) = meerkat_comms::Inbox::new_transport_only();
        MemberAcceptorRegistration {
            pubkey: keypair.public_key(),
            keypair,
            inbox_sender,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn process_acceptor_is_shared_and_registration_cleanup_is_exact() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let sibling = config.clone();
        assert!(Arc::ptr_eq(&config.shared, &sibling.shared));

        let durable_key = Arc::new(meerkat_comms::Keypair::generate());
        let old = config
            .register(
                "mob-a/member/session".to_string(),
                acceptor_registration(Arc::clone(&durable_key)),
            )
            .await
            .expect("first registration");
        let replacement = sibling
            .register(
                "mob-a/member/session".to_string(),
                acceptor_registration(Arc::clone(&durable_key)),
            )
            .await
            .expect("same logical owner replaces its inbox");
        assert_eq!(old.advertised_address, replacement.advertised_address);

        config.remove(&old).await.expect("stale cleanup is a no-op");
        {
            let live = config.shared.live.lock().await;
            let current = live
                .as_ref()
                .expect("shared listener remains live")
                .leases
                .get(&replacement.key)
                .expect("replacement registration remains");
            assert!(Arc::ptr_eq(&current.token, &replacement.token));
        }

        let conflict = config
            .register(
                "mob-b/other/session".to_string(),
                acceptor_registration(durable_key),
            )
            .await
            .expect_err("a different logical owner cannot claim the same key");
        assert!(conflict.to_string().contains("different mob member"));

        config
            .remove(&replacement)
            .await
            .expect("exact replacement cleanup");
        let live = config.shared.live.lock().await;
        assert!(
            !live
                .as_ref()
                .expect("listener remains process-owned")
                .leases
                .contains_key(&replacement.key)
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn supervisor_bridge_uses_shared_process_ingress_and_rotates_exactly() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let current = crate::store::SupervisorAuthorityRecord::generate(
            super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
        );
        let mut next = crate::store::SupervisorAuthorityRecord::generate(
            super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
        );
        next.epoch = current.epoch + 1;
        let bridge = Arc::new(
            super::supervisor_bridge::MobSupervisorBridge::new_with_controlling_acceptor(
                &MobId::from(format!("shared-supervisor-{}", uuid::Uuid::new_v4())),
                current,
                None,
                Some(config.clone()),
            )
            .await
            .expect("shared-ingress supervisor bridge"),
        );

        assert!(
            bridge
                .runtime()
                .await
                .bound_tcp_listener_address()
                .is_none(),
            "shared mode must not bind a second private supervisor listener"
        );
        let before = bridge
            .routable_supervisor_spec()
            .await
            .expect("shared routable supervisor descriptor");
        assert_eq!(
            before.address.transport(),
            meerkat_core::comms::PeerTransport::Tcp
        );
        tokio::net::TcpStream::connect(before.address.endpoint())
            .await
            .expect("shared supervisor endpoint must already accept TCP before member wiring");
        let before_key = meerkat_comms::PubKey::new(before.pubkey).to_pubkey_string();
        {
            let live = config.shared.live.lock().await;
            let live = live.as_ref().expect("shared listener is live");
            assert_eq!(live.leases.len(), 1);
            assert!(live.leases.contains_key(&before_key));
        }

        bridge.rotate(next).await.expect("supervisor rotation");
        let after = bridge
            .routable_supervisor_spec()
            .await
            .expect("rotated shared supervisor descriptor");
        let after_key = meerkat_comms::PubKey::new(after.pubkey).to_pubkey_string();
        assert_eq!(after.address, before.address);
        assert_ne!(after_key, before_key);
        {
            let live = config.shared.live.lock().await;
            let live = live.as_ref().expect("shared listener remains live");
            assert_eq!(live.leases.len(), 1);
            assert!(!live.leases.contains_key(&before_key));
            assert!(live.leases.contains_key(&after_key));
        }

        bridge.shutdown().await;
        let live = config.shared.live.lock().await;
        assert!(
            live.as_ref()
                .expect("process listener remains config-owned")
                .leases
                .is_empty(),
            "bridge shutdown must compare-remove its exact supervisor lease"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sibling_supervisors_share_one_process_listener_and_shutdown_independently() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let bridge_a =
            super::supervisor_bridge::MobSupervisorBridge::new_with_controlling_acceptor(
                &MobId::from(format!("shared-supervisor-a-{}", uuid::Uuid::new_v4())),
                crate::store::SupervisorAuthorityRecord::generate(
                    super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
                ),
                None,
                Some(config.clone()),
            )
            .await
            .expect("first shared supervisor");
        let bridge_b =
            super::supervisor_bridge::MobSupervisorBridge::new_with_controlling_acceptor(
                &MobId::from(format!("shared-supervisor-b-{}", uuid::Uuid::new_v4())),
                crate::store::SupervisorAuthorityRecord::generate(
                    super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
                ),
                None,
                Some(config.clone()),
            )
            .await
            .expect("second shared supervisor");
        let spec_a = bridge_a
            .routable_supervisor_spec()
            .await
            .expect("first shared descriptor");
        let spec_b = bridge_b
            .routable_supervisor_spec()
            .await
            .expect("second shared descriptor");
        assert_eq!(spec_a.address, spec_b.address);
        assert_ne!(spec_a.pubkey, spec_b.pubkey);
        assert_eq!(
            config
                .shared
                .live
                .lock()
                .await
                .as_ref()
                .expect("shared listener")
                .leases
                .len(),
            2
        );

        bridge_a.shutdown().await;
        assert_eq!(
            config
                .shared
                .live
                .lock()
                .await
                .as_ref()
                .expect("shared listener")
                .leases
                .len(),
            1,
            "stopping one mob must preserve its sibling's supervisor ingress"
        );
        tokio::net::TcpStream::connect(spec_b.address.endpoint())
            .await
            .expect("sibling supervisor endpoint remains reachable");

        bridge_b.shutdown().await;
        assert!(
            config
                .shared
                .live
                .lock()
                .await
                .as_ref()
                .expect("shared listener")
                .leases
                .is_empty()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn supervisor_endpoint_config_conflicts_with_process_ingress() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let error = super::supervisor_bridge::MobSupervisorBridge::new_with_controlling_acceptor(
            &MobId::from(format!("conflicting-supervisor-{}", uuid::Uuid::new_v4())),
            crate::store::SupervisorAuthorityRecord::generate(
                super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
            ),
            Some(crate::definition::SupervisorBridgeEndpointConfig::default()),
            Some(config),
        )
        .await
        .err()
        .expect("two supervisor TCP ingress owners must fail closed");
        assert!(error.to_string().contains("single TCP listener"));
    }

    #[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn builder_preflights_supervisor_ingress_conflict_before_persistent_creation() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let events = Arc::new(InMemoryMobEventStore::new());
        let runs = Arc::new(InMemoryMobRunStore::new());
        let specs = Arc::new(InMemoryMobSpecStore::new());
        let metadata = Arc::new(InMemoryMobRuntimeMetadataStore::new());
        let storage = MobStorage::custom_with_runtime_metadata(
            events.clone(),
            runs,
            specs.clone(),
            metadata.clone(),
            Arc::new(crate::store::InMemoryMobIdentityStore::new()),
            Arc::new(crate::store::InMemoryMobIdentityStatusStore::new()),
        );
        let mob_id = MobId::from(format!("builder-ingress-conflict-{}", uuid::Uuid::new_v4()));
        let mut definition = MobDefinition::explicit(mob_id.clone());
        definition.backend.external = Some(crate::definition::ExternalBackendConfig {
            address_base: "tcp://external.invalid".to_string(),
            supervisor_bridge: Some(crate::definition::SupervisorBridgeEndpointConfig::default()),
        });

        let error = MobBuilder::new(definition, storage)
            .with_controlling_acceptor(config.clone())
            .create()
            .await
            .err()
            .expect("conflicting ingress authorities must fail before builder writes");
        assert!(error.to_string().contains("single TCP listener"));
        assert!(
            events.replay_all().await.expect("event replay").is_empty(),
            "failed composition must not append MobCreated"
        );
        assert_eq!(
            specs.get_spec(&mob_id).await.expect("spec lookup"),
            None,
            "failed composition must not persist the definition"
        );
        assert_eq!(
            metadata
                .load_supervisor_authority(&mob_id)
                .await
                .expect("authority lookup"),
            None,
            "failed composition must not mint supervisor authority metadata"
        );
        assert_eq!(config.registration_count_for_test().await, 0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn builder_startup_error_unwinds_shared_supervisor_durable_lease() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let bridge = Arc::new(
            super::supervisor_bridge::MobSupervisorBridge::new_with_controlling_acceptor(
                &MobId::from(format!("builder-startup-unwind-{}", uuid::Uuid::new_v4())),
                crate::store::SupervisorAuthorityRecord::generate(
                    super::bridge_protocol::SUPERVISOR_BRIDGE_PROTOCOL_VERSION,
                ),
                None,
                Some(config.clone()),
            )
            .await
            .expect("startup bridge should install its durable lease"),
        );
        assert_eq!(config.registration_count_for_test().await, 1);
        let guard = SupervisorBridgeStartupGuard::new(bridge);
        let result: Result<(), MobError> = guard
            .settle(Err(MobError::Internal(
                "fault-injected builder startup failure".to_string(),
            )))
            .await;
        assert!(result.is_err());
        assert_eq!(
            config.registration_count_for_test().await,
            0,
            "builder startup failure must synchronously unwind its durable ingress lease"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn actor_registration_refreshes_same_durable_key_to_current_inbox() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let mut actor_state = super::actor::ControllingAcceptorState::new(config.clone());
        let durable_key = Arc::new(meerkat_comms::Keypair::generate());
        let key = durable_key.public_key().to_pubkey_string();

        actor_state
            .refresh_registration(
                "mob-a/member/session".to_string(),
                acceptor_registration(Arc::clone(&durable_key)),
            )
            .await
            .expect("initial actor publication");
        let first = actor_state
            .registration_token(&key)
            .expect("first actor lease");

        actor_state
            .refresh_registration(
                "mob-a/member/session".to_string(),
                acceptor_registration(durable_key),
            )
            .await
            .expect("revived inbox publication");
        let current = actor_state
            .registration_token(&key)
            .expect("replacement actor lease");
        assert!(
            !Arc::ptr_eq(&first, &current),
            "same durable key must mint a fresh lease for the revived inbox"
        );
        let live = config.shared.live.lock().await;
        let shared = live
            .as_ref()
            .expect("shared listener")
            .leases
            .get(&key)
            .expect("shared current lease");
        assert!(Arc::ptr_eq(&shared.token, &current));
        drop(live);

        actor_state.shutdown().await;
        let live = config.shared.live.lock().await;
        assert!(
            !live
                .as_ref()
                .expect("listener remains process-owned")
                .leases
                .contains_key(&key)
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn actor_registration_rotation_removes_old_key_and_preserves_replacement() {
        let config = ControllingAcceptorConfig::new(
            "127.0.0.1:0".parse().expect("loopback address"),
            None,
            Arc::new(NoAcceptorMaterial),
        );
        let mut actor_state = super::actor::ControllingAcceptorState::new(config.clone());
        let old_key = Arc::new(meerkat_comms::Keypair::generate());
        let replacement_key = Arc::new(meerkat_comms::Keypair::generate());
        let old_pubkey = old_key.public_key();
        let replacement_pubkey = replacement_key.public_key();
        let old_key_string = old_pubkey.to_pubkey_string();
        let replacement_key_string = replacement_pubkey.to_pubkey_string();

        actor_state
            .refresh_registration(
                "mob-a/member/old-session".to_string(),
                acceptor_registration(old_key),
            )
            .await
            .expect("old incarnation publication");
        actor_state
            .remove_registration(&old_pubkey)
            .await
            .expect("old incarnation cleanup");
        actor_state
            .refresh_registration(
                "mob-a/member/replacement-session".to_string(),
                acceptor_registration(replacement_key),
            )
            .await
            .expect("replacement incarnation publication");
        let replacement_token = actor_state
            .registration_token(&replacement_key_string)
            .expect("replacement actor lease");

        actor_state
            .remove_registration(&old_pubkey)
            .await
            .expect("repeated old cleanup is a no-op");
        let live = config.shared.live.lock().await;
        let leases = &live.as_ref().expect("shared listener remains live").leases;
        assert!(!leases.contains_key(&old_key_string));
        let replacement = leases
            .get(&replacement_key_string)
            .expect("replacement registration remains");
        assert!(Arc::ptr_eq(&replacement.token, &replacement_token));
        drop(live);

        actor_state.shutdown().await;
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn placed_orchestrator_resume_notification_remote_failures_are_non_gating() {
        let member_id = AgentIdentity::from("remote-orchestrator");
        let non_gating = [
            MobError::CommsError(SendError::PeerNotFound("remote-orchestrator".to_string())),
            MobError::CommsError(SendError::PeerOffline),
            MobError::CommsError(SendError::Transport("connection reset".to_string())),
            MobError::BridgeRequestTimedOut {
                request_envelope_id: "resume-notification".to_string(),
                timeout_ms: 5_000,
            },
            MobError::BridgeCommandRejected {
                cause: super::super::bridge_protocol::BridgeRejectionCause::StaleFence,
                reason: "controller has not re-probed the restarted host yet".to_string(),
            },
            MobError::BridgeDeliveryRejected {
                cause: Box::new(
                    super::super::bridge_protocol::BridgeDeliveryRejectionCause::Internal {
                        detail: "remote runtime refused an informational turn".to_string(),
                    },
                ),
                reason: "remote terminal response".to_string(),
            },
        ];
        for error in non_gating {
            assert!(
                settle_placed_orchestrator_resume_notification(&member_id, Err(error)).is_ok(),
                "typed remote notification unavailability must not abort cold resume"
            );
        }
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn placed_orchestrator_resume_notification_keeps_authority_failures_gating() {
        let member_id = AgentIdentity::from("remote-orchestrator");
        let gating = [
            MobError::Internal("malformed recovered placement".to_string()),
            MobError::StorageError(Box::new(std::io::Error::other(
                "persisted authority could not be read",
            ))),
            MobError::ExternalMemberCleanupUncertain {
                reason: "recipient trust rollback was not certified".to_string(),
            },
            MobError::SupervisorRotationIncomplete {
                previous_epoch: 1,
                attempted_epoch: 2,
                attempted_public_peer_id: "replacement-supervisor".to_string(),
                rotated_peer_count: 1,
                rollback_succeeded: false,
                pending_authority_recorded: true,
                rollback_error: None,
                reason: "rotation is pending".to_string(),
            },
            MobError::CommsError(SendError::Internal(
                "local comms invariant failure".to_string(),
            )),
            MobError::CommsError(SendError::AdmissionDropped {
                reason: meerkat_core::comms::AdmissionDropReason::UntrustedSender,
            }),
        ];
        for error in gating {
            assert!(
                settle_placed_orchestrator_resume_notification(&member_id, Err(error)).is_err(),
                "authority, cleanup, and invariant failures must still abort cold resume"
            );
        }
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn placed_kickoff_cold_recovery_uses_scoped_turn_keys() {
        let input_id = uuid::Uuid::new_v4().to_string();
        let base = crate::event::PlacedKickoffObligationEvent {
            agent_identity: AgentIdentity::from("worker-a"),
            host_id: "host-a".to_string(),
            host_binding_generation: 3,
            member_session_id: "session-a".to_string(),
            generation: Generation::new(2),
            fence_token: FenceToken::new(7),
            input_id: input_id.clone(),
            objective_id: meerkat_core::interaction::ObjectiveId::new(),
        };
        let mut other_scope = base.clone();
        other_scope.agent_identity = AgentIdentity::from("worker-b");
        assert_ne!(
            PlacedKickoffTurnKey::from(&base),
            PlacedKickoffTurnKey::from(&other_scope),
            "the same UUID in another member/host/incarnation scope is unrelated"
        );

        let mut conflicting_custody = base.clone();
        conflicting_custody.objective_id = meerkat_core::interaction::ObjectiveId::new();
        assert_eq!(
            PlacedKickoffTurnKey::from(&base),
            PlacedKickoffTurnKey::from(&conflicting_custody),
            "objective/session/binding differences remain corruption within one TurnKey"
        );
        assert_ne!(
            PlacedKickoffRecoveryKey::from_event(&base),
            PlacedKickoffRecoveryKey::from_event(&conflicting_custody)
        );
    }

    fn placed_spawned_event(
        mob_id: &MobId,
        cursor: u64,
        identity: &AgentIdentity,
        generation: Generation,
        fence_token: FenceToken,
        placed_spawn_id: &crate::ids::PlacedSpawnId,
    ) -> MobEvent {
        let mut spawned = MemberSpawnedEvent::new(
            identity.clone(),
            generation,
            fence_token,
            AgentRuntimeId::new(identity.clone(), generation),
            ProfileName::from("worker"),
        );
        spawned.runtime_mode = crate::MobRuntimeMode::TurnDriven;
        spawned = spawned
            .with_bridge_member_ref(Some(crate::event::MemberRef::from_bridge_session_id(
                meerkat_core::SessionId::new(),
            )))
            .with_placed_spawn_id(Some(placed_spawn_id.clone()));
        MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: mob_id.clone(),
            kind: MobEventKind::MemberSpawned(spawned),
        }
    }

    fn test_portable_member_spec(
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> meerkat_contracts::wire::PortableMemberSpec {
        use meerkat_contracts::wire::{
            PortableDefinitionExtract, PortableMemberSpec, PortableProfile, PortableSpawnOverlay,
            PortableSystemPrompt, PortableToolConfig, WireMobRuntimeMode,
            WireSpawnContinuityIntent,
        };

        PortableMemberSpec {
            mob_id: mob_id.as_str().to_string(),
            profile_name: "worker".to_string(),
            agent_identity: identity.as_str().to_string(),
            profile: PortableProfile {
                model_fallback: None,
                model: "test-model".to_string(),
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: Vec::new(),
                tools: PortableToolConfig::default(),
                peer_description: String::new(),
                external_addressable: true,
                runtime_mode: WireMobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            },
            definition_extract: PortableDefinitionExtract {
                profile_names: vec!["worker".to_string()],
                ..PortableDefinitionExtract::default()
            },
            overlay: PortableSpawnOverlay {
                context: None,
                labels: None,
                additional_instructions: None,
                system_prompt: PortableSystemPrompt::Disable,
                tool_access_policy: None,
                tool_category_overrides: meerkat_core::ToolCategoryOverrides::default(),
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                mob_tool_authority_context: None,
                auth_binding: None,
                budget_limits: None,
                runtime_mode: WireMobRuntimeMode::TurnDriven,
                continuity_intent: WireSpawnContinuityIntent::default(),
            },
            required_env_keys: Vec::new(),
        }
    }

    fn test_placed_carrier(
        mob_id: &MobId,
        identity: &AgentIdentity,
        generation: Generation,
        fence_token: FenceToken,
        spawn_id: crate::ids::PlacedSpawnId,
        committed: bool,
    ) -> crate::store::MobPlacedSpawnCarrierRecord {
        let host_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&[9; 32]);
        let spec = test_portable_member_spec(mob_id, identity);
        let spec_digest = meerkat_contracts::wire::portable_member_spec_digest(&spec)
            .expect("canonical portable spec digest");
        let mut record = crate::store::MobPlacedSpawnCarrierRecord::pending(
            spawn_id,
            identity.as_str().to_string(),
            generation.get(),
            fence_token.get(),
            meerkat_core::ops::OperationId::new(),
            meerkat_core::SessionId::new(),
            host_id,
            1,
            spec_digest,
            spec,
            None,
            false,
            false,
        );
        if committed {
            let signing_key = [3; 32];
            let peer_id =
                meerkat_core::comms::PeerId::from_ed25519_pubkey(&signing_key).to_string();
            let name =
                meerkat_core::MemberCommsName::new(mob_id.as_str(), "worker", identity.as_str())
                    .expect("canonical member comms name")
                    .to_string();
            record.phase = crate::store::PlacedSpawnCarrierPhase::Committed(
                crate::store::PlacedSpawnCommitRecord {
                    member_session_id: meerkat_core::SessionId::new(),
                    member_peer_endpoint: mob_dsl::MemberPeerEndpoint::new(
                        mob_dsl::PeerName(name),
                        mob_dsl::PeerId(peer_id),
                        mob_dsl::PeerAddress("tcp://127.0.0.1:4711".to_string()),
                        mob_dsl::PeerSigningKey(signing_key),
                    ),
                    ack_engine_version: "placed-recovery-test-engine".to_string(),
                    adopted_first_turn_started: false,
                },
            );
        }
        record
            .validate_for_mob(mob_id)
            .expect("valid test placed carrier");
        record
    }

    fn test_autonomous_placed_carrier(
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> crate::store::MobPlacedSpawnCarrierRecord {
        let mut record = test_placed_carrier(
            mob_id,
            identity,
            Generation::INITIAL,
            FenceToken::new(73),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        record.spec.profile.runtime_mode =
            meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost;
        record.spec.overlay.runtime_mode =
            meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost;
        record.kickoff_intent = Some(crate::store::MobPlacedKickoffIntent {
            input_id: uuid::Uuid::new_v4().to_string(),
            objective_id: meerkat_core::interaction::ObjectiveId::new(),
            prompt: meerkat_core::types::ContentInput::Text("durable kickoff".to_string()),
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            injected_context: Vec::new(),
        });
        record.spec_digest = meerkat_contracts::wire::portable_member_spec_digest(&record.spec)
            .expect("autonomous carrier digest");
        record
            .validate_for_mob(mob_id)
            .expect("valid autonomous placed carrier");
        record
    }

    /// The kickoff waiver is written only when it waives, so every other
    /// commit record keeps its bytes; a waiver round-trips; and only an
    /// autonomous carrier may carry one.
    #[test]
    fn a_placed_commit_record_waives_only_an_autonomous_kickoff() {
        let mob_id = MobId::from("placed-waiver-shape");
        let identity = AgentIdentity::from("placed-worker");
        let record = test_autonomous_placed_carrier(&mob_id, &identity);
        let crate::store::PlacedSpawnCarrierPhase::Committed(commit) = &record.phase else {
            panic!("the autonomous test carrier is committed");
        };
        let unwaived = serde_json::to_value(commit).expect("encode commit record");
        assert!(
            unwaived.get("adopted_first_turn_started").is_none(),
            "a record without a waiver keeps its bytes"
        );

        let mut waived = record.clone();
        let crate::store::PlacedSpawnCarrierPhase::Committed(commit) = &mut waived.phase else {
            panic!("the autonomous test carrier is committed");
        };
        commit.adopted_first_turn_started = true;
        waived
            .validate_for_mob(&mob_id)
            .expect("an autonomous carrier may waive its kickoff");
        let encoded = serde_json::to_value(&waived).expect("encode waived carrier");
        assert_eq!(
            encoded["phase"]["commit"]["adopted_first_turn_started"],
            serde_json::json!(true)
        );
        let decoded: crate::store::MobPlacedSpawnCarrierRecord =
            serde_json::from_value(encoded).expect("decode waived carrier");
        assert_eq!(decoded, waived);

        let mut turn_driven = test_placed_carrier(
            &mob_id,
            &identity,
            Generation::INITIAL,
            FenceToken::new(73),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        let crate::store::PlacedSpawnCarrierPhase::Committed(commit) = &mut turn_driven.phase
        else {
            panic!("the test carrier is committed");
        };
        commit.adopted_first_turn_started = true;
        let error = turn_driven
            .validate_for_mob(&mob_id)
            .expect_err("a carrier that is not autonomous may not waive a kickoff");
        assert!(error.to_string().contains("not autonomous"), "got {error}");
    }

    fn test_current_carrier_plan(
        record: &crate::store::MobPlacedSpawnCarrierRecord,
    ) -> PlacedCarrierRecoveryPlan {
        PlacedCarrierRecoveryPlan {
            entries: vec![PlacedCarrierRecoveryEntry {
                record: record.clone(),
                disposition: PlacedCarrierRecoveryDisposition::CommittedCurrent,
                identity_entry: None,
                instruction_lineage_root: None,
            }],
            current_committed_event_keys: BTreeSet::from([(
                record.agent_identity.clone(),
                record.generation,
                record.spawn_id.clone(),
            )]),
            next_carrier_fence_token: record.fence_token + 1,
        }
    }

    fn test_authority_for_current_carrier(
        record: &crate::store::MobPlacedSpawnCarrierRecord,
        plan: &PlacedCarrierRecoveryPlan,
    ) -> mob_dsl::MobMachineAuthority {
        test_authority_for_current_carrier_at_host_generation(
            record,
            plan,
            record.host_binding_generation,
        )
    }

    fn test_authority_for_current_carrier_at_host_generation(
        record: &crate::store::MobPlacedSpawnCarrierRecord,
        plan: &PlacedCarrierRecoveryPlan,
        current_host_binding_generation: u64,
    ) -> mob_dsl::MobMachineAuthority {
        let mut authority = seed_mob_authority();
        authority
            .apply_signal(mob_dsl::MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: mob_dsl::SessionId(
                    record.operation_owner_session_id.to_string(),
                ),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover exact carrier owner");
        authority
            .apply_signal(mob_dsl::MobMachineSignal::RecoverHostBinding {
                host_id: mob_dsl::HostId(record.host_id.to_string()),
                pubkey: mob_dsl::PeerSigningKey([9; 32]),
                endpoint: mob_dsl::PeerAddress("tcp://host/kickoff-recovery".to_string()),
                epoch: 1,
                binding_generation: current_host_binding_generation,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "kickoff-recovery-test".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: false,
                mcp: false,
                resolvable_providers: BTreeSet::new(),
                approval_forwarding: false,
                live_endpoint: None,
            })
            .expect("recover exact carrier host");
        recover_current_committed_placed_carrier_signals(&mut authority, plan)
            .expect("recover current autonomous carrier");
        authority
    }

    fn exact_placed_spawned_event(
        mob_id: &MobId,
        cursor: u64,
        record: &crate::store::MobPlacedSpawnCarrierRecord,
    ) -> MobEvent {
        let repaired = repaired_placed_spawn_event(mob_id, record)
            .expect("committed carrier projects an exact spawn event");
        MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: mob_id.clone(),
            kind: repaired.kind,
        }
    }

    fn retired_event(
        mob_id: &MobId,
        cursor: u64,
        identity: &AgentIdentity,
        generation: Generation,
    ) -> MobEvent {
        MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: mob_id.clone(),
            kind: MobEventKind::MemberRetired {
                agent_identity: identity.clone(),
                generation,
                role: ProfileName::from("worker"),
                session_archived: false,
                facts: crate::event::MemberRetiredFacts::default(),
            },
        }
    }

    fn test_placed_kickoff_obligation(
        identity: &AgentIdentity,
    ) -> crate::event::PlacedKickoffObligationEvent {
        crate::event::PlacedKickoffObligationEvent {
            agent_identity: identity.clone(),
            host_id: meerkat_core::comms::PeerId::from_ed25519_pubkey(&[31; 32]).to_string(),
            host_binding_generation: 4,
            member_session_id: meerkat_core::SessionId::new().to_string(),
            generation: Generation::new(2),
            fence_token: FenceToken::new(7),
            input_id: uuid::Uuid::new_v4().to_string(),
            objective_id: meerkat_core::interaction::ObjectiveId::new(),
        }
    }

    fn test_event(mob_id: &MobId, cursor: u64, kind: MobEventKind) -> MobEvent {
        MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: mob_id.clone(),
            kind,
        }
    }

    fn test_remote_turn_obligation() -> crate::event::RemoteTurnObligationEvent {
        crate::event::RemoteTurnObligationEvent {
            agent_identity: AgentIdentity::from("placed-worker"),
            host_id: "host-a".to_string(),
            host_binding_generation: 3,
            member_session_id: "session-a".to_string(),
            generation: Generation::new(2),
            fence_token: FenceToken::new(7),
            dispatch_sequence: 11,
            input_id: uuid::Uuid::new_v4().to_string(),
            run_id: RunId::new(),
            step_id: StepId::from("remote-step"),
        }
    }

    #[test]
    fn finalized_remote_turn_recovery_does_not_require_privacy_rows() {
        let mob_id = MobId::from("remote-turn-finalized-recovery");
        let obligation = test_remote_turn_obligation();
        let target = AgentRuntimeId::new(obligation.agent_identity.clone(), obligation.generation);
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::RemoteTurnObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::StepTargetCompleted {
                    run_id: obligation.run_id.clone(),
                    step_id: obligation.step_id.clone(),
                    target,
                    output: Some(serde_json::json!({"answer": 42})),
                    remote_turn_obligation: Some(obligation.clone()),
                },
            ),
            test_event(
                &mob_id,
                3,
                MobEventKind::RemoteTurnOutcomeResolved {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                4,
                MobEventKind::RemoteTurnOutcomeAcknowledged { obligation },
            ),
        ];

        recover_remote_turn_outcome_custody(&mut seed_mob_authority(), &events, &[], &[])
            .expect("ACK is the durable privacy-cleanup proof after intent/receipt deletion");
    }

    #[test]
    fn nonfinal_remote_turn_terminal_still_requires_private_receipt() {
        let mob_id = MobId::from("remote-turn-unfinalized-recovery");
        let obligation = test_remote_turn_obligation();
        let target = AgentRuntimeId::new(obligation.agent_identity.clone(), obligation.generation);
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::RemoteTurnObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::StepTargetCompleted {
                    run_id: obligation.run_id.clone(),
                    step_id: obligation.step_id.clone(),
                    target,
                    output: Some(serde_json::json!({"answer": 42})),
                    remote_turn_obligation: Some(obligation),
                },
            ),
        ];

        let error =
            recover_remote_turn_outcome_custody(&mut seed_mob_authority(), &events, &[], &[])
                .expect_err("a nonfinal terminal without its private receipt must fail closed");
        assert!(error.to_string().contains("without its durable receipt"));
    }

    #[test]
    fn remote_turn_dispose_without_terminal_carrier_fails_closed() {
        let mob_id = MobId::from("remote-turn-impossible-dispose-chain");
        let obligation = test_remote_turn_obligation();
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::RemoteTurnObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::RemoteTurnOutcomeDisposed { obligation },
            ),
        ];

        let error =
            recover_remote_turn_outcome_custody(&mut seed_mob_authority(), &events, &[], &[])
                .expect_err("Record + Dispose without a terminal is not a valid public chain");
        assert!(error.to_string().contains("without its terminal carrier"));
    }

    #[test]
    fn remote_turn_ack_and_dispose_finalizers_are_mutually_exclusive() {
        let mob_id = MobId::from("remote-turn-conflicting-finalizers");
        let obligation = test_remote_turn_obligation();
        let target = AgentRuntimeId::new(obligation.agent_identity.clone(), obligation.generation);
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::RemoteTurnObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::StepTargetCompleted {
                    run_id: obligation.run_id.clone(),
                    step_id: obligation.step_id.clone(),
                    target,
                    output: Some(serde_json::json!({"answer": 42})),
                    remote_turn_obligation: Some(obligation.clone()),
                },
            ),
            test_event(
                &mob_id,
                3,
                MobEventKind::RemoteTurnOutcomeAcknowledged {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                4,
                MobEventKind::RemoteTurnOutcomeDisposed { obligation },
            ),
        ];

        let error =
            recover_remote_turn_outcome_custody(&mut seed_mob_authority(), &events, &[], &[])
                .expect_err("one custody chain cannot have both public finalizers");
        assert!(
            error
                .to_string()
                .contains("mutually exclusive ACK and Dispose")
        );
    }

    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn placed_completion_close_requires_cancellation_predecessor() {
        let mob_id = MobId::from("placed-completion-close-order");
        let obligation = crate::event::PlacedCompletionObligationEvent {
            agent_identity: AgentIdentity::from("placed-worker"),
            host_id: "host-a".to_string(),
            host_binding_generation: 3,
            member_session_id: "session-a".to_string(),
            generation: Generation::new(2),
            fence_token: FenceToken::new(7),
            dispatch_sequence: 17,
            input_id: uuid::Uuid::new_v4().to_string(),
        };
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::PlacedCompletionObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::PlacedCompletionOutcomeClosed {
                    obligation,
                    closure: crate::event::PlacedCompletionClosureEvent::HostNoEffect,
                },
            ),
        ];

        let error = collect_placed_completion_recovery_chains(&events)
            .expect_err("Close without RequestCancellation must fail cold recovery");
        assert!(error.to_string().contains("cancellation predecessor"));
    }

    #[test]
    fn placed_kickoff_recovery_rejects_ack_before_resolved_terminal() {
        let mob_id = MobId::from("kickoff-chain-order");
        let identity = AgentIdentity::from("placed-worker");
        let obligation = test_placed_kickoff_obligation(&identity);
        let starting = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Starting,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::PlacedKickoffObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::MemberKickoffUpdated {
                    member: identity,
                    kickoff: starting,
                },
            ),
            test_event(
                &mob_id,
                3,
                MobEventKind::PlacedKickoffOutcomeAcknowledged { obligation },
            ),
        ];
        let error = collect_placed_kickoff_recovery_chains(&events)
            .expect_err("ACK without a preceding resolved terminal must fail closed");
        assert!(error.to_string().contains("outside Resolved custody"));
    }

    #[test]
    fn placed_kickoff_recovery_rejects_partial_structural_pair() {
        let mob_id = MobId::from("kickoff-partial-pair");
        let identity = AgentIdentity::from("placed-worker");
        let obligation = test_placed_kickoff_obligation(&identity);
        let events = vec![test_event(
            &mob_id,
            1,
            MobEventKind::PlacedKickoffObligationRecorded { obligation },
        )];
        let error = collect_placed_kickoff_recovery_chains(&events)
            .expect_err("a partial Record batch must fail closed");
        assert!(error.to_string().contains("no atomic kickoff projection"));
    }

    #[test]
    fn placed_kickoff_recovery_accepts_empty_authenticated_failure_detail() {
        let mob_id = MobId::from("kickoff-empty-failure");
        let identity = AgentIdentity::from("placed-worker");
        let obligation = test_placed_kickoff_obligation(&identity);
        let starting = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Starting,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let failed = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Failed,
            error: Some(String::new()),
            updated_at: UNIX_EPOCH,
        };
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::PlacedKickoffObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::MemberKickoffUpdated {
                    member: identity.clone(),
                    kickoff: starting,
                },
            ),
            test_event(
                &mob_id,
                3,
                MobEventKind::PlacedKickoffOutcomeResolved {
                    obligation: obligation.clone(),
                    outcome: crate::event::PlacedKickoffHostOutcomeEvent::InteractionFailed {
                        error: String::new(),
                    },
                    kickoff: failed.clone(),
                },
            ),
            test_event(
                &mob_id,
                4,
                MobEventKind::MemberKickoffUpdated {
                    member: identity,
                    kickoff: failed.clone(),
                },
            ),
        ];
        let chains = collect_placed_kickoff_recovery_chains(&events)
            .expect("empty authenticated failure text remains a valid terminal");
        let chain = chains
            .get(&PlacedKickoffRecoveryKey::from_event(&obligation))
            .expect("exact chain is present");
        let resolution = chain.resolved.as_ref().unwrap();
        validate_recovered_kickoff_resolution(
            &obligation,
            &resolution.outcome,
            &resolution.kickoff,
        )
        .expect("empty failure detail must not strand Pending custody");
    }

    #[test]
    fn placed_kickoff_recovery_rejects_host_outcome_lifecycle_drift() {
        let mob_id = MobId::from("kickoff-outcome-lifecycle-drift");
        let identity = AgentIdentity::from("placed-worker");
        let obligation = test_placed_kickoff_obligation(&identity);
        let starting = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Starting,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let callback = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::CallbackPending,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::PlacedKickoffObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::MemberKickoffUpdated {
                    member: identity.clone(),
                    kickoff: starting,
                },
            ),
            test_event(
                &mob_id,
                3,
                MobEventKind::PlacedKickoffOutcomeResolved {
                    obligation,
                    outcome: crate::event::PlacedKickoffHostOutcomeEvent::InteractionComplete,
                    kickoff: callback.clone(),
                },
            ),
            test_event(
                &mob_id,
                4,
                MobEventKind::MemberKickoffUpdated {
                    member: identity,
                    kickoff: callback,
                },
            ),
        ];
        let error = collect_placed_kickoff_recovery_chains(&events)
            .expect_err("Complete must not recover through a CallbackPending projection");
        assert!(
            error
                .to_string()
                .contains("host outcome does not match its lifecycle projection")
        );
    }

    #[test]
    fn placed_kickoff_recovery_rejects_no_effect_error_drift() {
        let mob_id = MobId::from("kickoff-rejection-error-drift");
        let identity = AgentIdentity::from("placed-worker");
        let obligation = test_placed_kickoff_obligation(&identity);
        let starting = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Starting,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let failed = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Failed,
            error: Some("projected error".to_string()),
            updated_at: UNIX_EPOCH,
        };
        let events = vec![
            test_event(
                &mob_id,
                1,
                MobEventKind::PlacedKickoffObligationRecorded {
                    obligation: obligation.clone(),
                },
            ),
            test_event(
                &mob_id,
                2,
                MobEventKind::MemberKickoffUpdated {
                    member: identity.clone(),
                    kickoff: starting,
                },
            ),
            test_event(
                &mob_id,
                3,
                MobEventKind::PlacedKickoffRejectedNoEffect {
                    obligation,
                    error: "different authenticated error".to_string(),
                    kickoff: failed.clone(),
                },
            ),
            test_event(
                &mob_id,
                4,
                MobEventKind::MemberKickoffUpdated {
                    member: identity,
                    kickoff: failed,
                },
            ),
        ];
        let error = collect_placed_kickoff_recovery_chains(&events)
            .expect_err("recovery must not mix the rejection detail and lifecycle error");
        assert!(
            error
                .to_string()
                .contains("no-effect rejection does not match its lifecycle projection")
        );
    }

    /// An autonomous placed carrier whose committed record waives its
    /// kickoff: its member host reported the adopted session's first turn as
    /// started.
    fn test_waived_autonomous_placed_carrier(
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> crate::store::MobPlacedSpawnCarrierRecord {
        let mut record = test_autonomous_placed_carrier(mob_id, identity);
        let crate::store::PlacedSpawnCarrierPhase::Committed(commit) = &mut record.phase else {
            panic!("the autonomous test carrier is committed");
        };
        commit.adopted_first_turn_started = true;
        record
            .validate_for_mob(mob_id)
            .expect("valid waived autonomous placed carrier");
        record
    }

    /// The seat row a start writes again for a placed member records that
    /// who seated the member could not be shown: the carrier keeps nothing
    /// of who asked.
    #[test]
    fn a_repaired_placed_row_records_unproven() {
        let mob_id = MobId::from("repair-seat-record");
        let identity = AgentIdentity::from("placed-worker");
        let record = test_waived_autonomous_placed_carrier(&mob_id, &identity);
        let repaired = repaired_placed_spawn_event(&mob_id, &record).expect("spawn projection");
        let MobEventKind::MemberSpawned(spawned) = repaired.kind else {
            panic!("a seat row");
        };
        let stored = spawned
            .seat_lineage()
            .expect("the row stores a seat record");
        assert_eq!(
            crate::MemberSeat::from_stored(stored),
            crate::MemberSeat::shell(crate::MemberSeatKind::Unproven)
        );
    }

    /// A waived carrier committed before a crash, with no kickoff custody
    /// yet: cold recovery repairs no kickoff for it.
    #[tokio::test]
    async fn a_waived_placed_carrier_recovers_no_kickoff_custody() {
        let mob_id = MobId::from("kickoff-recovery-waived");
        let identity = AgentIdentity::from("placed-worker");
        let record = test_waived_autonomous_placed_carrier(&mob_id, &identity);
        let plan = test_current_carrier_plan(&record);
        let store: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        store
            .append(repaired_placed_spawn_event(&mob_id, &record).expect("spawn projection"))
            .await
            .expect("append exact MemberSpawned projection");
        let mut events = store.replay_all().await.expect("replay");
        let mut authority = test_authority_for_current_carrier(&record, &plan);

        recover_placed_kickoff_outcome_custody(&mut authority, &store, &mob_id, &mut events, &plan)
            .await
            .expect("a waived carrier recovers");

        assert!(
            !events.iter().any(|event| matches!(
                event.kind,
                MobEventKind::PlacedKickoffObligationRecorded { .. }
                    | MobEventKind::MemberKickoffUpdated { .. }
            )),
            "no kickoff custody or lifecycle is repaired for a waived carrier"
        );
        let state = authority.state();
        assert!(state.pending_placed_kickoff_outcomes.is_empty());
        assert!(state.member_kickoff_starting.is_empty());
    }

    /// A waived kickoff never records custody, so custody history for one
    /// fails closed.
    #[tokio::test]
    async fn a_waived_placed_carrier_with_custody_history_fails_closed() {
        let mob_id = MobId::from("kickoff-recovery-waived-history");
        let identity = AgentIdentity::from("placed-worker");
        let record = test_waived_autonomous_placed_carrier(&mob_id, &identity);
        let plan = test_current_carrier_plan(&record);
        let store: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        store
            .append(repaired_placed_spawn_event(&mob_id, &record).expect("spawn projection"))
            .await
            .expect("append exact MemberSpawned projection");
        let obligation = super::placed_kickoff_reconciler::obligation_event_from_carrier(&record)
            .expect("derive exact kickoff obligation");
        append_kickoff_pair(
            &store,
            &mob_id,
            MobEventKind::PlacedKickoffObligationRecorded {
                obligation: obligation.clone(),
            },
            &identity,
            &MobMemberKickoffSnapshot {
                objective_id: Some(obligation.objective_id),
                phase: MobMemberKickoffPhase::Starting,
                error: None,
                updated_at: UNIX_EPOCH,
            },
        )
        .await;
        let mut events = store.replay_all().await.expect("replay");
        let mut authority = test_authority_for_current_carrier(&record, &plan);

        let error = recover_placed_kickoff_outcome_custody(
            &mut authority,
            &store,
            &mob_id,
            &mut events,
            &plan,
        )
        .await
        .expect_err("custody history for a waived kickoff fails closed");
        assert!(
            error.to_string().contains("has custody history"),
            "got {error}"
        );
    }

    /// The duplicate-current check runs before the waiver is read: two
    /// current carriers for one kickoff fail even when both waive it.
    #[tokio::test]
    async fn duplicate_waived_placed_carriers_still_fail_as_duplicates() {
        let mob_id = MobId::from("kickoff-recovery-waived-duplicate");
        let identity = AgentIdentity::from("placed-worker");
        let record = test_waived_autonomous_placed_carrier(&mob_id, &identity);
        let single = test_current_carrier_plan(&record);
        let mut plan = test_current_carrier_plan(&record);
        plan.entries.push(plan.entries[0].clone());
        let store: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        store
            .append(repaired_placed_spawn_event(&mob_id, &record).expect("spawn projection"))
            .await
            .expect("append exact MemberSpawned projection");
        let mut events = store.replay_all().await.expect("replay");
        let mut authority = test_authority_for_current_carrier(&record, &single);

        let error = recover_placed_kickoff_outcome_custody(
            &mut authority,
            &store,
            &mob_id,
            &mut events,
            &plan,
        )
        .await
        .expect_err("duplicate current carriers fail");
        assert!(
            error
                .to_string()
                .contains("duplicate current placed kickoff carrier"),
            "got {error}"
        );
    }

    #[derive(Debug, Clone, Copy)]
    enum KickoffCrashWindow {
        CarrierOnly,
        RecordedStarting,
        ResolvedUnacked,
        ResolvedEmptyFailure,
        ResolvedCancelledComplete,
        ResolvedCancelledCallbackPending,
        ResolvedCancelledFailed,
        ResolvedHostCancelled,
        Acknowledged,
        AcknowledgedDormantBinding,
        Disposed,
        RejectedNoEffect,
        RejectedNoEffectCancelled,
        CancelledPending,
    }

    async fn append_kickoff_pair(
        store: &Arc<dyn MobEventStore>,
        mob_id: &MobId,
        first: MobEventKind,
        identity: &AgentIdentity,
        kickoff: &MobMemberKickoffSnapshot,
    ) {
        store
            .append_batch(vec![
                NewMobEvent {
                    mob_id: mob_id.clone(),
                    timestamp: None,
                    kind: first,
                },
                NewMobEvent {
                    mob_id: mob_id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MemberKickoffUpdated {
                        member: identity.clone(),
                        kickoff: kickoff.clone(),
                    },
                },
            ])
            .await
            .expect("append exact kickoff structural pair");
    }

    async fn recover_kickoff_crash_window(
        case: KickoffCrashWindow,
    ) -> (
        mob_dsl::MobMachineAuthority,
        Vec<MobEvent>,
        crate::event::PlacedKickoffObligationEvent,
    ) {
        let mob_id = MobId::from(format!("kickoff-recovery-{case:?}"));
        let identity = AgentIdentity::from("placed-worker");
        let record = test_autonomous_placed_carrier(&mob_id, &identity);
        let plan = test_current_carrier_plan(&record);
        let obligation = super::placed_kickoff_reconciler::obligation_event_from_carrier(&record)
            .expect("derive exact kickoff obligation");
        let starting = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Starting,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let started = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Started,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let cancelled = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Cancelled,
            error: None,
            updated_at: UNIX_EPOCH,
        };
        let failed = MobMemberKickoffSnapshot {
            objective_id: Some(obligation.objective_id),
            phase: MobMemberKickoffPhase::Failed,
            error: Some("certified rejection".to_string()),
            updated_at: UNIX_EPOCH,
        };
        let empty_failed = MobMemberKickoffSnapshot {
            error: Some(String::new()),
            ..failed.clone()
        };
        let store: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        store
            .append(repaired_placed_spawn_event(&mob_id, &record).expect("spawn projection"))
            .await
            .expect("append exact MemberSpawned projection");

        if !matches!(case, KickoffCrashWindow::CarrierOnly) {
            append_kickoff_pair(
                &store,
                &mob_id,
                MobEventKind::PlacedKickoffObligationRecorded {
                    obligation: obligation.clone(),
                },
                &identity,
                &starting,
            )
            .await;
        }
        match case {
            KickoffCrashWindow::ResolvedUnacked
            | KickoffCrashWindow::Acknowledged
            | KickoffCrashWindow::AcknowledgedDormantBinding => {
                append_kickoff_pair(
                    &store,
                    &mob_id,
                    MobEventKind::PlacedKickoffOutcomeResolved {
                        obligation: obligation.clone(),
                        outcome: crate::event::PlacedKickoffHostOutcomeEvent::InteractionComplete,
                        kickoff: started.clone(),
                    },
                    &identity,
                    &started,
                )
                .await;
                if matches!(
                    case,
                    KickoffCrashWindow::Acknowledged
                        | KickoffCrashWindow::AcknowledgedDormantBinding
                ) {
                    store
                        .append(NewMobEvent {
                            mob_id: mob_id.clone(),
                            timestamp: None,
                            kind: MobEventKind::PlacedKickoffOutcomeAcknowledged {
                                obligation: obligation.clone(),
                            },
                        })
                        .await
                        .expect("append kickoff ACK");
                }
            }
            KickoffCrashWindow::ResolvedEmptyFailure => {
                append_kickoff_pair(
                    &store,
                    &mob_id,
                    MobEventKind::PlacedKickoffOutcomeResolved {
                        obligation: obligation.clone(),
                        outcome: crate::event::PlacedKickoffHostOutcomeEvent::InteractionFailed {
                            error: String::new(),
                        },
                        kickoff: empty_failed.clone(),
                    },
                    &identity,
                    &empty_failed,
                )
                .await;
            }
            KickoffCrashWindow::Disposed => {
                append_kickoff_pair(
                    &store,
                    &mob_id,
                    MobEventKind::PlacedKickoffOutcomeDisposed {
                        obligation: obligation.clone(),
                    },
                    &identity,
                    &cancelled,
                )
                .await;
            }
            KickoffCrashWindow::RejectedNoEffect => {
                append_kickoff_pair(
                    &store,
                    &mob_id,
                    MobEventKind::PlacedKickoffRejectedNoEffect {
                        obligation: obligation.clone(),
                        error: "certified rejection".to_string(),
                        kickoff: failed.clone(),
                    },
                    &identity,
                    &failed,
                )
                .await;
            }
            KickoffCrashWindow::ResolvedCancelledComplete
            | KickoffCrashWindow::ResolvedCancelledCallbackPending
            | KickoffCrashWindow::ResolvedCancelledFailed
            | KickoffCrashWindow::ResolvedHostCancelled
            | KickoffCrashWindow::RejectedNoEffectCancelled => {
                store
                    .append(NewMobEvent {
                        mob_id: mob_id.clone(),
                        timestamp: None,
                        kind: MobEventKind::MemberKickoffUpdated {
                            member: identity.clone(),
                            kickoff: cancelled.clone(),
                        },
                    })
                    .await
                    .expect("append durable Stop cancellation before host terminal");
                let terminal = match case {
                    KickoffCrashWindow::ResolvedCancelledComplete => {
                        MobEventKind::PlacedKickoffOutcomeResolved {
                            obligation: obligation.clone(),
                            outcome:
                                crate::event::PlacedKickoffHostOutcomeEvent::InteractionComplete,
                            kickoff: cancelled.clone(),
                        }
                    }
                    KickoffCrashWindow::ResolvedCancelledCallbackPending => {
                        MobEventKind::PlacedKickoffOutcomeResolved {
                            obligation: obligation.clone(),
                            outcome: crate::event::PlacedKickoffHostOutcomeEvent::InteractionCallbackPending,
                            kickoff: cancelled.clone(),
                        }
                    }
                    KickoffCrashWindow::ResolvedCancelledFailed => {
                        MobEventKind::PlacedKickoffOutcomeResolved {
                            obligation: obligation.clone(),
                            outcome: crate::event::PlacedKickoffHostOutcomeEvent::InteractionFailed {
                                error: "host failure after cancellation".to_string(),
                            },
                            kickoff: cancelled.clone(),
                        }
                    }
                    KickoffCrashWindow::ResolvedHostCancelled => {
                        MobEventKind::PlacedKickoffOutcomeResolved {
                            obligation: obligation.clone(),
                            outcome:
                                crate::event::PlacedKickoffHostOutcomeEvent::InteractionCancelled,
                            kickoff: cancelled.clone(),
                        }
                    }
                    KickoffCrashWindow::RejectedNoEffectCancelled => {
                        MobEventKind::PlacedKickoffRejectedNoEffect {
                            obligation: obligation.clone(),
                            error: "certified rejection after cancellation".to_string(),
                            kickoff: cancelled.clone(),
                        }
                    }
                    _ => unreachable!(),
                };
                append_kickoff_pair(&store, &mob_id, terminal, &identity, &cancelled).await;
            }
            KickoffCrashWindow::CancelledPending => {
                store
                    .append(NewMobEvent {
                        mob_id: mob_id.clone(),
                        timestamp: None,
                        kind: MobEventKind::MemberKickoffUpdated {
                            member: identity,
                            kickoff: cancelled,
                        },
                    })
                    .await
                    .expect("append durable Stop cancellation");
            }
            KickoffCrashWindow::CarrierOnly | KickoffCrashWindow::RecordedStarting => {}
        }

        let mut events = store.replay_all().await.expect("replay crash window");
        let mut authority = if matches!(case, KickoffCrashWindow::AcknowledgedDormantBinding) {
            test_authority_for_current_carrier_at_host_generation(
                &record,
                &plan,
                record.host_binding_generation + 1,
            )
        } else {
            test_authority_for_current_carrier(&record, &plan)
        };
        recover_placed_kickoff_outcome_custody(&mut authority, &store, &mob_id, &mut events, &plan)
            .await
            .expect("recover exact placed kickoff crash window");
        (authority, events, obligation)
    }

    #[tokio::test]
    async fn placed_kickoff_cold_recovery_covers_every_custody_crash_window() {
        for case in [
            KickoffCrashWindow::CarrierOnly,
            KickoffCrashWindow::RecordedStarting,
            KickoffCrashWindow::ResolvedUnacked,
            KickoffCrashWindow::ResolvedEmptyFailure,
            KickoffCrashWindow::ResolvedCancelledComplete,
            KickoffCrashWindow::ResolvedCancelledCallbackPending,
            KickoffCrashWindow::ResolvedCancelledFailed,
            KickoffCrashWindow::ResolvedHostCancelled,
            KickoffCrashWindow::Acknowledged,
            KickoffCrashWindow::AcknowledgedDormantBinding,
            KickoffCrashWindow::Disposed,
            KickoffCrashWindow::RejectedNoEffect,
            KickoffCrashWindow::RejectedNoEffectCancelled,
            KickoffCrashWindow::CancelledPending,
        ] {
            let (mut authority, events, obligation_event) =
                recover_kickoff_crash_window(case).await;
            let obligation =
                super::remote_flow_ticket::placed_kickoff_obligation_from_event(&obligation_event);
            let state = authority.state();
            let pending = state.pending_placed_kickoff_outcomes.contains(&obligation);
            let resolved = state.resolved_placed_kickoff_outcomes.contains(&obligation);
            match case {
                KickoffCrashWindow::CarrierOnly | KickoffCrashWindow::RecordedStarting => {
                    assert!(
                        pending && !resolved,
                        "{case:?} must recover Pending custody"
                    );
                    assert!(
                        state
                            .member_kickoff_starting
                            .contains(&obligation.agent_identity),
                        "{case:?} must recover Starting lifecycle"
                    );
                }
                KickoffCrashWindow::ResolvedUnacked => {
                    assert!(
                        !pending && resolved,
                        "resolved terminal remains ACK-pending"
                    );
                    assert!(
                        state
                            .member_kickoff_started
                            .contains(&obligation.agent_identity)
                    );
                }
                KickoffCrashWindow::ResolvedEmptyFailure => {
                    assert!(
                        !pending && resolved,
                        "empty authenticated failure remains ACK-pending"
                    );
                    assert!(
                        state
                            .member_kickoff_failed
                            .contains(&obligation.agent_identity),
                        "empty failure detail must still terminalize kickoff"
                    );
                    assert_eq!(
                        state
                            .member_kickoff_error
                            .get(&obligation.agent_identity)
                            .map(String::as_str),
                        Some("")
                    );
                }
                KickoffCrashWindow::ResolvedCancelledComplete
                | KickoffCrashWindow::ResolvedCancelledCallbackPending
                | KickoffCrashWindow::ResolvedCancelledFailed
                | KickoffCrashWindow::ResolvedHostCancelled => {
                    assert!(
                        !pending && resolved,
                        "{case:?} must retain exact host ACK custody"
                    );
                    assert!(
                        state
                            .member_kickoff_cancelled
                            .contains(&obligation.agent_identity),
                        "{case:?} must preserve cancellation as the public lifecycle winner"
                    );
                    let expected = match case {
                        KickoffCrashWindow::ResolvedCancelledComplete => {
                            mob_dsl::PlacedKickoffOutcomeKind::Started
                        }
                        KickoffCrashWindow::ResolvedCancelledCallbackPending => {
                            mob_dsl::PlacedKickoffOutcomeKind::CallbackPending
                        }
                        KickoffCrashWindow::ResolvedCancelledFailed => {
                            mob_dsl::PlacedKickoffOutcomeKind::Failed
                        }
                        KickoffCrashWindow::ResolvedHostCancelled => {
                            mob_dsl::PlacedKickoffOutcomeKind::Cancelled
                        }
                        _ => unreachable!(),
                    };
                    assert_eq!(
                        state
                            .member_placed_kickoff_outcome_kinds
                            .get(&obligation.agent_identity),
                        Some(&expected),
                        "{case:?} must recover the exact host outcome independently of lifecycle"
                    );
                    if matches!(case, KickoffCrashWindow::ResolvedCancelledFailed) {
                        assert_eq!(
                            state
                                .member_placed_kickoff_outcome_errors
                                .get(&obligation.agent_identity)
                                .map(String::as_str),
                            Some("host failure after cancellation")
                        );
                    }
                }
                KickoffCrashWindow::Acknowledged
                | KickoffCrashWindow::AcknowledgedDormantBinding => {
                    assert!(!pending && !resolved, "ACK closes exact custody");
                    assert!(
                        state
                            .member_kickoff_started
                            .contains(&obligation.agent_identity)
                    );
                }
                KickoffCrashWindow::Disposed => {
                    assert!(!pending && !resolved, "Dispose closes exact custody");
                    assert!(
                        state
                            .member_kickoff_cancelled
                            .contains(&obligation.agent_identity)
                    );
                }
                KickoffCrashWindow::RejectedNoEffect => {
                    assert!(!pending && !resolved, "certified rejection closes custody");
                    assert!(
                        state
                            .member_kickoff_failed
                            .contains(&obligation.agent_identity)
                    );
                }
                KickoffCrashWindow::RejectedNoEffectCancelled => {
                    assert!(!pending && !resolved, "certified rejection closes custody");
                    assert!(
                        state
                            .member_kickoff_cancelled
                            .contains(&obligation.agent_identity),
                        "cancellation remains the public lifecycle winner"
                    );
                    assert_eq!(
                        state
                            .member_placed_kickoff_outcome_kinds
                            .get(&obligation.agent_identity),
                        Some(&mob_dsl::PlacedKickoffOutcomeKind::RejectedNoEffect)
                    );
                    assert_eq!(
                        state
                            .member_placed_kickoff_outcome_errors
                            .get(&obligation.agent_identity)
                            .map(String::as_str),
                        Some("certified rejection after cancellation"),
                        "recovery must not invent a placeholder rejection detail"
                    );
                }
                KickoffCrashWindow::CancelledPending => {
                    assert!(pending && !resolved, "Stop retains possible host custody");
                    assert!(
                        state
                            .member_kickoff_cancelled
                            .contains(&obligation.agent_identity),
                        "Stop cancellation must survive cold recovery"
                    );
                }
            }
            assert_eq!(
                state
                    .member_kickoff_input_ids
                    .get(&obligation.agent_identity),
                Some(&obligation.input_id),
                "{case:?} must retain the exact durable input id"
            );
            if matches!(case, KickoffCrashWindow::CarrierOnly) {
                assert!(
                    events.iter().any(|event| matches!(
                        &event.kind,
                        MobEventKind::PlacedKickoffObligationRecorded { obligation }
                            if obligation == &obligation_event
                    )),
                    "carrier-only recovery must durably repair Record before actor startup"
                );
            }
            let replay = match case {
                KickoffCrashWindow::ResolvedCancelledComplete => {
                    Some(mob_dsl::MobMachineInput::ResolvePlacedKickoffStarted {
                        obligation: obligation.clone(),
                    })
                }
                KickoffCrashWindow::ResolvedCancelledCallbackPending => Some(
                    mob_dsl::MobMachineInput::ResolvePlacedKickoffCallbackPending {
                        obligation: obligation.clone(),
                    },
                ),
                KickoffCrashWindow::ResolvedCancelledFailed => {
                    Some(mob_dsl::MobMachineInput::ResolvePlacedKickoffFailed {
                        obligation: obligation.clone(),
                        error: "host failure after cancellation".to_string(),
                    })
                }
                KickoffCrashWindow::ResolvedHostCancelled => {
                    Some(mob_dsl::MobMachineInput::ResolvePlacedKickoffCancelled {
                        obligation: obligation.clone(),
                    })
                }
                KickoffCrashWindow::RejectedNoEffectCancelled => Some(
                    mob_dsl::MobMachineInput::RejectPlacedKickoffBeforeAdmission {
                        obligation: obligation.clone(),
                        error: "certified rejection after cancellation".to_string(),
                    },
                ),
                _ => None,
            };
            if let Some(replay) = replay {
                apply_seeded_mob_input(
                    &mut authority,
                    replay,
                    "verify_cancelled_kickoff_exact_terminal_replay",
                )
                .expect("cold recovery must accept the exact retained host terminal replay");
            }
        }
    }

    fn install_test_placed_member(
        authority: &mut mob_dsl::MobMachineAuthority,
        identity: &AgentIdentity,
        generation: Generation,
        fence_token: FenceToken,
        host: &mob_dsl::HostId,
        member_session_id: &str,
    ) {
        let placed_spawn_id = crate::ids::PlacedSpawnId::new();
        if authority.state().owner_bridge_session_id.is_none() {
            authority
                .apply_signal(mob_dsl::MobMachineSignal::RecoverOwnerBridgeSession {
                    bridge_session_id: mob_dsl::SessionId("test-owner-session".to_string()),
                    destroy_on_owner_archive: false,
                    implicit_delegation_mob: false,
                })
                .expect("recover owner for placed replay");
        }
        authority
            .apply_signal(mob_dsl::MobMachineSignal::RecoverHostBinding {
                host_id: host.clone(),
                pubkey: mob_dsl::PeerSigningKey([9; 32]),
                endpoint: mob_dsl::PeerAddress(format!("tcp://hosts/{}", host.0)),
                epoch: 7,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "placed-recovery-test-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                live_endpoint: None,
            })
            .expect("recover bound host for placed replay");
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let dsl_runtime_id = mob_dsl::AgentRuntimeId::from_domain(&AgentRuntimeId::new(
            identity.clone(),
            generation,
        ));
        let mut signing_key = [3; 32];
        signing_key[0] = (fence_token.get() % 251) as u8;
        let peer_id = meerkat_core::comms::PeerId::from_ed25519_pubkey(&signing_key).to_string();
        let operation_owner_session_id = authority
            .state()
            .owner_bridge_session_id
            .clone()
            .expect("placed replay owner is recovered");
        authority
            .apply_signal(mob_dsl::MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: mob_dsl::PlacedSpawnId(placed_spawn_id.to_string()),
                agent_identity: dsl_identity.clone(),
                agent_runtime_id: dsl_runtime_id,
                generation: mob_dsl::Generation::from_domain(generation),
                fence_token: mob_dsl::FenceToken::from_domain(fence_token),
                host_id: host.clone(),
                host_binding_generation: 1,
                member_session_id: mob_dsl::SessionId(member_session_id.to_string()),
                member_peer_endpoint: mob_dsl::MemberPeerEndpoint::new(
                    mob_dsl::PeerName(format!("placed-{}", identity.as_str())),
                    mob_dsl::PeerId(peer_id),
                    mob_dsl::PeerAddress(format!("tcp://members/{}", identity.as_str())),
                    mob_dsl::PeerSigningKey(signing_key),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: mob_dsl::SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
                provision_operation_id: format!("recover-operation-{placed_spawn_id}"),
                operation_owner_session_id,
            })
            .expect("recover exact committed placed member");
    }

    #[test]
    fn committed_generation_zero_placed_spawn_is_deferred_to_placed_recovery() {
        let definition = MobDefinition::explicit("placed-generation-zero");
        let identity = AgentIdentity::from("placed-worker");
        let generation = Generation::INITIAL;
        let fence_token = FenceToken::new(7);
        let placed_spawn_id = crate::ids::PlacedSpawnId::new();
        let events = vec![placed_spawned_event(
            &definition.id,
            1,
            &identity,
            generation,
            fence_token,
            &placed_spawn_id,
        )];
        let committed_keys = BTreeSet::from([(
            identity.as_str().to_string(),
            generation.get(),
            placed_spawn_id,
        )]);
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &committed_keys,
        )
        .expect("generic replay defers committed placed membership");

        let dsl_identity = mob_dsl::AgentIdentity::from_domain(&identity);
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&dsl_identity),
            "the generic event carrier must not become a second placed membership owner"
        );
        assert!(
            !authority
                .state()
                .identity_runtime_generations
                .contains_key(&dsl_identity),
            "generation zero remains available to the committed placed carrier"
        );
    }

    #[test]
    fn generic_replay_restores_local_endpoint_but_not_placed_endpoint_authority() {
        let definition = MobDefinition::explicit("endpoint-replay-ownership");
        let local_identity = AgentIdentity::from("local-worker");
        let placed_identity = AgentIdentity::from("placed-worker");
        let local_key = [6; 32];
        let local_peer_id = PeerId::from_ed25519_pubkey(&local_key);
        let local_endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "endpoint-replay-ownership/worker/local-worker",
            local_peer_id.to_string(),
            local_key,
            "inproc://endpoint-replay-ownership/worker/local-worker",
        )
        .expect("local endpoint");
        let placed_key = [7; 32];
        let placed_peer_id = PeerId::from_ed25519_pubkey(&placed_key);
        let placed_endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "endpoint-replay-ownership/worker/placed-worker",
            placed_peer_id.to_string(),
            placed_key,
            "inproc://endpoint-replay-ownership/worker/placed-worker",
        )
        .expect("placed endpoint");
        let mut placed_event = placed_spawned_event(
            &definition.id,
            2,
            &placed_identity,
            Generation::INITIAL,
            FenceToken::new(2),
            &crate::ids::PlacedSpawnId::new(),
        );
        let MobEventKind::MemberSpawned(placed_spawned) = &mut placed_event.kind else {
            panic!("placed helper must produce MemberSpawned");
        };
        placed_spawned.member_peer_endpoint = Some(placed_endpoint);
        let events = vec![
            MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberSpawned(
                    MemberSpawnedEvent::new(
                        local_identity.clone(),
                        Generation::INITIAL,
                        FenceToken::new(1),
                        AgentRuntimeId::initial(local_identity.clone()),
                        ProfileName::from("worker"),
                    )
                    .with_member_peer_endpoint(Some(local_endpoint.clone())),
                ),
            },
            placed_event,
        ];
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("generic replay preserves endpoint ownership boundaries");

        assert_eq!(
            authority
                .state()
                .member_peer_endpoints
                .get(&mob_dsl::AgentIdentity::from_domain(&local_identity),),
            Some(&mob_dsl::MemberPeerEndpoint::from(&local_endpoint)),
            "local and peer-only spawn endpoints are replayed from lifecycle events",
        );
        assert!(
            !authority
                .state()
                .member_peer_endpoints
                .contains_key(&mob_dsl::AgentIdentity::from_domain(&placed_identity),),
            "placed spawn endpoints must be recovered only from the exact carrier",
        );
    }

    /// The resume replays a later incarnation's Created row over a stale
    /// Declared origin: a roster-owned identity's member retired with no
    /// archived session and its entry ended unseated, which the journal does
    /// not record, and a store-owned identity of the same name was created
    /// and seated after. The replay admits the Created row and the resume
    /// goes on.
    #[test]
    fn a_created_row_replays_over_a_stale_declared_origin_on_resume() {
        let definition = MobDefinition::explicit("stale-declared-origin");
        let identity = AgentIdentity::from("desk");
        let first = Generation::INITIAL;
        let second = Generation::new(1);
        let event = |cursor, kind| MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind,
        };
        let spawned = |generation: Generation, fence: u64, origin| {
            MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    generation,
                    FenceToken::new(fence),
                    AgentRuntimeId::new(identity.clone(), generation),
                    ProfileName::from("worker"),
                )
                .with_identity_entry(Some(origin)),
            )
        };
        let events = vec![
            event(
                1,
                spawned(first, 7, crate::runtime::IdentityEntryOrigin::Declared),
            ),
            event(
                2,
                MobEventKind::MemberRetired {
                    agent_identity: identity.clone(),
                    generation: first,
                    role: ProfileName::from("worker"),
                    session_archived: false,
                    facts: crate::event::MemberRetiredFacts::default(),
                },
            ),
            event(
                3,
                spawned(second, 8, crate::runtime::IdentityEntryOrigin::Created),
            ),
        ];
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("the resume replays the later incarnation's Created row");

        let dsl_identity = mob_dsl::AgentIdentity::from_domain(&identity);
        assert_eq!(
            authority.state().identity_entry_origins.get(&dsl_identity),
            Some(&mob_dsl::IdentityEntryOrigin::Created)
        );
        assert_eq!(
            authority.state().identity_to_runtime.get(&dsl_identity),
            Some(&mob_dsl::AgentRuntimeId::from_domain(&AgentRuntimeId::new(
                identity.clone(),
                second
            ))),
            "the later incarnation is seated"
        );
    }

    #[test]
    fn committed_later_placed_spawn_defers_only_current_incarnation() {
        let definition = MobDefinition::explicit("placed-later-generation");
        let identity = AgentIdentity::from("placed-worker");
        let generation_zero = Generation::INITIAL;
        let generation_one = Generation::new(1);
        let retired_spawn_id = crate::ids::PlacedSpawnId::new();
        let current_spawn_id = crate::ids::PlacedSpawnId::new();
        let events = vec![
            MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MobOwnerBridgeSessionBound {
                    bridge_session_id: meerkat_core::SessionId::new(),
                    destroy_on_owner_archive: false,
                    implicit_delegation_mob: false,
                },
            },
            placed_spawned_event(
                &definition.id,
                2,
                &identity,
                generation_zero,
                FenceToken::new(7),
                &retired_spawn_id,
            ),
            MobEvent {
                cursor: 3,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberRetired {
                    agent_identity: identity.clone(),
                    generation: generation_zero,
                    role: ProfileName::from("worker"),
                    session_archived: false,
                    facts: crate::event::MemberRetiredFacts::default(),
                },
            },
            placed_spawned_event(
                &definition.id,
                4,
                &identity,
                generation_one,
                FenceToken::new(8),
                &current_spawn_id,
            ),
        ];
        let committed_keys = BTreeSet::from([(
            identity.as_str().to_string(),
            generation_one.get(),
            current_spawn_id,
        )]);
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &committed_keys,
        )
        .expect("historical generation replays while current placed spawn defers");

        let dsl_identity = mob_dsl::AgentIdentity::from_domain(&identity);
        assert!(
            !authority
                .state()
                .identity_to_runtime
                .contains_key(&dsl_identity)
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&dsl_identity),
            Some(&mob_dsl::Generation::from_domain(generation_zero)),
            "the retired generation remains the exact high-water for placed recovery"
        );
        let host = mob_dsl::HostId("placed-host".to_string());
        install_test_placed_member(
            &mut authority,
            &identity,
            generation_one,
            FenceToken::new(8),
            &host,
            "placed-session-generation-one",
        );
        assert_eq!(
            authority
                .state()
                .identity_runtime_generations
                .get(&dsl_identity),
            Some(&mob_dsl::Generation::from_domain(generation_one)),
            "the committed placed carrier installs the strict successor"
        );
        assert_eq!(
            authority.state().member_placement.get(&dsl_identity),
            Some(&host)
        );
    }

    #[test]
    fn deferred_placed_spawn_drops_the_predecessors_kickoff() {
        let definition = MobDefinition::explicit("placed-kickoff-successor");
        let identity = AgentIdentity::from("placed-kickoff-worker");
        let generation_zero = Generation::INITIAL;
        let generation_one = Generation::new(1);
        let retired_spawn_id = crate::ids::PlacedSpawnId::new();
        let current_spawn_id = crate::ids::PlacedSpawnId::new();
        let kickoff_event =
            |cursor: u64, phase: MobMemberKickoffPhase, error: Option<&str>| MobEvent {
                cursor,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberKickoffUpdated {
                    member: identity.clone(),
                    kickoff: MobMemberKickoffSnapshot {
                        objective_id: None,
                        phase,
                        error: error.map(str::to_string),
                        updated_at: UNIX_EPOCH,
                    },
                },
            };
        let mut events = vec![
            MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MobOwnerBridgeSessionBound {
                    bridge_session_id: meerkat_core::SessionId::new(),
                    destroy_on_owner_archive: false,
                    implicit_delegation_mob: false,
                },
            },
            placed_spawned_event(
                &definition.id,
                2,
                &identity,
                generation_zero,
                FenceToken::new(7),
                &retired_spawn_id,
            ),
            kickoff_event(
                3,
                MobMemberKickoffPhase::Failed,
                Some("the predecessor's kickoff failed"),
            ),
            MobEvent {
                cursor: 4,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberRetired {
                    agent_identity: identity.clone(),
                    generation: generation_zero,
                    role: ProfileName::from("worker"),
                    session_archived: false,
                    facts: crate::event::MemberRetiredFacts::default(),
                },
            },
            placed_spawned_event(
                &definition.id,
                5,
                &identity,
                generation_one,
                FenceToken::new(8),
                &current_spawn_id,
            ),
        ];
        let committed_keys = BTreeSet::from([(
            identity.as_str().to_string(),
            generation_one.get(),
            current_spawn_id,
        )]);
        let replay = |events: &[MobEvent]| {
            let mut authority = seed_mob_authority();
            seed_mob_authority_sync_from_events(
                &mut authority,
                events,
                &definition,
                false,
                &committed_keys,
            )
            .expect("placed replay keeps its kickoff history consistent");
            authority
        };

        let authority = replay(&events);
        assert_eq!(
            authority
                .state()
                .kickoff_material_for_member_id(identity.as_str()),
            None,
            "the incarnation the carrier installs must not inherit its predecessor's kickoff"
        );

        events.push(kickoff_event(6, MobMemberKickoffPhase::Started, None));
        let authority = replay(&events);
        assert_eq!(
            authority
                .state()
                .kickoff_material_for_member_id(identity.as_str()),
            Some(mob_dsl::MobMemberKickoffMaterial {
                phase: mob_dsl::KickoffPhase::Started,
                error: None,
            }),
            "the incarnation's own kickoff, recorded after its spawn, still replays"
        );
    }

    #[test]
    fn current_placed_retirement_replays_only_after_placed_membership() {
        let definition = MobDefinition::explicit("placed-retiring-recovery");
        let identity = AgentIdentity::from("placed-retiring-worker");
        let generation = Generation::INITIAL;
        let fence_token = FenceToken::new(7);
        let host = mob_dsl::HostId("placed-retiring-host".to_string());
        let member_session_id = meerkat_core::SessionId::new();
        let member_session_id_text = member_session_id.to_string();
        let placed_spawn_id = crate::ids::PlacedSpawnId::new();
        let events = vec![
            MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MobOwnerBridgeSessionBound {
                    bridge_session_id: meerkat_core::SessionId::new(),
                    destroy_on_owner_archive: false,
                    implicit_delegation_mob: false,
                },
            },
            placed_spawned_event(
                &definition.id,
                2,
                &identity,
                generation,
                fence_token,
                &placed_spawn_id,
            ),
            MobEvent {
                cursor: 3,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberRetirementStarted {
                    agent_identity: identity.clone(),
                    agent_runtime_id: AgentRuntimeId::new(identity.clone(), generation),
                    generation,
                    role: ProfileName::from("worker"),
                    releasing: None,
                    session_id: Some(member_session_id),
                    retiring_peer_endpoint: None,
                    preserve_machine_topology: false,
                    rotation: None,
                    cause: None,
                },
            },
        ];
        let committed_keys = BTreeSet::from([(
            identity.as_str().to_string(),
            generation.get(),
            placed_spawn_id,
        )]);
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &committed_keys,
        )
        .expect("first pass defers both placed membership ownership and retirement start");
        install_test_placed_member(
            &mut authority,
            &identity,
            generation,
            fence_token,
            &host,
            &member_session_id_text,
        );
        recover_pending_member_retirements(&mut authority, &events)
            .expect("retirement start applies against exact recovered placed carriers");

        let dsl_runtime_id =
            mob_dsl::AgentRuntimeId::from_domain(&AgentRuntimeId::new(identity, generation));
        assert_eq!(
            authority.state().member_state_markers.get(&dsl_runtime_id),
            Some(&mob_dsl::MobMemberState::Retiring)
        );
    }

    #[test]
    fn pending_placed_carrier_rejects_any_projectable_spawn_event() {
        let definition = MobDefinition::explicit("pending-placed-recovery");
        let identity = AgentIdentity::from("pending-worker");
        let generation = Generation::INITIAL;
        let fence = FenceToken::new(71);
        let spawn_id = crate::ids::PlacedSpawnId::new();
        let record = test_placed_carrier(
            &definition.id,
            &identity,
            generation,
            fence,
            spawn_id.clone(),
            false,
        );
        let events = vec![placed_spawned_event(
            &definition.id,
            1,
            &identity,
            generation,
            fence,
            &spawn_id,
        )];

        let error = classify_placed_spawn_recovery(&definition.id, &events, &[record])
            .expect_err("Pending carrier plus spawn projection must fail closed");
        assert!(error.to_string().contains("Pending placed carrier"));
    }

    #[test]
    fn committed_carrier_rejects_mismatched_or_duplicate_spawn_ids() {
        let definition = MobDefinition::explicit("placed-spawn-id-conflicts");
        let identity = AgentIdentity::from("placed-worker");
        let generation = Generation::INITIAL;
        let fence = FenceToken::new(72);
        let carrier_spawn_id = crate::ids::PlacedSpawnId::new();
        let other_spawn_id = crate::ids::PlacedSpawnId::new();
        let record = test_placed_carrier(
            &definition.id,
            &identity,
            generation,
            fence,
            carrier_spawn_id,
            true,
        );
        let mismatched = vec![placed_spawned_event(
            &definition.id,
            1,
            &identity,
            generation,
            fence,
            &other_spawn_id,
        )];
        let error = classify_placed_spawn_recovery(
            &definition.id,
            &mismatched,
            std::slice::from_ref(&record),
        )
        .expect_err("current mismatched spawn id must fail closed");
        assert!(error.to_string().contains("missing its exact event"));

        let first = exact_placed_spawned_event(&definition.id, 1, &record);
        let mut duplicate = first.clone();
        duplicate.cursor = 2;
        let error = classify_placed_spawn_recovery(
            &definition.id,
            &[first, duplicate],
            std::slice::from_ref(&record),
        )
        .expect_err("duplicate exact spawn projection must fail closed");
        assert!(error.to_string().contains("duplicate placed MemberSpawned"));
    }

    #[test]
    fn committed_carrier_requires_exact_spawn_link_before_retirement_cleanup() {
        let definition = MobDefinition::explicit("placed-retire-link");
        let identity = AgentIdentity::from("placed-worker");
        let generation = Generation::INITIAL;
        let record = test_placed_carrier(
            &definition.id,
            &identity,
            generation,
            FenceToken::new(73),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        let retirement = retired_event(&definition.id, 1, &identity, generation);

        let error = classify_placed_spawn_recovery(
            &definition.id,
            &[retirement],
            std::slice::from_ref(&record),
        )
        .expect_err("same-generation retirement without exact spawn link is ambiguous");
        assert!(
            error
                .to_string()
                .contains("no exact placed MemberSpawned link")
        );
    }

    #[test]
    fn placed_spawn_after_same_generation_retirement_is_rejected_as_resurrection() {
        let definition = MobDefinition::explicit("placed-resurrection");
        let identity = AgentIdentity::from("placed-worker");
        let generation = Generation::INITIAL;
        let record = test_placed_carrier(
            &definition.id,
            &identity,
            generation,
            FenceToken::new(74),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        let events = vec![
            retired_event(&definition.id, 1, &identity, generation),
            exact_placed_spawned_event(&definition.id, 2, &record),
        ];

        let error =
            classify_placed_spawn_recovery(&definition.id, &events, std::slice::from_ref(&record))
                .expect_err("retired generation cannot be resurrected");
        assert!(error.to_string().contains("resurrects retired identity"));
    }

    #[test]
    fn historical_retired_placed_event_without_carrier_is_allowed() {
        let definition = MobDefinition::explicit("historical-placed-no-carrier");
        let identity = AgentIdentity::from("retired-worker");
        let generation = Generation::INITIAL;
        let spawn_id = crate::ids::PlacedSpawnId::new();
        let events = vec![
            placed_spawned_event(
                &definition.id,
                1,
                &identity,
                generation,
                FenceToken::new(75),
                &spawn_id,
            ),
            retired_event(&definition.id, 2, &identity, generation),
        ];

        let (plan, repairs) = classify_placed_spawn_recovery(&definition.id, &events, &[])
            .expect("historical terminal event may outlive its deleted carrier");
        assert!(plan.entries.is_empty());
        assert!(repairs.is_empty());
    }

    /// A metadata store written by hand for one row: it lists the
    /// placed-spawn carriers it was given and holds nothing else.
    struct CarrierListingStore(Vec<crate::store::MobPlacedSpawnCarrierRecord>);

    #[async_trait::async_trait]
    impl crate::store::MobRuntimeMetadataStore for CarrierListingStore {
        async fn load_supervisor_authority(
            &self,
            _mob_id: &MobId,
        ) -> Result<Option<crate::store::SupervisorAuthorityRecord>, crate::store::MobStoreError>
        {
            Ok(None)
        }

        async fn put_supervisor_authority(
            &self,
            _mob_id: &MobId,
            _record: &crate::store::SupervisorAuthorityRecord,
            _authority: &crate::store::SupervisorAuthorityPersistenceAuthority,
        ) -> Result<(), crate::store::MobStoreError> {
            Ok(())
        }

        async fn compare_and_put_supervisor_authority(
            &self,
            _mob_id: &MobId,
            _expected: &crate::store::SupervisorAuthorityRecord,
            _record: &crate::store::SupervisorAuthorityRecord,
            _authority: &crate::store::SupervisorAuthorityPersistenceAuthority,
        ) -> Result<bool, crate::store::MobStoreError> {
            Ok(false)
        }

        async fn put_supervisor_authority_if_absent(
            &self,
            _mob_id: &MobId,
            _record: &crate::store::SupervisorAuthorityRecord,
            _authority: &crate::store::SupervisorAuthorityPersistenceAuthority,
        ) -> Result<bool, crate::store::MobStoreError> {
            Ok(false)
        }

        async fn delete_supervisor_authority(
            &self,
            _mob_id: &MobId,
            _expected: &crate::store::SupervisorAuthorityRecord,
            _authority: &crate::store::SupervisorAuthorityDeletionAuthority,
        ) -> Result<bool, crate::store::MobStoreError> {
            Ok(false)
        }

        async fn list_external_binding_overlays(
            &self,
            _mob_id: &MobId,
        ) -> Result<Vec<crate::store::ExternalBindingOverlayRecord>, crate::store::MobStoreError>
        {
            Ok(Vec::new())
        }

        async fn put_external_binding_overlay_if_absent(
            &self,
            _mob_id: &MobId,
            _record: &crate::store::ExternalBindingOverlayRecord,
        ) -> Result<bool, crate::store::MobStoreError> {
            Ok(false)
        }

        async fn upsert_external_binding_overlay(
            &self,
            _mob_id: &MobId,
            _record: &crate::store::ExternalBindingOverlayRecord,
        ) -> Result<(), crate::store::MobStoreError> {
            Ok(())
        }

        async fn delete_external_binding_overlay(
            &self,
            _mob_id: &MobId,
            _agent_identity: &AgentIdentity,
            _generation: Generation,
        ) -> Result<(), crate::store::MobStoreError> {
            Ok(())
        }

        async fn delete_external_binding_overlays(
            &self,
            _mob_id: &MobId,
        ) -> Result<(), crate::store::MobStoreError> {
            Ok(())
        }

        async fn list_placed_spawns(
            &self,
            _mob_id: &MobId,
        ) -> Result<Vec<crate::store::MobPlacedSpawnCarrierRecord>, crate::store::MobStoreError>
        {
            Ok(self.0.clone())
        }
    }

    /// THE COLD READ OF A STORED ROSTER NEVER ANSWERS A SHORTER ROSTER THAN
    /// THE MOB'S. A start first writes the seat row of a committed placed
    /// member whose row a crash lost, from the member's carrier. The cold
    /// read (`MobStorage::stored_roster`) asks the start's own
    /// classification of the carriers and writes nothing:
    ///
    /// - no carrier: the journal's roster is answered (here, empty);
    /// - a committed carrier and no seat row: an error that says a seat
    ///   row is owed, where the journal alone would answer no member;
    /// - the seat row a start writes is in the journal: the member is
    ///   answered.
    #[tokio::test]
    async fn a_stored_roster_refuses_a_journal_that_owes_a_placed_members_seat_row() {
        let definition = MobDefinition::explicit("stored-roster-placed-repair");
        let identity = AgentIdentity::from("placed-worker");
        let record = test_placed_carrier(
            &definition.id,
            &identity,
            Generation::INITIAL,
            FenceToken::new(41),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        let events = Arc::new(InMemoryMobEventStore::new());
        let storage = |carriers: Vec<crate::store::MobPlacedSpawnCarrierRecord>| {
            crate::MobStorage::custom_with_runtime_metadata(
                events.clone(),
                Arc::new(crate::store::InMemoryMobRunStore::new()),
                Arc::new(crate::store::InMemoryMobSpecStore::new()),
                Arc::new(CarrierListingStore(carriers)),
                Arc::new(crate::store::InMemoryMobIdentityStore::new()),
                Arc::new(crate::store::InMemoryMobIdentityStatusStore::new()),
            )
        };

        let no_carrier = storage(Vec::new())
            .stored_roster(&definition.id)
            .await
            .expect("a journal with no carrier is read");
        assert!(no_carrier.is_empty(), "{no_carrier:?}");

        let owed = storage(vec![record.clone()])
            .stored_roster(&definition.id)
            .await;
        println!("ROW a committed carrier with no seat row: {owed:?}");
        let refused = owed.expect_err("a journal that owes a seat row is not a roster");
        assert!(
            refused
                .to_string()
                .contains("lacks the seat row of 1 placed member"),
            "{refused}"
        );

        let seat_row = repaired_placed_spawn_event(&definition.id, &record)
            .expect("the seat row a start writes from the carrier");
        events
            .append(seat_row)
            .await
            .expect("the seat row is appended");
        let repaired = storage(vec![record.clone()])
            .stored_roster(&definition.id)
            .await
            .expect("the repaired journal is read");
        println!("ROW the seat row is in the journal: {repaired:?}");
        assert_eq!(
            repaired
                .iter()
                .map(|member| member.agent_identity.clone())
                .collect::<Vec<_>>(),
            vec![identity.clone()]
        );

        // ANOTHER MOB'S ROWS IN THE SAME JOURNAL take no part, as in a
        // start: its seat row is no member of this mob, and this mob's
        // rows are no members of it.
        let other_mob = MobDefinition::explicit("stored-roster-other-mob").id;
        let stranger = AgentIdentity::from("stranger");
        events
            .append(NewMobEvent {
                mob_id: other_mob.clone(),
                timestamp: None,
                kind: MobEventKind::MemberSpawned(
                    crate::event::MemberSpawnedEvent::new(
                        stranger.clone(),
                        Generation::INITIAL,
                        FenceToken::new(1),
                        AgentRuntimeId::initial(stranger.clone()),
                        ProfileName::from("worker"),
                    )
                    .with_bridge_member_ref(Some(
                        crate::event::MemberRef::from_bridge_session_id(
                            meerkat_core::SessionId::new(),
                        ),
                    )),
                ),
            })
            .await
            .expect("another mob's seat row is appended");
        let identities = |members: Vec<crate::StoredRosterMember>| {
            members
                .into_iter()
                .map(|member| member.agent_identity)
                .collect::<Vec<_>>()
        };
        let own = storage(vec![record.clone()])
            .stored_roster(&definition.id)
            .await
            .expect("the mob's own rows are read");
        let others = storage(Vec::new())
            .stored_roster(&other_mob)
            .await
            .expect("the other mob's rows are read");
        println!("ROW two mobs in one journal: {own:?} and {others:?}");
        assert_eq!(identities(own), vec![identity]);
        assert_eq!(identities(others), vec![stranger]);
    }

    #[test]
    fn committed_missing_event_repairs_deterministically_and_reseeds_fence() {
        let definition = MobDefinition::explicit("placed-event-repair");
        let identity = AgentIdentity::from("placed-worker");
        let mut record = test_placed_carrier(
            &definition.id,
            &identity,
            Generation::INITIAL,
            FenceToken::new(900),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        record.effective_model_override_present = true;
        record
            .validate_for_mob(&definition.id)
            .expect("model-override carrier remains valid");

        let mut mismatched = exact_placed_spawned_event(&definition.id, 1, &record);
        let MobEventKind::MemberSpawned(mismatched_spawned) = &mut mismatched.kind else {
            panic!("exact placed event helper must produce MemberSpawned");
        };
        mismatched_spawned.effective_model_override = None;
        let mismatch_error = classify_placed_spawn_recovery(
            &definition.id,
            &[mismatched],
            std::slice::from_ref(&record),
        )
        .expect_err("committed event must match the carrier's model-override presence");
        assert!(
            mismatch_error
                .to_string()
                .contains("does not exactly match committed carrier")
        );

        let (plan, repairs) =
            classify_placed_spawn_recovery(&definition.id, &[], std::slice::from_ref(&record))
                .expect("committed carrier deterministically repairs a missing event");
        assert_eq!(repairs.len(), 1);
        assert_eq!(plan.next_carrier_fence_token, 901);
        assert_eq!(
            plan.entries[0].disposition,
            PlacedCarrierRecoveryDisposition::CommittedCurrent
        );
        let MobEventKind::MemberSpawned(repaired_spawned) = &repairs[0].kind else {
            panic!("placed carrier repair must emit MemberSpawned");
        };
        assert_eq!(
            repaired_spawned.effective_model_override.as_deref(),
            Some(record.spec.profile.model.as_str()),
            "cold repair rehydrates the exact digest-covered model override"
        );

        let repaired = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind: repairs[0].kind.clone(),
        };
        let (reloaded, second_repairs) = classify_placed_spawn_recovery(
            &definition.id,
            &[repaired],
            std::slice::from_ref(&record),
        )
        .expect("reloaded repaired event is exact");
        assert!(second_repairs.is_empty());
        assert!(reloaded.current_committed_event_keys.contains(&(
            identity.as_str().to_string(),
            Generation::INITIAL.get(),
            record.spawn_id.clone(),
        )));
    }

    #[test]
    fn combined_profile_and_model_override_cold_projection_is_exact() {
        let definition = MobDefinition::explicit("placed-combined-overrides");
        let identity = AgentIdentity::from("placed-worker");
        let mut record = test_placed_carrier(
            &definition.id,
            &identity,
            Generation::INITIAL,
            FenceToken::new(901),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        record.spec.profile.model = "final-composed-model".to_string();
        record.spec.profile.peer_description = "full override marker".to_string();
        record.spec_digest = meerkat_contracts::wire::portable_member_spec_digest(&record.spec)
            .expect("recompute combined-override carrier digest");
        record.effective_profile_override_present = true;
        record.effective_model_override_present = true;
        record
            .validate_for_mob(&definition.id)
            .expect("combined-override carrier is valid");

        let exact = exact_placed_spawned_event(&definition.id, 1, &record);
        let MobEventKind::MemberSpawned(exact_spawned) = &exact.kind else {
            panic!("exact placed event helper must produce MemberSpawned");
        };
        assert_eq!(
            exact_spawned
                .effective_profile_override
                .as_ref()
                .map(|profile| profile.model.as_str()),
            Some("final-composed-model")
        );
        assert_eq!(
            exact_spawned.effective_model_override.as_deref(),
            Some("final-composed-model")
        );
        classify_placed_spawn_recovery(
            &definition.id,
            std::slice::from_ref(&exact),
            std::slice::from_ref(&record),
        )
        .expect("final composed event matches cold carrier exactly");

        let mut stale_pre_model = exact;
        let MobEventKind::MemberSpawned(stale_spawned) = &mut stale_pre_model.kind else {
            panic!("exact placed event helper must produce MemberSpawned");
        };
        stale_spawned
            .effective_profile_override
            .as_mut()
            .expect("full override is present")
            .model = "pre-model-full-override".to_string();
        let error = classify_placed_spawn_recovery(
            &definition.id,
            &[stale_pre_model],
            std::slice::from_ref(&record),
        )
        .expect_err("pre-model full override must not survive as cold truth");
        assert!(
            error
                .to_string()
                .contains("does not exactly match committed carrier")
        );
    }

    #[test]
    fn recovered_machine_fence_seed_preserves_exhausted_sentinel() {
        let mut state = seed_mob_authority().state().clone();
        let identity = mob_dsl::AgentIdentity::from("fence-max");
        state
            .identity_runtime_fence_tokens
            .insert(identity.clone(), mob_dsl::FenceToken(u64::MAX - 1));
        assert_eq!(next_fence_token_seed(&state), u64::MAX);
        state
            .identity_runtime_fence_tokens
            .insert(identity, mob_dsl::FenceToken(u64::MAX));
        assert_eq!(
            next_fence_token_seed(&state),
            0,
            "cold recovery uses zero only as the exhausted machine sentinel"
        );
        assert_eq!(combine_recovered_fence_token_seeds(0, 41), 0);
        assert_eq!(combine_recovered_fence_token_seeds(41, 0), 0);
        assert_eq!(combine_recovered_fence_token_seeds(41, 42), 42);
    }

    #[test]
    fn recovered_pending_carrier_at_max_preserves_cleanup_and_exhausted_sentinel() {
        let definition = MobDefinition::explicit("placed-carrier-fence-exhaustion");
        let identity = AgentIdentity::from("placed-worker");
        let max_minus_one = test_placed_carrier(
            &definition.id,
            &identity,
            Generation::INITIAL,
            FenceToken::new(u64::MAX - 1),
            crate::ids::PlacedSpawnId::new(),
            false,
        );
        let (plan, repairs) = classify_placed_spawn_recovery(
            &definition.id,
            &[],
            std::slice::from_ref(&max_minus_one),
        )
        .expect("MAX remains a valid next carrier fence");
        assert!(repairs.is_empty());
        assert_eq!(plan.next_carrier_fence_token, u64::MAX);

        let exhausted = test_placed_carrier(
            &definition.id,
            &identity,
            Generation::INITIAL,
            FenceToken::new(u64::MAX),
            crate::ids::PlacedSpawnId::new(),
            false,
        );
        let (exhausted_plan, exhausted_repairs) =
            classify_placed_spawn_recovery(&definition.id, &[], std::slice::from_ref(&exhausted))
                .expect("an exhausted Pending carrier still requires cold cleanup");
        assert!(exhausted_repairs.is_empty());
        assert_eq!(exhausted_plan.next_carrier_fence_token, 0);
        assert_eq!(
            exhausted_plan.entries[0].disposition,
            PlacedCarrierRecoveryDisposition::PendingCleanup,
            "fence exhaustion must not strand an uncertain remote attempt"
        );
    }

    #[test]
    fn repaired_reload_preserves_exhausted_fence_after_pending_max_cleanup() {
        let definition = MobDefinition::explicit("placed-mixed-fence-exhaustion-repair");
        let pending_identity = AgentIdentity::from("pending-max");
        let committed_identity = AgentIdentity::from("committed-repair");
        let pending_max = test_placed_carrier(
            &definition.id,
            &pending_identity,
            Generation::INITIAL,
            FenceToken::new(u64::MAX),
            crate::ids::PlacedSpawnId::new(),
            false,
        );
        let committed = test_placed_carrier(
            &definition.id,
            &committed_identity,
            Generation::INITIAL,
            FenceToken::new(41),
            crate::ids::PlacedSpawnId::new(),
            true,
        );

        let (initial_plan, repairs) = classify_placed_spawn_recovery(
            &definition.id,
            &[],
            &[pending_max.clone(), committed.clone()],
        )
        .expect("Pending MAX cleanup and committed event repair coexist");
        assert_eq!(initial_plan.next_carrier_fence_token, 0);
        assert_eq!(repairs.len(), 1);
        assert!(initial_plan.entries.iter().any(|entry| {
            entry.record.spawn_id == pending_max.spawn_id
                && entry.disposition == PlacedCarrierRecoveryDisposition::PendingCleanup
        }));
        assert!(initial_plan.entries.iter().any(|entry| {
            entry.record.spawn_id == committed.spawn_id
                && entry.disposition == PlacedCarrierRecoveryDisposition::CommittedCurrent
        }));

        let repaired = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind: repairs[0].kind.clone(),
        };
        let (mut reloaded_plan, second_repairs) = classify_placed_spawn_recovery(
            &definition.id,
            &[repaired],
            std::slice::from_ref(&committed),
        )
        .expect("reload after Pending cleanup sees the repaired committed carrier");
        assert!(second_repairs.is_empty());
        assert_eq!(reloaded_plan.next_carrier_fence_token, 42);
        reloaded_plan.next_carrier_fence_token = combine_recovered_fence_token_seeds(
            reloaded_plan.next_carrier_fence_token,
            initial_plan.next_carrier_fence_token,
        );
        assert_eq!(
            reloaded_plan.next_carrier_fence_token, 0,
            "repair reload must not reopen allocation after MAX was consumed"
        );
    }

    #[tokio::test]
    async fn missing_owner_or_bound_host_rejects_repair_before_event_append() {
        let definition = MobDefinition::explicit("placed-repair-prerequisites");
        let identity = AgentIdentity::from("placed-worker");
        let record = test_placed_carrier(
            &definition.id,
            &identity,
            Generation::INITIAL,
            FenceToken::new(76),
            crate::ids::PlacedSpawnId::new(),
            true,
        );
        let events: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        let (plan, repairs) =
            classify_placed_spawn_recovery(&definition.id, &[], std::slice::from_ref(&record))
                .expect("committed carrier produces one deterministic repair");
        assert_eq!(repairs.len(), 1);

        for (label, authority) in vec![
            ("missing owner", seed_mob_authority()),
            ("missing host", {
                let mut authority = seed_mob_authority();
                recover_owner_bridge_session_authority(
                    &mut authority,
                    &record.operation_owner_session_id,
                    false,
                    false,
                    "test_repair_owner",
                )
                .expect("recover owner only");
                authority
            }),
            ("mismatched owner", {
                let mut authority = seed_mob_authority();
                recover_owner_bridge_session_authority(
                    &mut authority,
                    &meerkat_core::SessionId::new(),
                    false,
                    false,
                    "test_repair_wrong_owner",
                )
                .expect("recover mismatched owner");
                authority
                    .apply_signal(mob_dsl::MobMachineSignal::RecoverHostBinding {
                        host_id: mob_dsl::HostId(record.host_id.to_string()),
                        pubkey: mob_dsl::PeerSigningKey([9; 32]),
                        endpoint: mob_dsl::PeerAddress("tcp://127.0.0.1:4100".to_string()),
                        epoch: 1,
                        binding_generation: record.host_binding_generation,
                        protocol_min: 4,
                        protocol_max: 4,
                        engine_version: "placed-recovery-test-engine".to_string(),
                        durable_sessions: true,
                        autonomous_members: true,
                        hard_cancel_member: true,
                        tracked_input_cancel: true,
                        memory_store: true,
                        mcp: true,
                        resolvable_providers: BTreeSet::from(["anthropic".to_string()]),
                        approval_forwarding: false,
                        live_endpoint: None,
                    })
                    .expect("recover carrier host");
                authority
            }),
        ]
        .into_boxed_slice()
        {
            validate_repaired_placed_spawn_machine_authority(&authority, &plan.entries[0])
                .expect_err(label);
            assert!(
                events
                    .replay_all()
                    .await
                    .expect("replay event store")
                    .is_empty(),
                "{label}: repair must not append before authority validation"
            );
        }
    }

    #[test]
    fn seeded_authority_recovers_kickoff_lifecycle() {
        let definition = MobDefinition::explicit("test-mob");
        let identity = AgentIdentity::from("worker");
        let runtime_id = AgentRuntimeId::initial(identity.clone());
        let events = vec![
            MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::INITIAL,
                    FenceToken::new(1),
                    runtime_id,
                    ProfileName::from("worker"),
                )),
            },
            MobEvent {
                cursor: 2,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberKickoffUpdated {
                    member: identity.clone(),
                    kickoff: MobMemberKickoffSnapshot {
                        objective_id: None,
                        phase: MobMemberKickoffPhase::Pending,
                        error: None,
                        updated_at: UNIX_EPOCH,
                    },
                },
            },
        ];
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("durable kickoff replay should seed MobMachine");

        assert!(authority.state().member_kickoff_pending.contains(
            &crate::machines::mob_machine::AgentIdentity::from_domain(&identity,)
        ));
    }

    /// THE KICKOFF MARK OF A COLD ROW IS THE START'S OWN FACT. Each journal
    /// is replayed into MobMachine as a start replays it, and read cold.
    /// The journals end at each kickoff phase, and two go on to a reset row
    /// of an older store, at which a start drops the kickoff it held.
    /// The cold row says a kickoff is owed exactly when the machine then
    /// holds the member's kickoff pending or starting: the two it counts as
    /// work of the mob and wakes the member for.
    #[test]
    fn a_cold_row_marks_a_kickoff_owed_exactly_where_a_start_holds_it() {
        use MobMemberKickoffPhase as Phase;
        let definition = MobDefinition::explicit("test-mob");
        let identity = AgentIdentity::from("worker");
        let session = meerkat_core::types::SessionId::new();
        let seat = MobEventKind::MemberSpawned(
            MemberSpawnedEvent::new(
                identity.clone(),
                Generation::INITIAL,
                FenceToken::new(1),
                AgentRuntimeId::initial(identity.clone()),
                ProfileName::from("worker"),
            )
            .with_bridge_member_ref(Some(
                crate::event::MemberRef::from_bridge_session_id(session),
            )),
        );
        let kickoff = |phase: Phase| MobEventKind::MemberKickoffUpdated {
            member: identity.clone(),
            kickoff: MobMemberKickoffSnapshot {
                objective_id: None,
                phase,
                error: (phase == Phase::Failed).then(|| "refused".to_string()),
                updated_at: UNIX_EPOCH,
            },
        };
        let reset = MobEventKind::MemberReset {
            agent_identity: identity.clone(),
            previous_generation: Generation::INITIAL,
            new_generation: Generation::new(1),
            fence_token: FenceToken::new(2),
            agent_runtime_id: AgentRuntimeId::new(identity.clone(), Generation::new(1)),
        };
        let journals: Vec<(&str, Vec<MobEventKind>)> = vec![
            ("no kickoff row", vec![]),
            ("pending", vec![kickoff(Phase::Pending)]),
            (
                "starting",
                vec![kickoff(Phase::Pending), kickoff(Phase::Starting)],
            ),
            (
                "started",
                vec![
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    kickoff(Phase::Started),
                ],
            ),
            (
                "callback pending",
                vec![
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    kickoff(Phase::CallbackPending),
                ],
            ),
            (
                "failed",
                vec![
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    kickoff(Phase::Failed),
                ],
            ),
            (
                "cancelled",
                vec![kickoff(Phase::Pending), kickoff(Phase::Cancelled)],
            ),
            // A reset row of an older store (no path writes it now): a
            // start's replay of it clears every kickoff it held for the
            // member.
            (
                "pending, then a reset",
                vec![kickoff(Phase::Pending), reset.clone()],
            ),
            (
                "starting, then a reset",
                vec![
                    kickoff(Phase::Pending),
                    kickoff(Phase::Starting),
                    reset.clone(),
                ],
            ),
        ];
        let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(&identity);
        let mut readings = Vec::new();
        for (journal, tail) in journals {
            let events: Vec<MobEvent> = std::iter::once(seat.clone())
                .chain(tail)
                .zip(1..)
                .map(|(kind, cursor)| MobEvent {
                    cursor,
                    timestamp: Utc::now(),
                    mob_id: definition.id.clone(),
                    kind,
                })
                .collect();
            let mut authority = seed_mob_authority();
            seed_mob_authority_sync_from_events(
                &mut authority,
                &events,
                &definition,
                false,
                &BTreeSet::new(),
            )
            .unwrap_or_else(|error| panic!("{journal}: a start replays the journal: {error}"));
            let state = authority.state();
            let held = state.member_kickoff_pending.contains(&dsl_identity)
                || state.member_kickoff_starting.contains(&dsl_identity);
            let rows = crate::roster::Roster::stored_members(&events, &[]);
            assert_eq!(rows.len(), 1, "{journal}: {rows:?}");
            readings.push((journal, held, rows[0].kickoff_owed));
        }
        println!("ROW journal, the start holds the kickoff owed, the cold row: {readings:?}");
        for (journal, held, cold) in &readings {
            assert_eq!(cold, held, "{journal}: {readings:?}");
        }
        assert_eq!(
            readings
                .iter()
                .map(|(_, held, _)| *held)
                .collect::<Vec<_>>(),
            [false, true, true, false, false, false, false, false, false],
            "what a start holds, the control: {readings:?}"
        );
    }

    /// The endpoint of `identity` that carries the key `key` under the
    /// member's own name and address.
    fn member_endpoint_with_key(
        definition: &MobDefinition,
        identity: &AgentIdentity,
        key: [u8; 32],
    ) -> meerkat_core::comms::TrustedPeerDescriptor {
        let comms_name = format!("{}/worker/{identity}", definition.id);
        meerkat_core::comms::TrustedPeerDescriptor {
            peer_id: meerkat_comms::PubKey::new(key).to_peer_id(),
            name: meerkat_core::comms::PeerName::new(comms_name.clone()).expect("a peer name"),
            address: meerkat_core::comms::PeerAddress::parse(format!("inproc://{comms_name}"))
                .expect("an address"),
            pubkey: key,
        }
    }

    /// A `MemberSpawned` row of `identity` (generation 0) whose endpoint
    /// carries the key `key` under the member's own name and address.
    fn member_spawned_row_with_key(
        definition: &MobDefinition,
        cursor: u64,
        identity: &AgentIdentity,
        key: [u8; 32],
    ) -> MobEvent {
        let endpoint = member_endpoint_with_key(definition, identity, key);
        MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind: MobEventKind::MemberSpawned(
                MemberSpawnedEvent::new(
                    identity.clone(),
                    Generation::INITIAL,
                    FenceToken::new(cursor),
                    AgentRuntimeId::initial(identity.clone()),
                    ProfileName::from("worker"),
                )
                .with_member_peer_endpoint(Some(endpoint)),
            ),
        }
    }

    /// A journal whose second `MemberSpawned` row carries the endpoint key
    /// of the first row's member (an earlier release wrote the row before
    /// MobMachine refused the endpoint) replays: the first member keeps the
    /// endpoint, and the second is recorded a restore failure, with no
    /// endpoint.
    #[test]
    fn seeded_authority_replays_a_row_of_another_members_key_as_a_restore_failure() {
        let definition = MobDefinition::explicit("test-shared-key-mob");
        let (holder, second) = (AgentIdentity::from("alice"), AgentIdentity::from("carol"));
        let key = [7u8; 32];
        let events = vec![
            member_spawned_row_with_key(&definition, 1, &holder, key),
            member_spawned_row_with_key(&definition, 2, &second, key),
        ];
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("a row that carries another member's key must not fail the replay");

        let state = authority.state();
        let (dsl_holder, dsl_second) = (
            mob_dsl::AgentIdentity::from_domain(&holder),
            mob_dsl::AgentIdentity::from_domain(&second),
        );
        assert!(
            state.member_peer_endpoints.contains_key(&dsl_holder),
            "the first member keeps its endpoint"
        );
        assert!(!state.member_restore_failures.contains_key(&dsl_holder));
        assert!(
            state.identity_to_runtime.contains_key(&dsl_second),
            "the second member stays a member"
        );
        assert!(
            !state.member_peer_endpoints.contains_key(&dsl_second)
                && !state.member_peer_ids.contains_key(&dsl_second),
            "the second member holds no endpoint"
        );
        let reason = state
            .member_restore_failures
            .get(&dsl_second)
            .expect("the second member is recorded a restore failure");
        let peer_id = meerkat_comms::PubKey::new(key).to_peer_id().to_string();
        assert!(
            reason.contains("carol") && !reason.contains("alice") && !reason.contains(&peer_id),
            "the reason names the broken member alone, without the holder or the peer id: {reason}"
        );
    }

    /// Every other refusal of a row's endpoint still fails the replay: a row
    /// whose endpoint generation is not its incarnation's is refused by
    /// MobMachine with no other member holding its key, and with one holding
    /// a different key.
    #[test]
    fn seeded_authority_still_fails_on_an_endpoint_row_refused_for_another_reason() {
        let definition = MobDefinition::explicit("test-endpoint-refusal-mob");
        let (holder, second) = (AgentIdentity::from("alice"), AgentIdentity::from("carol"));
        let mismatched = |cursor: u64, key: [u8; 32]| {
            let mut row = member_spawned_row_with_key(&definition, cursor, &second, key);
            let MobEventKind::MemberSpawned(spawned) = &mut row.kind else {
                unreachable!("a MemberSpawned row");
            };
            // The endpoint signal carries the row's generation; the
            // incarnation it names was recovered at generation 0.
            spawned.generation = Generation::new(1);
            row
        };
        for (label, events) in [
            ("no other member", vec![mismatched(1, [9u8; 32])]),
            (
                "another member with its own key",
                vec![
                    member_spawned_row_with_key(&definition, 1, &holder, [7u8; 32]),
                    mismatched(2, [9u8; 32]),
                ],
            ),
        ] {
            let mut authority = seed_mob_authority();
            let error = seed_mob_authority_sync_from_events(
                &mut authority,
                &events,
                &definition,
                false,
                &BTreeSet::new(),
            )
            .expect_err(label);
            assert!(
                error
                    .to_string()
                    .contains("recover_member_spawned_peer_endpoint"),
                "{label}: the endpoint signal's own refusal fails the replay: {error}"
            );
        }
    }

    /// The rows of a member that was spawned on the key `spawned_on` and
    /// whose recovered session binding then moved it to the key `moved_to`:
    /// MobMachine keeps `spawned_on` as the member's prior endpoint.
    fn rows_of_a_member_moved_to_another_key(
        definition: &MobDefinition,
        cursor: u64,
        identity: &AgentIdentity,
        spawned_on: [u8; 32],
        moved_to: [u8; 32],
    ) -> [MobEvent; 2] {
        let session = meerkat_core::types::SessionId::new();
        let mut spawned = member_spawned_row_with_key(definition, cursor, identity, spawned_on);
        let MobEventKind::MemberSpawned(row) = &mut spawned.kind else {
            unreachable!("a MemberSpawned row");
        };
        row.bridge_member_ref = Some(crate::event::MemberRef::from_bridge_session_id(
            session.clone(),
        ));
        let moved = MobEvent {
            cursor: cursor + 1,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind: MobEventKind::MemberSessionBindingRecovered(
                crate::event::MemberSessionBindingRecoveredEvent::new(
                    identity.clone(),
                    AgentRuntimeId::initial(identity.clone()),
                    session,
                )
                .with_member_peer_endpoint(Some(member_endpoint_with_key(
                    definition, identity, moved_to,
                ))),
            ),
        };
        [spawned, moved]
    }

    /// What the replay does today with a refused endpoint row while another
    /// member holds the row's key, pinned: it asks who holds the key, not
    /// why MobMachine refused, so the row's member is recorded a restore
    /// failure with the key-held reason, holds no endpoint, and the replay
    /// goes on. That covers a row MobMachine refuses for a second reason
    /// too (an endpoint generation that is not its incarnation's) and a key
    /// its holder carries as a prior endpoint. The row without any holder
    /// still fails the replay
    /// (`seeded_authority_still_fails_on_an_endpoint_row_refused_for_another_reason`).
    #[test]
    fn seeded_authority_replays_every_refused_endpoint_row_as_a_restore_failure_while_another_member_holds_its_key()
     {
        let definition = MobDefinition::explicit("test-key-holder-mob");
        let (holder, second) = (AgentIdentity::from("alice"), AgentIdentity::from("carol"));
        let (key, later_key) = ([7u8; 32], [8u8; 32]);
        let mismatched = {
            let mut row = member_spawned_row_with_key(&definition, 2, &second, key);
            let MobEventKind::MemberSpawned(spawned) = &mut row.kind else {
                unreachable!("a MemberSpawned row");
            };
            spawned.generation = Generation::new(1);
            row
        };
        let [holder_spawned, holder_moved] =
            rows_of_a_member_moved_to_another_key(&definition, 1, &holder, key, later_key);
        for (label, events, holder_key) in [
            (
                "a second refusal reason and a holder of the same key",
                vec![
                    member_spawned_row_with_key(&definition, 1, &holder, key),
                    mismatched,
                ],
                key,
            ),
            (
                "a holder through a prior endpoint",
                vec![
                    holder_spawned,
                    holder_moved,
                    member_spawned_row_with_key(&definition, 3, &second, key),
                ],
                later_key,
            ),
        ] {
            let mut authority = seed_mob_authority();
            seed_mob_authority_sync_from_events(
                &mut authority,
                &events,
                &definition,
                false,
                &BTreeSet::new(),
            )
            .unwrap_or_else(|error| panic!("{label}: the replay goes on: {error}"));

            let state = authority.state();
            let (dsl_holder, dsl_second) = (
                mob_dsl::AgentIdentity::from_domain(&holder),
                mob_dsl::AgentIdentity::from_domain(&second),
            );
            assert_eq!(
                state.member_peer_endpoints.get(&dsl_holder),
                Some(&mob_dsl::MemberPeerEndpoint::from(
                    &member_endpoint_with_key(&definition, &holder, holder_key)
                )),
                "{label}: the holder keeps its endpoint"
            );
            assert!(
                !state.member_restore_failures.contains_key(&dsl_holder),
                "{label}: the holder is not broken"
            );
            assert!(
                state.identity_to_runtime.contains_key(&dsl_second)
                    && !state.member_peer_endpoints.contains_key(&dsl_second)
                    && !state.member_peer_ids.contains_key(&dsl_second),
                "{label}: the row's member stays a member and holds no endpoint"
            );
            assert_eq!(
                state.member_restore_failures.get(&dsl_second),
                Some(&member_endpoint_key_held_reason(&second)),
                "{label}: the row's member is recorded the key-held restore failure"
            );
        }
    }

    /// A start states its restore failures to MobMachine. Once the mob is no
    /// longer Running, the one failure MobMachine already holds with the same
    /// reason (the replay recorded it) is not stated again; a failure it
    /// holds with another reason, and one it does not hold, are stated and
    /// refused, so the start fails closed. A Running start states them all.
    #[test]
    fn a_start_states_no_restore_failure_twice_to_a_mob_that_is_no_longer_running() {
        let definition = MobDefinition::explicit("test-restore-failure-stopped-mob");
        let (holder, second) = (AgentIdentity::from("alice"), AgentIdentity::from("carol"));
        let key = [7u8; 32];
        let events = vec![
            member_spawned_row_with_key(&definition, 1, &holder, key),
            member_spawned_row_with_key(&definition, 2, &second, key),
        ];
        let mut authority = seed_mob_authority();
        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("the journal replays");
        let reason = member_endpoint_key_held_reason(&second);
        assert_eq!(
            authority
                .state()
                .member_restore_failures
                .get(&mob_dsl::AgentIdentity::from_domain(&second)),
            Some(&reason),
            "the replay recorded the row's member its restore failure"
        );
        let diagnostic = |member: &AgentIdentity, reason: &str| {
            HashMap::from([(
                member.clone(),
                crate::runtime::handle::RestoreFailureDiagnostic {
                    bridge_session_id: None,
                    reason: reason.to_string(),
                    hold: None,
                    cause_data: None,
                    registration_refusal: None,
                },
            )])
        };

        let epoch = authority.state().topology_epoch;
        seed_mob_authority_restore_failures(&mut authority, &diagnostic(&second, &reason))
            .expect("a Running start states the failure again");
        assert_ne!(
            authority.state().topology_epoch,
            epoch,
            "a Running start states the failure to MobMachine, which takes it"
        );

        finish_seeded_mob_authority_phase(&mut authority, MobState::Stopped)
            .expect("the mob was stopped");
        let epoch = authority.state().topology_epoch;
        seed_mob_authority_restore_failures(&mut authority, &diagnostic(&second, &reason))
            .expect("the failure MobMachine holds is not stated to a stopped mob again");
        assert_eq!(
            authority.state().topology_epoch,
            epoch,
            "nothing is stated to the stopped mob"
        );
        assert_eq!(
            authority
                .state()
                .member_restore_failures
                .get(&mob_dsl::AgentIdentity::from_domain(&second)),
            Some(&reason),
            "MobMachine holds the failure as the replay recorded it"
        );
        for (label, member, stated) in [
            ("held with another reason", &second, "another reason"),
            ("not held", &holder, reason.as_str()),
        ] {
            let error =
                seed_mob_authority_restore_failures(&mut authority, &diagnostic(member, stated))
                    .expect_err(label);
            assert!(
                error.to_string().contains("phase Stopped"),
                "{label}: a stopped mob refuses the failure: {error}"
            );
        }
    }

    /// `member_endpoint_key_holder` is the shell's reading of the one rule
    /// MobMachine refuses an endpoint by (`peer_id_available_for_identity`),
    /// which the shell cannot call. For a member that holds no endpoint the
    /// two must agree: MobMachine refuses the endpoint, at a replay and at a
    /// spawn, exactly when the lookup names another member, whether that
    /// member holds the key now or as a prior endpoint. A member's own
    /// current endpoint is admitted and has no other holder. This row fails
    /// when MobMachine's rule and the lookup drift apart.
    #[test]
    fn member_endpoint_key_holder_agrees_with_mobmachines_refusal_of_an_endpoint() {
        let definition = MobDefinition::explicit("test-key-holder-agreement-mob");
        let (moved, settled, unkeyed) = (
            AgentIdentity::from("alice"),
            AgentIdentity::from("dave"),
            AgentIdentity::from("carol"),
        );
        let (prior_key, current_key, settled_key, free_key) =
            ([7u8; 32], [8u8; 32], [9u8; 32], [10u8; 32]);
        let [moved_spawned, moved_binding] =
            rows_of_a_member_moved_to_another_key(&definition, 1, &moved, prior_key, current_key);
        let events = vec![
            moved_spawned,
            moved_binding,
            member_spawned_row_with_key(&definition, 3, &settled, settled_key),
            MobEvent {
                cursor: 4,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    unkeyed.clone(),
                    Generation::INITIAL,
                    FenceToken::new(4),
                    AgentRuntimeId::initial(unkeyed.clone()),
                    ProfileName::from("worker"),
                )),
            },
        ];
        let mut authority = seed_mob_authority();
        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("the journal replays");
        assert!(
            authority
                .state()
                .member_prior_peer_endpoints
                .contains_key(&mob_dsl::AgentIdentity::from_domain(&moved)),
            "the moved member carries its first key as a prior endpoint"
        );

        for (label, identity, fence, key, refused) in [
            (
                "another member's current key",
                &unkeyed,
                4,
                current_key,
                true,
            ),
            ("another member's prior key", &unkeyed, 4, prior_key, true),
            ("a third member's key", &unkeyed, 4, settled_key, true),
            ("a key no member holds", &unkeyed, 4, free_key, false),
            (
                "the member's own current key",
                &settled,
                3,
                settled_key,
                false,
            ),
        ] {
            let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
            let peer_endpoint = mob_dsl::MemberPeerEndpoint::from(&member_endpoint_with_key(
                &definition,
                identity,
                key,
            ));
            let runtime_id =
                mob_dsl::AgentRuntimeId::from_domain(&AgentRuntimeId::initial(identity.clone()));
            let replay_refused = authority
                .prepare_authority()
                .apply_signal(
                    mob_dsl::MobMachineSignal::RecoverSpawnedMemberPeerEndpoint {
                        agent_identity: dsl_identity.clone(),
                        agent_runtime_id: runtime_id.clone(),
                        fence_token: mob_dsl::FenceToken::from_domain(FenceToken::new(fence)),
                        generation: mob_dsl::Generation::from_domain(Generation::INITIAL),
                        peer_endpoint: peer_endpoint.clone(),
                    },
                )
                .is_err();
            let spawn_refused = mob_dsl::MobMachineMutator::apply(
                &mut authority.prepare_authority(),
                mob_dsl::MobMachineInput::RegisterMemberPeer {
                    agent_identity: dsl_identity.clone(),
                    agent_runtime_id: runtime_id,
                    generation: mob_dsl::Generation::from_domain(Generation::INITIAL),
                    fence_token: mob_dsl::FenceToken::from_domain(FenceToken::new(fence)),
                    peer_endpoint: peer_endpoint.clone(),
                },
            )
            .is_err();
            let holder =
                member_endpoint_key_holder(authority.state(), &dsl_identity, &peer_endpoint);
            assert_eq!(
                (replay_refused, spawn_refused, holder.is_some()),
                (refused, refused, refused),
                "{label}: MobMachine's refusal (at a replay, at a spawn) and the lookup's holder ({holder:?}) agree"
            );
        }
    }

    /// The rule by which a start breaks one member instead of failing: a
    /// live endpoint MobMachine refused is the key-held case only while
    /// another member holds its transport key. Then the reason names the
    /// refused member alone; with no holder, or for the member's own key,
    /// there is no such reason and the start keeps its own answer.
    #[test]
    fn a_start_reads_a_refused_live_endpoint_as_key_held_only_while_another_member_holds_its_key() {
        let definition = MobDefinition::explicit("test-live-endpoint-key-held-mob");
        let (holder, second) = (AgentIdentity::from("alice"), AgentIdentity::from("carol"));
        let (held_key, own_key, free_key) = ([7u8; 32], [8u8; 32], [9u8; 32]);
        let events = vec![
            member_spawned_row_with_key(&definition, 1, &holder, held_key),
            member_spawned_row_with_key(&definition, 2, &second, own_key),
        ];
        let mut authority = seed_mob_authority();
        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("the journal replays");
        let key_held = |key: [u8; 32]| {
            seeded_member_endpoint_key_held_reason(
                authority.state(),
                &definition.id,
                &second,
                &member_endpoint_with_key(&definition, &second, key),
            )
        };

        let reason = key_held(held_key).expect("another member holds the key");
        assert_eq!(reason, member_endpoint_key_held_reason(&second));
        let peer_id = meerkat_comms::PubKey::new(held_key)
            .to_peer_id()
            .to_string();
        assert!(
            reason.contains("carol") && !reason.contains("alice") && !reason.contains(&peer_id),
            "the reason names the refused member alone, without the holder or the peer id: {reason}"
        );
        assert_eq!(key_held(free_key), None, "no member holds the key");
        assert_eq!(key_held(own_key), None, "the key is the member's own");
    }

    #[test]
    fn seeded_authority_reset_requires_exact_event_tuple_and_clears_old_kickoff() {
        let definition = MobDefinition::explicit("test-reset-mob");
        let identity = AgentIdentity::from("worker");
        for (label, phase, error) in [
            ("pending", MobMemberKickoffPhase::Pending, None),
            ("starting", MobMemberKickoffPhase::Starting, None),
            (
                "callback-pending",
                MobMemberKickoffPhase::CallbackPending,
                None,
            ),
            ("started", MobMemberKickoffPhase::Started, None),
            (
                "failed",
                MobMemberKickoffPhase::Failed,
                Some("old kickoff failure".to_string()),
            ),
            ("cancelled", MobMemberKickoffPhase::Cancelled, None),
        ] {
            let runtime_v0 = AgentRuntimeId::initial(identity.clone());
            let runtime_v1 = AgentRuntimeId::new(identity.clone(), Generation::new(1));
            let events = vec![
                MobEvent {
                    cursor: 1,
                    timestamp: Utc::now(),
                    mob_id: definition.id.clone(),
                    kind: MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                        identity.clone(),
                        Generation::INITIAL,
                        FenceToken::new(1),
                        runtime_v0,
                        ProfileName::from("worker"),
                    )),
                },
                MobEvent {
                    cursor: 2,
                    timestamp: Utc::now(),
                    mob_id: definition.id.clone(),
                    kind: MobEventKind::MemberKickoffUpdated {
                        member: identity.clone(),
                        kickoff: MobMemberKickoffSnapshot {
                            objective_id: None,
                            phase,
                            error,
                            updated_at: UNIX_EPOCH,
                        },
                    },
                },
                MobEvent {
                    cursor: 3,
                    timestamp: Utc::now(),
                    mob_id: definition.id.clone(),
                    kind: MobEventKind::MemberReset {
                        agent_identity: identity.clone(),
                        previous_generation: Generation::INITIAL,
                        new_generation: Generation::new(1),
                        fence_token: FenceToken::new(2),
                        agent_runtime_id: runtime_v1.clone(),
                    },
                },
            ];
            let mut authority = seed_mob_authority();

            seed_mob_authority_sync_from_events(
                &mut authority,
                &events,
                &definition,
                false,
                &BTreeSet::new(),
            )
            .unwrap_or_else(|cause| panic!("{label}: valid reset replay failed: {cause}"));

            let dsl_identity = crate::machines::mob_machine::AgentIdentity::from_domain(&identity);
            assert_eq!(
                authority.state().identity_to_runtime.get(&dsl_identity),
                Some(&crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &runtime_v1
                )),
                "{label}"
            );
            assert_eq!(
                authority
                    .state()
                    .identity_runtime_generations
                    .get(&dsl_identity),
                Some(&crate::machines::mob_machine::Generation(1)),
                "{label}"
            );
            assert_eq!(
                authority
                    .state()
                    .identity_runtime_fence_tokens
                    .get(&dsl_identity),
                Some(&crate::machines::mob_machine::FenceToken(2)),
                "{label}"
            );
            assert!(
                !authority
                    .state()
                    .member_kickoff_pending
                    .contains(&dsl_identity)
                    && !authority
                        .state()
                        .member_kickoff_starting
                        .contains(&dsl_identity)
                    && !authority
                        .state()
                        .member_kickoff_callback_pending
                        .contains(&dsl_identity)
                    && !authority
                        .state()
                        .member_kickoff_started
                        .contains(&dsl_identity)
                    && !authority
                        .state()
                        .member_kickoff_failed
                        .contains(&dsl_identity)
                    && !authority
                        .state()
                        .member_kickoff_cancelled
                        .contains(&dsl_identity)
                    && !authority
                        .state()
                        .member_kickoff_error
                        .contains_key(&dsl_identity),
                "{label}: reset replay must clear every prior kickoff fact"
            );
        }
    }

    #[test]
    fn seeded_authority_rejects_malformed_member_reset_events_before_machine_replay() {
        let definition = MobDefinition::explicit("test-malformed-reset-mob");
        let identity = AgentIdentity::from("worker");
        let other_identity = AgentIdentity::from("other-worker");
        let cases = [
            (
                "identity mismatch",
                identity.clone(),
                Generation::INITIAL,
                Generation::new(1),
                AgentRuntimeId::new(other_identity, Generation::new(1)),
                "does not match runtime identity",
            ),
            (
                "runtime generation mismatch",
                identity.clone(),
                Generation::INITIAL,
                Generation::new(1),
                AgentRuntimeId::new(identity.clone(), Generation::new(2)),
                "does not match runtime generation",
            ),
            (
                "equal generation",
                identity.clone(),
                Generation::INITIAL,
                Generation::INITIAL,
                AgentRuntimeId::initial(identity.clone()),
                "does not ascend",
            ),
            (
                "regressed generation",
                identity.clone(),
                Generation::new(1),
                Generation::INITIAL,
                AgentRuntimeId::initial(identity.clone()),
                "does not ascend",
            ),
            (
                "wrapped generation",
                identity.clone(),
                Generation::new(u64::MAX),
                Generation::INITIAL,
                AgentRuntimeId::initial(identity.clone()),
                "does not ascend",
            ),
        ];

        for (label, event_identity, previous, next, runtime, expected) in cases {
            let events = vec![MobEvent {
                cursor: 1,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind: MobEventKind::MemberReset {
                    agent_identity: event_identity,
                    previous_generation: previous,
                    new_generation: next,
                    fence_token: FenceToken::new(2),
                    agent_runtime_id: runtime,
                },
            }];
            let mut authority = seed_mob_authority();
            let error = seed_mob_authority_sync_from_events(
                &mut authority,
                &events,
                &definition,
                false,
                &BTreeSet::new(),
            )
            .expect_err(label);
            assert!(
                error.to_string().contains(expected),
                "{label}: unexpected error: {error}"
            );
        }
    }

    fn host_revoke_event(
        mob_id: &MobId,
        cursor: u64,
        operation_id: &str,
        confirmed: bool,
    ) -> MobEvent {
        MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: mob_id.clone(),
            kind: if confirmed {
                MobEventKind::RemoteHostRevokeConfirmed {
                    operation_id: operation_id.to_string(),
                    host_id: "host-peer".to_string(),
                    epoch: 7,
                    binding_generation: 1,
                }
            } else {
                MobEventKind::RemoteHostRevokeStarted {
                    operation_id: operation_id.to_string(),
                    host_id: "host-peer".to_string(),
                    epoch: 7,
                    binding_generation: 1,
                }
            },
        }
    }

    #[tokio::test]
    async fn recovered_host_revoke_retries_before_and_after_proof_then_closes_after_local_terminal()
    {
        let mob_id = MobId::from("recovered-host-revoke");
        let operation_id = meerkat_core::time_compat::new_uuid_v7().to_string();
        let metadata = Arc::new(InMemoryMobRuntimeMetadataStore::new());
        let record = crate::store::sample_mob_host_authority_record("host-peer", 7);
        let authority = crate::store::mob_host_authority_persistence_authority_for_record(&record)
            .expect("host authority witness");
        metadata
            .put_mob_host_authority(&mob_id, &record, &authority)
            .await
            .expect("seed host authority");
        let events: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        let started = host_revoke_event(&mob_id, 1, &operation_id, false);

        assert_eq!(
            MobBuilder::prepare_recovered_host_revocations(
                metadata.clone(),
                events.clone(),
                &mob_id,
                std::slice::from_ref(&started),
            )
            .await
            .expect("crash before remote proof remains retryable"),
            vec!["host-peer".to_string()],
        );

        let confirmed = host_revoke_event(&mob_id, 2, &operation_id, true);
        assert_eq!(
            MobBuilder::prepare_recovered_host_revocations(
                metadata.clone(),
                events.clone(),
                &mob_id,
                &[started.clone(), confirmed.clone()],
            )
            .await
            .expect("crash after remote proof still retries local convergence"),
            vec!["host-peer".to_string()],
        );

        let empty_metadata: Arc<dyn MobRuntimeMetadataStore> =
            Arc::new(InMemoryMobRuntimeMetadataStore::new());
        assert!(
            MobBuilder::prepare_recovered_host_revocations(
                empty_metadata,
                events.clone(),
                &mob_id,
                &[started, confirmed],
            )
            .await
            .expect("missing authority after proof means local terminal holds")
            .is_empty()
        );
        assert!(
            events
                .replay_all()
                .await
                .expect("completion events")
                .iter()
                .any(|event| matches!(
                    &event.kind,
                    MobEventKind::RemoteHostRevokeCompleted {
                        operation_id: completed,
                        host_id,
                        epoch: 7,
                        binding_generation: 1,
                    } if completed == &operation_id && host_id == "host-peer"
                )),
            "recovery closes the exact op before a later same-epoch rebind can be exposed"
        );
    }

    fn terminal_preserving_respawn_gap_events(definition: &MobDefinition) -> Vec<MobEvent> {
        let retiring = AgentIdentity::from("alpha");
        let peer = AgentIdentity::from("beta");
        let generation = Generation::INITIAL;
        let retiring_runtime = AgentRuntimeId::new(retiring.clone(), generation);
        let event = |cursor, kind| MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind,
        };
        vec![
            event(
                1,
                MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    retiring.clone(),
                    generation,
                    FenceToken::new(7),
                    retiring_runtime.clone(),
                    ProfileName::from("worker"),
                )),
            ),
            event(
                2,
                MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    peer.clone(),
                    generation,
                    FenceToken::new(9),
                    AgentRuntimeId::new(peer.clone(), generation),
                    ProfileName::from("worker"),
                )),
            ),
            event(
                3,
                MobEventKind::MembersWired {
                    a: retiring.clone(),
                    b: peer,
                },
            ),
            event(
                4,
                MobEventKind::MemberRetirementStarted {
                    agent_identity: retiring.clone(),
                    agent_runtime_id: retiring_runtime,
                    generation,
                    role: ProfileName::from("worker"),
                    releasing: None,
                    session_id: None,
                    retiring_peer_endpoint: None,
                    preserve_machine_topology: true,
                    rotation: None,
                    cause: None,
                },
            ),
            event(
                5,
                MobEventKind::MemberRetired {
                    agent_identity: retiring,
                    generation,
                    role: ProfileName::from("worker"),
                    session_archived: false,
                    facts: crate::event::MemberRetiredFacts::default(),
                },
            ),
        ]
    }

    async fn persist_event_kinds(
        store: &InMemoryMobEventStore,
        mob_id: &MobId,
        events: &[MobEvent],
    ) -> Vec<MobEvent> {
        store
            .append_batch(
                events
                    .iter()
                    .map(|event| NewMobEvent {
                        mob_id: mob_id.clone(),
                        timestamp: None,
                        kind: event.kind.clone(),
                    })
                    .collect(),
            )
            .await
            .expect("persist test mob events")
    }

    fn generation_test_spawned_event(
        mob_id: &MobId,
        cursor: u64,
        identity: &AgentIdentity,
        generation: u64,
    ) -> MobEvent {
        let generation = Generation::new(generation);
        test_event(
            mob_id,
            cursor,
            MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                identity.clone(),
                generation,
                FenceToken::new(cursor),
                AgentRuntimeId::new(identity.clone(), generation),
                ProfileName::from("worker"),
            )),
        )
    }

    fn next_minted_generation(
        authority: &mut crate::machines::mob_machine::MobMachineAuthority,
        identity: &AgentIdentity,
    ) -> u64 {
        let transition = apply_seeded_mob_input_transition(
            authority,
            mob_dsl::MobMachineInput::ComputeRespawnGeneration {
                agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
            },
            "test_compute_respawn_generation",
        )
        .expect("compute the next generation");
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::RespawnGenerationComputed {
                    next_generation, ..
                } => Some(next_generation.0),
                _ => None,
            })
            .expect("the machine emits the next generation")
    }

    /// The generation high-water folds every reset epoch and every kind that
    /// names a member generation, and no host binding generation.
    #[test]
    fn identity_generation_highwaters_fold_the_whole_history() {
        let definition = MobDefinition::explicit("generation-highwater-fold");
        let mob_id = &definition.id;
        let alpha = AgentIdentity::from("alpha");
        let events = vec![
            generation_test_spawned_event(mob_id, 1, &alpha, 0),
            generation_test_spawned_event(mob_id, 2, &alpha, 3),
            retired_event(mob_id, 3, &alpha, Generation::new(3)),
            test_event(mob_id, 4, MobEventKind::MobReset),
            generation_test_spawned_event(mob_id, 5, &alpha, 0),
            test_event(
                mob_id,
                6,
                MobEventKind::RemoteTurnObligationRecorded {
                    obligation: test_remote_turn_obligation(),
                },
            ),
            test_event(
                mob_id,
                7,
                MobEventKind::RemoteHostRevokeStarted {
                    operation_id: "revoke-op".to_string(),
                    host_id: "host-a".to_string(),
                    epoch: 1,
                    binding_generation: 9,
                },
            ),
        ];
        let highwaters = identity_generation_highwaters(&events);
        assert_eq!(highwaters.get(&alpha), Some(&Generation::new(3)));
        assert_eq!(
            highwaters.get(&AgentIdentity::from("placed-worker")),
            Some(&Generation::new(2)),
            "a remote-turn obligation names its member generation"
        );
        assert_eq!(
            highwaters.len(),
            2,
            "a host binding generation is another counter: {highwaters:?}"
        );
    }

    /// A resumed machine mints above every generation the whole history used,
    /// the same as the machine that never restarted, also when its last reset
    /// epoch already reused a lower generation (a store a 0.9.3 restart left).
    #[test]
    fn resumed_machine_mints_above_every_pre_reset_generation() {
        let definition = MobDefinition::explicit("generation-highwater-resume");
        let mob_id = &definition.id;
        let alpha = AgentIdentity::from("alpha");
        let beta = AgentIdentity::from("beta");
        let reset_history = vec![
            generation_test_spawned_event(mob_id, 1, &alpha, 0),
            retired_event(mob_id, 2, &alpha, Generation::INITIAL),
            test_event(mob_id, 3, MobEventKind::MobReset),
        ];

        // The machine that never restarted keeps alpha's history through the
        // reset (seeding treats MobReset as a no-op, as ResetToRunning does).
        let mut never_restarted = seed_mob_authority();
        seed_mob_authority_sync_from_events(
            &mut never_restarted,
            &reset_history,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("seed the whole history");
        assert_eq!(next_minted_generation(&mut never_restarted, &alpha), 1);

        // Resume replays only the last reset epoch, which names no alpha.
        let mut epoch_only = seed_mob_authority();
        seed_mob_authority_sync_from_events(
            &mut epoch_only,
            &reset_history[3..],
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("seed the last reset epoch");
        assert_eq!(
            next_minted_generation(&mut epoch_only, &alpha),
            0,
            "without the high-water a restored machine reuses alpha's generation"
        );

        let mut resumed = seed_mob_authority();
        recover_identity_generation_highwaters(&mut resumed, &reset_history)
            .expect("recover the generation high-water");
        seed_mob_authority_sync_from_events(
            &mut resumed,
            &reset_history[3..],
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("seed the last reset epoch after the high-water");
        assert_eq!(
            next_minted_generation(&mut resumed, &alpha),
            1,
            "the restored machine mints what the machine that never restarted mints"
        );

        // A 0.9.3 restart already re-spawned beta at its pre-reset generation
        // in the last epoch. That store still resumes, and beta mints above
        // its pre-reset high-water.
        let mut reused_history = vec![
            generation_test_spawned_event(mob_id, 1, &beta, 0),
            generation_test_spawned_event(mob_id, 2, &beta, 1),
            retired_event(mob_id, 3, &beta, Generation::new(1)),
            test_event(mob_id, 4, MobEventKind::MobReset),
        ];
        reused_history.push(generation_test_spawned_event(mob_id, 5, &beta, 0));
        let mut legacy = seed_mob_authority();
        recover_identity_generation_highwaters(&mut legacy, &reused_history)
            .expect("recover the generation high-water");
        seed_mob_authority_sync_from_events(
            &mut legacy,
            &reused_history[4..],
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("a store whose last epoch reused a generation still resumes");
        assert_eq!(next_minted_generation(&mut legacy, &beta), 2);
        assert_eq!(
            next_minted_generation(&mut legacy, &AgentIdentity::from("gamma")),
            0
        );
    }

    /// The replay sees only the events after the last reset, so it accepts any
    /// ascending generation. alpha's first generation there continues its
    /// pre-reset history; beta's store reused generation 0 after a restart,
    /// and its next reset went above the high-water. The exact-successor rule
    /// refused both, so such a mob could not resume.
    #[test]
    fn epoch_replay_accepts_every_ascending_generation() {
        let definition = MobDefinition::explicit("generation-replay-ascends");
        let mob_id = &definition.id;
        let alpha = AgentIdentity::from("alpha");
        let beta = AgentIdentity::from("beta");
        let reset_beta = |cursor: u64, previous: u64, next: u64| {
            test_event(
                mob_id,
                cursor,
                MobEventKind::MemberReset {
                    agent_identity: beta.clone(),
                    previous_generation: Generation::new(previous),
                    new_generation: Generation::new(next),
                    fence_token: FenceToken::new(cursor),
                    agent_runtime_id: AgentRuntimeId::new(beta.clone(), Generation::new(next)),
                },
            )
        };
        let history = vec![
            generation_test_spawned_event(mob_id, 1, &alpha, 0),
            generation_test_spawned_event(mob_id, 2, &beta, 0),
            reset_beta(3, 0, 1),
            retired_event(mob_id, 4, &beta, Generation::new(1)),
            test_event(mob_id, 5, MobEventKind::MobReset),
            generation_test_spawned_event(mob_id, 6, &alpha, 1),
            generation_test_spawned_event(mob_id, 7, &beta, 0),
            reset_beta(8, 0, 2),
        ];
        let mut resumed = seed_mob_authority();
        recover_identity_generation_highwaters(&mut resumed, &history)
            .expect("recover the generation high-water");
        seed_mob_authority_sync_from_events(
            &mut resumed,
            &history[5..],
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("the last reset epoch replays every ascending generation");
        assert_eq!(next_minted_generation(&mut resumed, &alpha), 2);
        assert_eq!(next_minted_generation(&mut resumed, &beta), 3);
    }

    /// The recovery signal is accepted only before the seal, and it inserts or
    /// raises, never lowers.
    #[test]
    fn generation_highwater_recovery_closes_at_the_seal_and_never_lowers() {
        let alpha = mob_dsl::AgentIdentity::from_domain(&AgentIdentity::from("alpha"));
        let recover = |authority: &mut crate::machines::mob_machine::MobMachineAuthority,
                       value: u64| {
            authority.apply_signal(
                mob_dsl::MobMachineSignal::RecoverIdentityGenerationHighwater {
                    agent_identity: alpha.clone(),
                    generation: mob_dsl::Generation(value),
                },
            )
        };
        let mut authority = seed_mob_authority();
        recover(&mut authority, 5).expect("record a first high-water");
        assert!(
            recover(&mut authority, 3).is_err(),
            "a lower value is refused"
        );
        recover(&mut authority, 7).expect("a higher value raises it");
        seal_identity_generation_highwater(&mut authority, "test_seal")
            .expect("seal the recovery window");
        assert!(
            recover(&mut authority, 9).is_err(),
            "a sealed machine refuses recovery"
        );
        assert!(
            seal_identity_generation_highwater(&mut authority, "test_seal_again").is_err(),
            "the window closes once"
        );
        assert_eq!(
            authority.state().identity_generation_highwater.get(&alpha),
            Some(&mob_dsl::Generation(7))
        );
    }

    #[test]
    fn respawn_topology_ledger_rejects_conflicting_starts_and_markers() {
        let definition = MobDefinition::explicit("respawn-topology-ledger-conflicts");
        let base = terminal_preserving_respawn_gap_events(&definition);
        let identity = AgentIdentity::from("alpha");
        let runtime_id = AgentRuntimeId::initial(identity.clone());

        let mut conflicting_starts = base[..4].to_vec();
        conflicting_starts.push(MobEvent {
            cursor: 5,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind: MobEventKind::MemberRetirementStarted {
                agent_identity: identity.clone(),
                agent_runtime_id: runtime_id.clone(),
                generation: Generation::INITIAL,
                role: ProfileName::from("worker"),
                releasing: None,
                session_id: None,
                retiring_peer_endpoint: None,
                preserve_machine_topology: false,
                rotation: None,
                cause: None,
            },
        });
        let start_error = respawn_topology_ledger(&conflicting_starts)
            .err()
            .expect("same-generation retirement starts may not change preservation intent");
        assert!(
            start_error
                .to_string()
                .contains("conflicting MemberRetirementStarted carriers"),
            "unexpected conflicting-start error: {start_error}"
        );

        let mut conflicting_markers = base[..4].to_vec();
        conflicting_markers.push(MobEvent {
            cursor: 5,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind: MobEventKind::RespawnTopologyAbandoned {
                agent_identity: identity.clone(),
                generation: Generation::INITIAL,
                agent_runtime_id: Some(runtime_id.clone()),
                fence_token: Some(FenceToken::new(7)),
            },
        });
        conflicting_markers.push(MobEvent {
            cursor: 6,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind: MobEventKind::RespawnTopologyAbandoned {
                agent_identity: identity,
                generation: Generation::INITIAL,
                agent_runtime_id: Some(runtime_id),
                fence_token: Some(FenceToken::new(8)),
            },
        });
        let marker_error = respawn_topology_ledger(&conflicting_markers)
            .err()
            .expect("marker fence must match the exact spawned incarnation");
        assert!(
            marker_error
                .to_string()
                .contains("conflicts with its spawned incarnation"),
            "unexpected conflicting-marker error: {marker_error}"
        );
    }

    #[tokio::test]
    async fn recovered_respawn_abandonment_append_is_once_and_reset_placed_scoped() {
        let definition = MobDefinition::explicit("respawn-abandonment-append-once");
        let source = terminal_preserving_respawn_gap_events(&definition);
        let store = InMemoryMobEventStore::new();
        let mut events = persist_event_kinds(&store, &definition.id, &source).await;

        ensure_recovered_respawn_topology_abandonments(
            &store,
            &definition.id,
            &mut events,
            &BTreeSet::new(),
        )
        .await
        .expect("first recovery appends exact abandonment marker");
        ensure_recovered_respawn_topology_abandonments(
            &store,
            &definition.id,
            &mut events,
            &BTreeSet::new(),
        )
        .await
        .expect("second recovery observes the already durable marker");
        let stored = store.replay_all().await.expect("replay appended marker");
        let markers = stored
            .iter()
            .filter(|event| matches!(&event.kind, MobEventKind::RespawnTopologyAbandoned { .. }))
            .collect::<Vec<_>>();
        assert_eq!(markers.len(), 1, "recovery must append exactly one marker");
        assert!(matches!(
            &markers[0].kind,
            MobEventKind::RespawnTopologyAbandoned {
                agent_identity,
                generation,
                agent_runtime_id: Some(runtime_id),
                fence_token: Some(fence_token),
            } if agent_identity.as_str() == "alpha"
                && *generation == Generation::INITIAL
                && runtime_id == &AgentRuntimeId::initial(AgentIdentity::from("alpha"))
                && *fence_token == FenceToken::new(7)
        ));

        let placed_definition = MobDefinition::explicit("respawn-abandonment-placed-successor");
        let placed_source = terminal_preserving_respawn_gap_events(&placed_definition);
        let placed_store = InMemoryMobEventStore::new();
        let mut placed_events =
            persist_event_kinds(&placed_store, &placed_definition.id, &placed_source).await;
        let committed_successor =
            BTreeSet::from([("alpha".to_string(), 1, crate::ids::PlacedSpawnId::new())]);
        ensure_recovered_respawn_topology_abandonments(
            &placed_store,
            &placed_definition.id,
            &mut placed_events,
            &committed_successor,
        )
        .await
        .expect("current committed placed successor suppresses abandonment");
        assert!(
            placed_store
                .replay_all()
                .await
                .expect("replay placed successor scope")
                .iter()
                .all(|event| !matches!(&event.kind, MobEventKind::RespawnTopologyAbandoned { .. })),
            "a current committed placed successor must not receive a stale abandonment marker"
        );

        let reset_definition = MobDefinition::explicit("respawn-abandonment-reset-scope");
        let mut reset_source = terminal_preserving_respawn_gap_events(&reset_definition);
        reset_source.push(MobEvent {
            cursor: 6,
            timestamp: Utc::now(),
            mob_id: reset_definition.id.clone(),
            kind: MobEventKind::MobReset,
        });
        let reset_store = InMemoryMobEventStore::new();
        let mut reset_events =
            persist_event_kinds(&reset_store, &reset_definition.id, &reset_source).await;
        ensure_recovered_respawn_topology_abandonments(
            &reset_store,
            &reset_definition.id,
            &mut reset_events,
            &BTreeSet::new(),
        )
        .await
        .expect("pre-reset preservation gap is outside the active epoch");
        assert!(
            reset_store
                .replay_all()
                .await
                .expect("replay reset scope")
                .iter()
                .all(|event| !matches!(&event.kind, MobEventKind::RespawnTopologyAbandoned { .. })),
            "recovery must not append a marker for a pre-reset incarnation"
        );
    }

    #[tokio::test]
    async fn respawn_abandonment_survives_two_resumes_without_same_id_edge_resurrection() {
        let definition = MobDefinition::explicit("respawn-abandonment-two-resume");
        let source = terminal_preserving_respawn_gap_events(&definition);
        let store = InMemoryMobEventStore::new();
        let mut events = persist_event_kinds(&store, &definition.id, &source).await;
        ensure_recovered_respawn_topology_abandonments(
            &store,
            &definition.id,
            &mut events,
            &BTreeSet::new(),
        )
        .await
        .expect("first resume appends terminal abandonment");

        let edge = dsl_wiring_edge(&AgentIdentity::from("alpha"), &AgentIdentity::from("beta"));
        let mut first_resume = seed_mob_authority();
        seed_mob_authority_sync_from_events(
            &mut first_resume,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("seed first resumed authority");
        recover_pending_member_retirements(&mut first_resume, &events)
            .expect("converge first resumed topology");
        assert!(
            !first_resume.state().wiring_edges.contains(&edge),
            "first resume must prune the abandoned generation-zero edge"
        );

        let successor_identity = AgentIdentity::from("alpha");
        let successor_generation = Generation::new(1);
        let successor = store
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    successor_identity.clone(),
                    successor_generation,
                    FenceToken::new(8),
                    AgentRuntimeId::new(successor_identity.clone(), successor_generation),
                    ProfileName::from("worker"),
                )),
            })
            .await
            .expect("append a later fresh same-id successor");
        events.push(successor);
        ensure_recovered_respawn_topology_abandonments(
            &store,
            &definition.id,
            &mut events,
            &BTreeSet::new(),
        )
        .await
        .expect("second resume keeps the exact marker idempotent");

        let mut second_resume = seed_mob_authority();
        seed_mob_authority_sync_from_events(
            &mut second_resume,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("seed second resumed authority");
        recover_pending_member_retirements(&mut second_resume, &events)
            .expect("converge second resumed topology");
        let successor_dsl = mob_dsl::AgentIdentity::from_domain(&successor_identity);
        assert_eq!(
            second_resume
                .state()
                .identity_runtime_generations
                .get(&successor_dsl),
            Some(&mob_dsl::Generation::from_domain(successor_generation))
        );
        assert!(
            !second_resume.state().wiring_edges.contains(&edge),
            "the historical edge must not resurrect beneath a later fresh same-id successor"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(
                    &event.kind,
                    MobEventKind::RespawnTopologyAbandoned { .. }
                ))
                .count(),
            1,
            "two resumes must retain one canonical abandonment marker"
        );
    }

    /// One journal row of the name `alpha`'s life `generation` (fence
    /// `fence`): its spawn, its retirement start (preserving its topology
    /// for a respawn or not), its terminal, or its respawn's abandonment.
    fn alpha_life_row(generation: u64, fence: u64, row: AlphaLifeRow) -> MobEventKind {
        let alpha = AgentIdentity::from("alpha");
        let generation = Generation::new(generation);
        let runtime = AgentRuntimeId::new(alpha.clone(), generation);
        match row {
            AlphaLifeRow::Spawned => MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                alpha,
                generation,
                FenceToken::new(fence),
                runtime,
                ProfileName::from("worker"),
            )),
            AlphaLifeRow::RetirementStarted { respawn } => MobEventKind::MemberRetirementStarted {
                agent_identity: alpha,
                agent_runtime_id: runtime,
                generation,
                role: ProfileName::from("worker"),
                releasing: None,
                session_id: None,
                retiring_peer_endpoint: None,
                preserve_machine_topology: respawn,
                rotation: None,
                cause: None,
            },
            AlphaLifeRow::Retired => MobEventKind::MemberRetired {
                agent_identity: alpha,
                generation,
                role: ProfileName::from("worker"),
                session_archived: true,
                facts: crate::event::MemberRetiredFacts::default(),
            },
            AlphaLifeRow::RespawnAbandoned => MobEventKind::RespawnTopologyAbandoned {
                agent_identity: alpha,
                generation,
                agent_runtime_id: Some(runtime),
                fence_token: Some(FenceToken::new(fence)),
            },
        }
    }

    #[derive(Clone, Copy)]
    enum AlphaLifeRow {
        Spawned,
        RetirementStarted { respawn: bool },
        Retired,
        RespawnAbandoned,
    }

    /// A journal as 0.9.10 wrote it for `alpha`, wired to the live `beta`:
    /// `alpha`'s first life (generation 0, fence 7) is respawned, the
    /// respawn is abandoned, and then `later` follows (rows of later lives
    /// of the name). The abandonment's row follows the old member's terminal
    /// (the old member was archived when the replacement failed), or, with
    /// `abandoned_while_retiring`, precedes it (the respawn was abandoned
    /// while the old member was still Retiring, and its retirement then
    /// finished as an ordinary terminal).
    fn abandoned_respawn_journal(
        definition: &MobDefinition,
        abandoned_while_retiring: bool,
        later: &[MobEventKind],
    ) -> Vec<MobEvent> {
        let mut kinds = vec![
            alpha_life_row(0, 7, AlphaLifeRow::Spawned),
            MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                AgentIdentity::from("beta"),
                Generation::INITIAL,
                FenceToken::new(9),
                AgentRuntimeId::new(AgentIdentity::from("beta"), Generation::INITIAL),
                ProfileName::from("worker"),
            )),
            MobEventKind::MembersWired {
                a: AgentIdentity::from("alpha"),
                b: AgentIdentity::from("beta"),
            },
            alpha_life_row(0, 7, AlphaLifeRow::RetirementStarted { respawn: true }),
        ];
        if abandoned_while_retiring {
            kinds.push(alpha_life_row(0, 7, AlphaLifeRow::RespawnAbandoned));
            kinds.push(alpha_life_row(0, 7, AlphaLifeRow::Retired));
        } else {
            kinds.push(alpha_life_row(0, 7, AlphaLifeRow::Retired));
            kinds.push(alpha_life_row(0, 7, AlphaLifeRow::RespawnAbandoned));
        }
        kinds.extend_from_slice(later);
        kinds
            .into_iter()
            .zip(1..)
            .map(|(kind, cursor)| test_event(&definition.id, cursor, kind))
            .collect()
    }

    /// The later life (generation 1, fence 8): spawned, then retired by an
    /// ordinary retirement.
    fn retired_later_life() -> Vec<MobEventKind> {
        vec![
            alpha_life_row(1, 8, AlphaLifeRow::Spawned),
            alpha_life_row(1, 8, AlphaLifeRow::RetirementStarted { respawn: false }),
            alpha_life_row(1, 8, AlphaLifeRow::Retired),
        ]
    }

    /// What a resume replays from `source`, a journal 0.9.10 wrote, over a
    /// store holding it, in the resume's order: the recovered-abandonment
    /// repair (the journal's abandonment is durable, so it writes nothing),
    /// the generation high-water, the general replay, and the pending
    /// replay, whose answer is returned with the authority.
    async fn resume_replay_of_a_written_journal(
        definition: &MobDefinition,
        source: &[MobEvent],
    ) -> (
        crate::machines::mob_machine::MobMachineAuthority,
        Result<Vec<RecoveredIdentityEnd>, MobError>,
    ) {
        let store = InMemoryMobEventStore::new();
        let mut events = persist_event_kinds(&store, &definition.id, source).await;
        ensure_recovered_respawn_topology_abandonments(
            &store,
            &definition.id,
            &mut events,
            &BTreeSet::new(),
        )
        .await
        .expect("the recovered-abandonment repair");
        assert_eq!(
            store.replay_all().await.expect("the journal").len(),
            source.len(),
            "the repair writes nothing: the journal's abandonment is durable"
        );
        let mut authority = seed_mob_authority();
        recover_identity_generation_highwaters(&mut authority, &events)
            .expect("the generation high-water");
        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            definition,
            false,
            &BTreeSet::new(),
        )
        .expect("the general replay");
        let pending = recover_pending_member_retirements(&mut authority, &events);
        (authority, pending)
    }

    /// The replayed mob holds nothing of `alpha` but its history at
    /// `generation`: no member, no respawn hold, no abandonment tombstone,
    /// and no edge to `beta`, which is still a member.
    fn assert_alpha_ended_at(
        authority: &crate::machines::mob_machine::MobMachineAuthority,
        generation: u64,
    ) {
        let alpha = mob_dsl::AgentIdentity::from("alpha");
        let beta = mob_dsl::AgentIdentity::from("beta");
        let state = authority.state();
        assert!(!state.identity_to_runtime.contains_key(&alpha));
        assert_eq!(
            state.identity_runtime_generations.get(&alpha),
            Some(&mob_dsl::Generation(generation))
        );
        assert!(!state.pending_respawn_topology.contains(&alpha));
        assert!(!state.abandoned_respawn_topology.contains_key(&alpha));
        assert!(
            !state
                .wiring_edges
                .contains(&mob_dsl::WiringEdge::new(alpha, beta.clone())),
            "alpha's topology was pruned"
        );
        assert!(state.identity_to_runtime.contains_key(&beta));
    }

    /// A respawn abandoned after its old member's archive, the name spawned
    /// again, and that later life retired, in a journal 0.9.10 wrote: the
    /// marker names a generation the name has moved past, and the resume's
    /// pending replay answers it as a no-op. Nothing is ended, and the name
    /// is left free, its topology pruned.
    #[tokio::test]
    async fn a_written_journal_whose_abandoned_respawns_name_later_retired_replays() {
        let definition = MobDefinition::explicit("abandoned-respawn-later-life-retired");
        let source = abandoned_respawn_journal(&definition, false, &retired_later_life());
        let (authority, pending) = resume_replay_of_a_written_journal(&definition, &source).await;
        let ends = pending
            .unwrap_or_else(|error| panic!("the pending replay refused the journal: {error}"));
        assert!(ends.is_empty(), "the stale marker ends nothing: {ends:?}");
        assert_alpha_ended_at(&authority, 1);
    }

    /// The same when the respawn was abandoned while the old member was
    /// still Retiring, its retirement then finishing as an ordinary terminal.
    #[tokio::test]
    async fn a_written_journal_whose_retiring_abandonments_name_later_retired_replays() {
        let definition = MobDefinition::explicit("retiring-abandonment-later-life-retired");
        let source = abandoned_respawn_journal(&definition, true, &retired_later_life());
        let (authority, pending) = resume_replay_of_a_written_journal(&definition, &source).await;
        let ends = pending
            .unwrap_or_else(|error| panic!("the pending replay refused the journal: {error}"));
        assert!(ends.is_empty(), "the stale marker ends nothing: {ends:?}");
        assert_alpha_ended_at(&authority, 1);
    }

    /// The later life was reset to a newer generation before it retired: the
    /// marker is further behind the name's history, and still a no-op.
    #[tokio::test]
    async fn a_written_journal_whose_abandoned_respawns_name_was_reset_and_retired_replays() {
        let definition = MobDefinition::explicit("abandoned-respawn-later-life-reset");
        let alpha = AgentIdentity::from("alpha");
        let later = [
            alpha_life_row(1, 8, AlphaLifeRow::Spawned),
            MobEventKind::MemberReset {
                agent_identity: alpha.clone(),
                previous_generation: Generation::new(1),
                new_generation: Generation::new(2),
                fence_token: FenceToken::new(10),
                agent_runtime_id: AgentRuntimeId::new(alpha, Generation::new(2)),
            },
            alpha_life_row(2, 10, AlphaLifeRow::RetirementStarted { respawn: false }),
            alpha_life_row(2, 10, AlphaLifeRow::Retired),
        ];
        let source = abandoned_respawn_journal(&definition, false, &later);
        let (authority, pending) = resume_replay_of_a_written_journal(&definition, &source).await;
        let ends = pending
            .unwrap_or_else(|error| panic!("the pending replay refused the journal: {error}"));
        assert!(ends.is_empty(), "the stale marker ends nothing: {ends:?}");
        assert_alpha_ended_at(&authority, 2);
    }

    /// The later life's own respawn was abandoned too, after its archive: two
    /// markers. The first life's is stale and changes nothing; the later
    /// life's names the name's last incarnation, so its replay still ends
    /// the identity, once, and records that generation's tombstone.
    #[tokio::test]
    async fn a_written_journal_with_the_later_lifes_own_abandonment_ends_the_identity_once() {
        let definition = MobDefinition::explicit("abandoned-respawn-twice");
        let later = [
            alpha_life_row(1, 8, AlphaLifeRow::Spawned),
            alpha_life_row(1, 8, AlphaLifeRow::RetirementStarted { respawn: true }),
            alpha_life_row(1, 8, AlphaLifeRow::Retired),
            alpha_life_row(1, 8, AlphaLifeRow::RespawnAbandoned),
        ];
        let source = abandoned_respawn_journal(&definition, false, &later);
        let (authority, pending) = resume_replay_of_a_written_journal(&definition, &source).await;
        let ends = pending
            .unwrap_or_else(|error| panic!("the pending replay refused the journal: {error}"));
        assert_eq!(
            ends.iter()
                .map(|end| end.identity.clone())
                .collect::<Vec<_>>(),
            vec![AgentIdentity::from("alpha")],
            "only the later life's abandonment ends the identity"
        );
        let alpha = mob_dsl::AgentIdentity::from("alpha");
        assert_eq!(
            authority.state().abandoned_respawn_topology.get(&alpha),
            Some(&mob_dsl::Generation(1))
        );
        assert!(!authority.state().identity_to_runtime.contains_key(&alpha));
    }

    #[test]
    fn recovered_respawn_topology_requires_a_durable_successor() {
        fn recover_case(
            preserve_machine_topology: bool,
            include_successor: bool,
        ) -> mob_dsl::MobMachineAuthority {
            let definition = MobDefinition::explicit("respawn-topology-replay");
            let retiring = AgentIdentity::from("alpha");
            let peer = AgentIdentity::from("beta");
            let generation_zero = Generation::INITIAL;
            let generation_one = generation_zero.next().expect("successor generation");
            let retiring_runtime = AgentRuntimeId::new(retiring.clone(), generation_zero);
            let peer_runtime = AgentRuntimeId::new(peer.clone(), generation_zero);
            let event = |cursor, kind| MobEvent {
                cursor,
                timestamp: Utc::now(),
                mob_id: definition.id.clone(),
                kind,
            };
            let mut events = vec![
                event(
                    1,
                    MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                        retiring.clone(),
                        generation_zero,
                        FenceToken::new(1),
                        retiring_runtime.clone(),
                        ProfileName::from("worker"),
                    )),
                ),
                event(
                    2,
                    MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                        peer.clone(),
                        generation_zero,
                        FenceToken::new(2),
                        peer_runtime,
                        ProfileName::from("worker"),
                    )),
                ),
                event(
                    3,
                    MobEventKind::MembersWired {
                        a: retiring.clone(),
                        b: peer,
                    },
                ),
                event(
                    4,
                    MobEventKind::MemberRetirementStarted {
                        agent_identity: retiring.clone(),
                        agent_runtime_id: retiring_runtime,
                        generation: generation_zero,
                        role: ProfileName::from("worker"),
                        releasing: None,
                        session_id: None,
                        retiring_peer_endpoint: None,
                        preserve_machine_topology,
                        rotation: None,
                        cause: None,
                    },
                ),
                event(
                    5,
                    MobEventKind::MemberRetired {
                        agent_identity: retiring.clone(),
                        generation: generation_zero,
                        role: ProfileName::from("worker"),
                        session_archived: false,
                        facts: crate::event::MemberRetiredFacts::default(),
                    },
                ),
            ];
            if include_successor {
                events.push(event(
                    6,
                    MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                        retiring.clone(),
                        generation_one,
                        FenceToken::new(3),
                        AgentRuntimeId::new(retiring, generation_one),
                        ProfileName::from("worker"),
                    )),
                ));
            }

            let mut authority = seed_mob_authority();
            seed_mob_authority_sync_from_events(
                &mut authority,
                &events,
                &definition,
                false,
                &BTreeSet::new(),
            )
            .expect("seed replay authority");
            recover_pending_member_retirements(&mut authority, &events)
                .expect("converge replay topology");
            authority
        }

        let alpha = mob_dsl::AgentIdentity::from("alpha");
        let beta = mob_dsl::AgentIdentity::from("beta");
        let edge = mob_dsl::WiringEdge::new(alpha.clone(), beta);

        let preserved_gap = recover_case(true, false);
        assert!(!preserved_gap.state().wiring_edges.contains(&edge));
        assert!(
            preserved_gap.state().pending_respawn_topology.is_empty(),
            "a retirement marker alone is not a durable replacement operation"
        );

        let preserved_successor = recover_case(true, true);
        assert!(preserved_successor.state().wiring_edges.contains(&edge));
        assert!(
            !preserved_successor
                .state()
                .pending_respawn_topology
                .contains(&alpha),
            "successor membership must consume the topology hold"
        );

        let ordinary_gap = recover_case(false, false);
        assert!(!ordinary_gap.state().wiring_edges.contains(&edge));
        assert!(ordinary_gap.state().pending_respawn_topology.is_empty());

        let ordinary_successor = recover_case(false, true);
        assert!(
            !ordinary_successor.state().wiring_edges.contains(&edge),
            "a later fresh spawn must not resurrect ordinary-retirement topology"
        );
        assert!(
            ordinary_successor
                .state()
                .pending_respawn_topology
                .is_empty()
        );
    }

    #[test]
    fn recovered_retiring_runtime_suppresses_trust_repair_without_erasing_topology() {
        let definition = MobDefinition::explicit("retiring-trust-replay");
        let retiring = AgentIdentity::from("alpha");
        let active_peer = AgentIdentity::from("beta");
        let unrelated_active = AgentIdentity::from("gamma");
        let retiring_runtime = AgentRuntimeId::initial(retiring.clone());
        let active_peer_runtime = AgentRuntimeId::initial(active_peer.clone());
        let unrelated_runtime = AgentRuntimeId::initial(unrelated_active.clone());
        let retiring_pubkey = [11; 32];
        let retiring_peer_id = PeerId::from_ed25519_pubkey(&retiring_pubkey);
        let retiring_endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "retiring-trust-replay/worker/alpha",
            retiring_peer_id.to_string(),
            retiring_pubkey,
            "inproc://retiring-trust-replay/worker/alpha",
        )
        .expect("retiring endpoint");
        let external_pubkey = [12; 32];
        let external_peer_id = PeerId::from_ed25519_pubkey(&external_pubkey);
        let external_endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
            "external-peer",
            external_peer_id.to_string(),
            external_pubkey,
            "tcp://127.0.0.1:32123",
        )
        .expect("external endpoint");
        let event = |cursor, kind| MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: definition.id.clone(),
            kind,
        };
        let retiring_edge = dsl_wiring_edge(&retiring, &active_peer);
        let active_edge = dsl_wiring_edge(&active_peer, &unrelated_active);
        let events = vec![
            event(
                1,
                MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    retiring.clone(),
                    Generation::INITIAL,
                    FenceToken::new(1),
                    retiring_runtime.clone(),
                    ProfileName::from("worker"),
                )),
            ),
            event(
                2,
                MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    active_peer.clone(),
                    Generation::INITIAL,
                    FenceToken::new(1),
                    active_peer_runtime,
                    ProfileName::from("worker"),
                )),
            ),
            event(
                3,
                MobEventKind::MemberSpawned(MemberSpawnedEvent::new(
                    unrelated_active.clone(),
                    Generation::INITIAL,
                    FenceToken::new(1),
                    unrelated_runtime,
                    ProfileName::from("worker"),
                )),
            ),
            event(
                4,
                MobEventKind::MembersWired {
                    a: retiring.clone(),
                    b: active_peer.clone(),
                },
            ),
            event(
                5,
                MobEventKind::MembersWired {
                    a: active_peer.clone(),
                    b: unrelated_active,
                },
            ),
            event(
                6,
                MobEventKind::ExternalPeerWired {
                    local: retiring.clone(),
                    spec: external_endpoint.clone(),
                },
            ),
            event(7, MobEventKind::MobDestroying),
            event(
                8,
                MobEventKind::MemberRetirementStarted {
                    agent_identity: retiring.clone(),
                    agent_runtime_id: retiring_runtime.clone(),
                    generation: Generation::INITIAL,
                    role: ProfileName::from("worker"),
                    releasing: None,
                    session_id: None,
                    retiring_peer_endpoint: Some(retiring_endpoint.clone()),
                    preserve_machine_topology: false,
                    rotation: None,
                    cause: None,
                },
            ),
            event(
                9,
                MobEventKind::RemoteMemberRuntimeRetired {
                    agent_identity: retiring.clone(),
                    agent_runtime_id: retiring_runtime.clone(),
                    fence_token: FenceToken::new(1),
                    generation: Generation::INITIAL,
                },
            ),
            event(
                10,
                MobEventKind::RemoteMemberSupervisorRevoked {
                    agent_identity: retiring.clone(),
                    agent_runtime_id: retiring_runtime.clone(),
                    fence_token: FenceToken::new(1),
                    generation: Generation::INITIAL,
                },
            ),
        ];
        let mut authority = seed_mob_authority();

        seed_mob_authority_sync_from_events(
            &mut authority,
            &events,
            &definition,
            false,
            &BTreeSet::new(),
        )
        .expect("durable retirement replay should seed base MobMachine facts");
        recover_pending_member_retirements(&mut authority, &events)
            .expect("durable retirement replay should restore pending checkpoints");

        let retiring_dsl = crate::machines::mob_machine::AgentIdentity::from_domain(&retiring);
        let active_peer_dsl =
            crate::machines::mob_machine::AgentIdentity::from_domain(&active_peer);
        let external_edge = crate::machines::mob_machine::ExternalPeerEdge::new(
            retiring_dsl.clone(),
            crate::machines::mob_machine::ExternalPeerEndpoint::from(&external_endpoint),
        );
        let external_key = dsl_external_peer_key(&retiring, &external_endpoint.name);
        {
            let state = authority.state();
            assert!(state.wiring_edges.contains(&retiring_edge));
            assert!(state.wiring_edges.contains(&active_edge));
            assert!(state.external_peer_edges.contains(&external_edge));
            assert!(recovered_endpoint_runtime_is_retiring(state, &retiring_dsl));
            assert!(state.remote_runtime_retired_exact(
                &retiring_dsl,
                &crate::machines::mob_machine::AgentRuntimeId::from_domain(&retiring_runtime),
                crate::machines::mob_machine::FenceToken::from_domain(FenceToken::new(1)),
                crate::machines::mob_machine::Generation::from_domain(Generation::INITIAL),
            ));
            assert!(state.remote_supervisor_revoked_exact(
                &retiring_dsl,
                &crate::machines::mob_machine::AgentRuntimeId::from_domain(&retiring_runtime),
                crate::machines::mob_machine::FenceToken::from_domain(FenceToken::new(1)),
                crate::machines::mob_machine::Generation::from_domain(Generation::INITIAL),
            ));
            assert!(!recovered_endpoint_runtime_is_retiring(
                state,
                &active_peer_dsl
            ));
            assert_eq!(
                state.member_peer_endpoints.get(&retiring_dsl),
                Some(&crate::machines::mob_machine::MemberPeerEndpoint::from(
                    &retiring_endpoint,
                )),
                "retirement replay must retain the exact endpoint used by surviving trust rows"
            );
            assert!(!recovered_member_edge_allows_trust_repair(
                state,
                &retiring_edge
            ));
            assert!(recovered_member_edge_allows_trust_repair(
                state,
                &active_edge
            ));
            assert!(!recovered_peer_only_overlay_allows_trust_reconcile(
                state,
                &state.wiring_edges,
                &active_peer_dsl,
            ));
        }

        let remote_checkpoint = apply_seeded_mob_input_transition(
            &mut authority,
            crate::machines::mob_machine::MobMachineInput::RecordRemoteMemberRuntimeRetired {
                agent_identity: retiring_dsl.clone(),
                agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &retiring_runtime,
                ),
                fence_token: crate::machines::mob_machine::FenceToken::from_domain(
                    FenceToken::new(1),
                ),
                generation: crate::machines::mob_machine::Generation::from_domain(
                    Generation::INITIAL,
                ),
            },
            "test_recovered_remote_runtime_checkpoint_idempotent",
        )
        .expect("exact remote runtime checkpoint should be idempotent after replay");
        assert!(remote_checkpoint.effects().iter().any(|effect| matches!(
            effect,
            crate::machines::mob_machine::MobMachineEffect::AppendLifecycleJournal {
                kind: crate::machines::mob_machine::MobLifecycleJournalKind::RemoteMemberRuntimeRetired,
                ..
            }
        )));

        let supervisor_checkpoint = apply_seeded_mob_input_transition(
            &mut authority,
            crate::machines::mob_machine::MobMachineInput::RecordRemoteMemberSupervisorRevoked {
                agent_identity: retiring_dsl.clone(),
                agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &retiring_runtime,
                ),
                fence_token: crate::machines::mob_machine::FenceToken::from_domain(
                    FenceToken::new(1),
                ),
                generation: crate::machines::mob_machine::Generation::from_domain(
                    Generation::INITIAL,
                ),
            },
            "test_recovered_remote_supervisor_checkpoint_idempotent",
        )
        .expect("exact remote supervisor checkpoint should be idempotent after replay");
        assert!(supervisor_checkpoint.effects().iter().any(|effect| matches!(
            effect,
            crate::machines::mob_machine::MobMachineEffect::AppendLifecycleJournal {
                kind: crate::machines::mob_machine::MobLifecycleJournalKind::RemoteMemberSupervisorRevoked,
                ..
            }
        )));

        let stale_observation = apply_seeded_mob_input_transition(
            &mut authority,
            crate::machines::mob_machine::MobMachineInput::AuthorizeRetiringMemberTrustCleanupObserved {
                edge: retiring_edge.clone(),
                a_identity: retiring_edge.a.clone(),
                a_peer_id: crate::machines::mob_machine::PeerId::from("alpha-peer"),
                b_identity: retiring_edge.b.clone(),
                b_peer_id: crate::machines::mob_machine::PeerId::from("beta-peer"),
                agent_identity: retiring_dsl.clone(),
                agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &retiring_runtime,
                ),
                fence_token: crate::machines::mob_machine::FenceToken::from_domain(
                    FenceToken::new(2),
                ),
                generation: crate::machines::mob_machine::Generation::from_domain(
                    Generation::INITIAL,
                ),
            },
            "test_recovered_retiring_cleanup_stale_fence",
        );
        assert!(
            stale_observation.is_err(),
            "stale retirement material must not authorize observed trust cleanup"
        );

        let transition = apply_seeded_mob_input_transition(
            &mut authority,
            crate::machines::mob_machine::MobMachineInput::AuthorizeRetiringMemberTrustCleanupObserved {
                edge: retiring_edge.clone(),
                a_identity: retiring_edge.a.clone(),
                a_peer_id: crate::machines::mob_machine::PeerId::from("alpha-peer"),
                b_identity: retiring_edge.b.clone(),
                b_peer_id: crate::machines::mob_machine::PeerId::from("beta-peer"),
                agent_identity: retiring_dsl,
                agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &retiring_runtime,
                ),
                fence_token: crate::machines::mob_machine::FenceToken::from_domain(
                    FenceToken::new(1),
                ),
                generation: crate::machines::mob_machine::Generation::from_domain(
                    Generation::INITIAL,
                ),
            },
            "test_recovered_retiring_cleanup_exact_runtime",
        )
        .expect("exact replayed retirement material should authorize observed trust cleanup");
        assert!(transition.effects().iter().any(|effect| matches!(
            effect,
            crate::machines::mob_machine::MobMachineEffect::MemberTrustUnwiringRequested {
                edge,
                a_peer_id,
                b_peer_id,
                ..
            } if edge == &retiring_edge
                && a_peer_id.0 == "alpha-peer"
                && b_peer_id.0 == "beta-peer"
        )));

        let external_cleanup = apply_seeded_mob_input_transition(
            &mut authority,
            crate::machines::mob_machine::MobMachineInput::CleanupRetiringExternalPeerObservedAbsent {
                key: external_key,
                edge: external_edge.clone(),
                agent_identity: crate::machines::mob_machine::AgentIdentity::from_domain(&retiring),
                agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &retiring_runtime,
                ),
                fence_token: crate::machines::mob_machine::FenceToken::from_domain(
                    FenceToken::new(1),
                ),
                generation: crate::machines::mob_machine::Generation::from_domain(
                    Generation::INITIAL,
                ),
            },
            "test_recovered_retiring_external_cleanup_without_runtime",
        )
        .expect("exact replayed endpoint should authorize no-effect external cleanup without live comms");
        assert!(
            !authority
                .state()
                .external_peer_edges
                .contains(&external_edge)
        );
        assert!(external_cleanup.effects().iter().any(|effect| matches!(
            effect,
            crate::machines::mob_machine::MobMachineEffect::WiringGraphChanged { .. }
        )));
        assert!(external_cleanup.effects().iter().all(|effect| !matches!(
            effect,
            crate::machines::mob_machine::MobMachineEffect::ExternalPeerTrustUnwiringRequested { .. }
        )));

        let generic_terminal = apply_seeded_mob_signal_transition(
            &mut authority,
            crate::machines::mob_machine::MobMachineSignal::ObserveMemberRetirementArchived {
                agent_identity: crate::machines::mob_machine::AgentIdentity::from_domain(&retiring),
                agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &retiring_runtime,
                ),
                fence_token: crate::machines::mob_machine::FenceToken::from_domain(
                    FenceToken::new(1),
                ),
                generation: crate::machines::mob_machine::Generation::from_domain(
                    Generation::INITIAL,
                ),
                session_id: None,
                disposal: crate::machines::mob_machine::MemberSessionDisposal::Archived,
                preserve_machine_topology: false,
            },
            "test_remote_runtime_generic_terminal_rejected",
        );
        assert!(
            generic_terminal.is_err(),
            "generic session archive observation must not terminalize a peer-only runtime"
        );

        apply_seeded_mob_signal(
            &mut authority,
            crate::machines::mob_machine::MobMachineSignal::ObserveRemoteMemberRetirementArchivedAndSupervisorRevoked {
                agent_identity: crate::machines::mob_machine::AgentIdentity::from_domain(&retiring),
                agent_runtime_id: crate::machines::mob_machine::AgentRuntimeId::from_domain(
                    &retiring_runtime,
                ),
                fence_token: crate::machines::mob_machine::FenceToken::from_domain(
                    FenceToken::new(1),
                ),
                generation: crate::machines::mob_machine::Generation::from_domain(
                    Generation::INITIAL,
                ),
                preserve_machine_topology: false,
            },
            "test_recovered_remote_runtime_revoked_terminal_clear",
        )
        .expect("revoked remote terminal proof should clear the runtime checkpoint");
        assert!(authority.state().remote_runtime_retired_ids.is_empty());
    }
}

#[cfg(test)]
mod member_endpoint_defect_tests {
    use super::member_endpoint_defect;
    use crate::machines::mob_machine as mob_dsl;

    fn endpoint(seed: u8, address: &str) -> mob_dsl::MemberPeerEndpoint {
        let signing_key = [seed; 32];
        mob_dsl::MemberPeerEndpoint::new(
            mob_dsl::PeerName("mob/worker/member".to_string()),
            mob_dsl::PeerId(
                meerkat_core::comms::PeerId::from_ed25519_pubkey(&signing_key).to_string(),
            ),
            mob_dsl::PeerAddress(address.to_string()),
            mob_dsl::PeerSigningKey(signing_key),
        )
    }

    #[test]
    fn matching_endpoint_has_no_defect() {
        let durable = endpoint(3, "tcp://host.test:4200");
        assert_eq!(
            member_endpoint_defect(Some(&durable), &durable.clone(), "missing"),
            None
        );
    }

    #[test]
    fn a_new_key_is_a_mismatch_naming_both_peers() {
        let durable = endpoint(3, "tcp://host.test:4200");
        let revived = endpoint(4, "tcp://host.test:4200");
        let defect = member_endpoint_defect(Some(&durable), &revived, "missing")
            .expect("a revived runtime under a new key is a defect");
        assert!(defect.contains("disagrees with its durable generation endpoint"));
        assert!(defect.contains(&durable.peer_id.0) && defect.contains(&revived.peer_id.0));
    }

    #[test]
    fn a_changed_address_is_a_mismatch() {
        let durable = endpoint(3, "tcp://host.test:4200");
        let moved = endpoint(3, "tcp://other.test:4200");
        assert!(member_endpoint_defect(Some(&durable), &moved, "missing").is_some());
    }

    #[test]
    fn a_missing_durable_endpoint_is_a_defect() {
        let revived = endpoint(3, "tcp://host.test:4200");
        assert_eq!(
            member_endpoint_defect(None, &revived, "no durable endpoint"),
            Some("no durable endpoint".to_string())
        );
    }
}

/// Drive one durably started member retirement found at cold start to its
/// settlement, through the typed re-drive transition. The retirement is owned
/// by the actor once re-driven; this task only reports how it settles. A
/// re-drive still running when its caller budget elapses is awaited on its
/// settlement watch, never re-issued on a timer. The start is not the host:
/// it re-drives as any caller other than the host does, so a rotation held
/// for its host stays held (the start holds those before it re-drives).
async fn recover_durable_member_retirement(
    handle: &MobHandle,
    identity: crate::ids::AgentIdentity,
) {
    let result = loop {
        match handle
            .redrive_retirement_unless_held_for_host(identity.clone())
            .await
        {
            // Not yet admitted by the starting actor: the retry joins the same
            // single-flight retirement slot and waits on it.
            Err(MobError::MemberRetirementAdmissionPending { .. }) => {}
            result => break result,
        }
    };
    let error = match result {
        Ok(()) | Err(MobError::MemberNotFound(_) | MobError::ActorCommandChannelClosed) => {
            return;
        }
        Err(error) if error.is_retirement_in_progress() => {
            let Some(mut settlement) = handle.retirement_settlement(&identity) else {
                return;
            };
            if let Some(super::RetirementSettlement::Stuck { stage, cause }) =
                settlement.settled().await
            {
                tracing::warn!(
                    mob_id = %handle.mob_id(),
                    agent_identity = %identity,
                    %stage,
                    %cause,
                    "recovered durable member retirement is stuck; it stays owned and reported"
                );
            }
            return;
        }
        Err(error) => error,
    };
    tracing::warn!(
        mob_id = %handle.mob_id(),
        agent_identity = %identity,
        %error,
        "recovered durable member retirement did not settle; it stays owned and reported"
    );
}
