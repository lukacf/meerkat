use super::*;
use std::ops::ControlFlow;

type OpsLifecyclePersistenceReceiver = crate::tokio::sync::mpsc::UnboundedReceiver<
    crate::ops_lifecycle::OpsLifecyclePersistenceRequest,
>;

#[derive(Clone, Copy)]
enum UnregisterTeardownCaller<'a> {
    Explicit,
    /// The caller must drop its registration or mutation lock to join
    /// teardown. A reload in that window can keep the durable epoch.
    ObservedRegistration(&'a RuntimeSessionRegistrationWitness),
    /// A loop can be replaced even within a single registration.
    RuntimeLoopWatcher(&'a Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>),
}

impl UnregisterTeardownCaller<'_> {
    fn still_current(self, entry: &RuntimeSessionEntry) -> bool {
        match self {
            Self::Explicit => true,
            Self::ObservedRegistration(registration) => registration.matches_entry(entry),
            Self::RuntimeLoopWatcher(slot) => entry
                .runtime_loop_teardown
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, slot)),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnregisterTeardownAdmission {
    /// Admits an ordinary current registration. This mode is not itself an
    /// exactness fence: callers that require incarnation safety must also pass
    /// the expected epoch and `RuntimeSessionRegistrationWitness` arguments.
    AnyCurrentRegistration,
    ExactTerminalUnattachedRegistration,
    /// [`Self::ExactTerminalUnattachedRegistration`] narrowed to the completed
    /// residue of a stopped machine-managed attachment, durability-ready.
    /// Any other registration is answered with the typed
    /// [`UnregisterTeardownWaitOutcome::NotStoppedResidue`], never an error,
    /// so the caller decides from that exact fact.
    StoppedAttachmentResidue,
    /// [`Self::AnyCurrentRegistration`] for an exact registration whose use
    /// must still be this one: the decision to start or join a coordinator
    /// answers `UseChanged` instead when anyone has adopted the registration
    /// since the caller read its use.
    UnchangedRegistrationUse(RuntimeSessionRegistrationUse),
}

impl UnregisterTeardownAdmission {
    /// Whether a caller may join an installed coordinator without first
    /// taking the registration transaction.
    fn joins_without_transaction(self) -> bool {
        matches!(
            self,
            Self::AnyCurrentRegistration | Self::UnchangedRegistrationUse(_)
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnregisterTeardownWait {
    CallerGrace(meerkat_core::time_compat::Instant),
    UntilTerminal,
    ReturnObserver,
    /// Join or start like a `CallerGrace` caller, but hand the joined result
    /// back instead of waiting on it, so the caller can release the machine
    /// before it waits (the runtime-loop teardown watcher).
    ReturnCallerGrace(meerkat_core::time_compat::Instant),
}

enum UnregisterTeardownWaitOutcome {
    Completed(bool),
    Pending(RuntimeSessionUnregisterObserver),
    /// `UnchangedRegistrationUse`: the registration was adopted since its
    /// use was read. Nothing was started or joined.
    UseChanged,
    /// `StoppedAttachmentResidue`: the exact registration is not a stopped
    /// attachment's completed residue. Nothing was started or joined.
    NotStoppedResidue,
    /// `ReturnCallerGrace`: the joined result, still to be awaited until the
    /// caller's deadline.
    Joined(
        UnregisterTeardownResultWait,
        meerkat_core::time_compat::Instant,
    ),
}

impl UnregisterTeardownWaitOutcome {
    fn require_completed(self) -> Result<bool, RuntimeDriverError> {
        match self {
            Self::Completed(completed) => Ok(completed),
            Self::Pending(_) | Self::Joined(..) => Err(RuntimeDriverError::Internal(
                "unregister observer escaped a synchronous wait".to_string(),
            )),
            Self::UseChanged => Err(RuntimeDriverError::Internal(
                "a use-gated unregister refusal reached a caller that gave no expected use"
                    .to_string(),
            )),
            Self::NotStoppedResidue => Err(RuntimeDriverError::Internal(
                "a stopped-residue unregister refusal reached a caller that did not ask for one"
                    .to_string(),
            )),
        }
    }
}

/// One exact unregister coordinator's result channel.
///
/// It retains no machine and no session driver, so waiting on it does not
/// keep the machine's execution custody alive.
pub(crate) struct UnregisterTeardownResultWait {
    session_id: SessionId,
    result_rx: crate::tokio::sync::watch::Receiver<Option<UnregisterTeardownResult>>,
}

impl UnregisterTeardownResultWait {
    /// The coordinator's terminal result, through a borrow: a bounded wait
    /// can be followed by a further wait on the same channel.
    async fn terminal(&mut self) -> UnregisterTeardownResult {
        loop {
            if let Some(result) = self.result_rx.borrow().clone() {
                return result;
            }
            self.result_rx.changed().await.map_err(|_| {
                RuntimeDriverError::Internal(format!(
                    "unregister coordinator result channel closed for session {}",
                    self.session_id
                ))
            })?;
        }
    }

    async fn until_terminal(mut self) -> UnregisterTeardownResult {
        self.terminal().await
    }

    /// Wait until `deadline`, then answer typed `UnregisterInProgress`. The
    /// coordinator keeps owning the teardown either way.
    async fn within(
        self,
        deadline: meerkat_core::time_compat::Instant,
    ) -> UnregisterTeardownResult {
        let runtime_id = LogicalRuntimeId::for_session(&self.session_id);
        let remaining = deadline
            .checked_duration_since(meerkat_core::time_compat::Instant::now())
            .unwrap_or_default();
        match crate::tokio::time::timeout(remaining, self.until_terminal()).await {
            Ok(result) => result,
            Err(_elapsed) => Err(RuntimeDriverError::UnregisterInProgress { runtime_id }),
        }
    }

    /// Wait until `deadline` for the coordinator's terminal result. `None`
    /// when the deadline comes first: this wait is then still good for the
    /// unregister's end ([`Self::end`]). The coordinator keeps owning the
    /// teardown either way.
    async fn terminal_within(
        &mut self,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Option<UnregisterTeardownResult> {
        let remaining = deadline
            .checked_duration_since(meerkat_core::time_compat::Instant::now())
            .unwrap_or_default();
        crate::tokio::time::timeout(remaining, self.terminal())
            .await
            .ok()
    }

    /// The unregister's end, however long it takes, for the runtime-loop
    /// teardown watcher whose own wait ended before it
    /// ([`RuntimeLoopTeardownFinish::StillInProgress`]).
    ///
    /// The wait is bounded by the unregister itself: its coordinator
    /// publishes one result, or goes away and closes the channel, which is
    /// answered as an error. Like every wait on this type it retains neither
    /// the machine nor a session driver.
    pub(crate) async fn end(self) -> UnregisterTeardownResult {
        self.until_terminal().await
    }
}

/// How the runtime-loop teardown watcher's observation ended
/// ([`RuntimeLoopTeardownWait::finish`]).
pub(crate) enum RuntimeLoopTeardownFinish {
    /// The teardown ended, or failed, within the watcher's wait.
    Ended(Result<(), RuntimeDriverError>),
    /// The watcher's caller grace ended under an unregister that is still
    /// running. `error` is the typed "still in progress" answer a caller
    /// gets at that point; `rest` is the same unregister's result, on which
    /// its end can still be awaited.
    StillInProgress {
        error: RuntimeDriverError,
        rest: UnregisterTeardownResultWait,
    },
}

/// What the runtime-loop teardown watcher still waits for once its kickoff
/// returns.
///
/// The kickoff runs on the machine, inside its slot's kickoff fence: the
/// exact-slot checks, the watcher's own cleanup, and starting or joining the
/// owned coordinator. What remains is a result channel only; it retains
/// neither the machine nor a session driver.
#[must_use = "the watcher observes the coordinator it joined only by finishing this wait"]
pub(crate) enum RuntimeLoopTeardownWait {
    /// Nothing is left to wait for.
    Settled,
    /// The exact unregister coordinator's result, until the caller grace.
    Unregister {
        result: UnregisterTeardownResultWait,
        deadline: meerkat_core::time_compat::Instant,
    },
    /// An explicit stop's cleanup result. Once it succeeds, the watcher
    /// rechecks on the machine whether the observed incarnation became
    /// Draining meanwhile.
    RuntimeStop {
        observed_epoch: meerkat_core::RuntimeEpochId,
        result_rx: crate::tokio::sync::watch::Receiver<Option<RuntimeStopCleanupResult>>,
    },
}

impl RuntimeLoopTeardownWait {
    /// Finish the watcher's observation, holding the machine only weakly.
    ///
    /// The machine is upgraded again only for the post-stop Draining
    /// recheck, inside a new kickoff on the same fence, and is released
    /// before that recheck's own wait. A machine that is already gone, or an
    /// unregister of this slot that already succeeded, leaves no
    /// registration to recheck.
    ///
    /// An unregister the watcher joined is waited for until the caller
    /// grace. When the grace ends first the answer is
    /// [`RuntimeLoopTeardownFinish::StillInProgress`], which hands the
    /// unregister's result back: the watcher says that the teardown is still
    /// in progress and can then wait for its end.
    pub(crate) async fn finish(
        self,
        machine: &std::sync::Weak<MeerkatMachine>,
        session_id: &SessionId,
        observed_teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
    ) -> RuntimeLoopTeardownFinish {
        let mut wait = self;
        loop {
            wait = match wait {
                Self::Settled => return RuntimeLoopTeardownFinish::Ended(Ok(())),
                Self::Unregister {
                    mut result,
                    deadline,
                } => {
                    return match result.terminal_within(deadline).await {
                        Some(end) => RuntimeLoopTeardownFinish::Ended(end),
                        None => RuntimeLoopTeardownFinish::StillInProgress {
                            error: RuntimeDriverError::UnregisterInProgress {
                                runtime_id: LogicalRuntimeId::for_session(session_id),
                            },
                            rest: result,
                        },
                    };
                }
                Self::RuntimeStop {
                    observed_epoch,
                    mut result_rx,
                } => {
                    if let Err(error) =
                        wait_for_runtime_stop_cleanup_result(&mut result_rx, session_id).await
                    {
                        return RuntimeLoopTeardownFinish::Ended(Err(error));
                    }
                    let Some(kickoff) = observed_teardown_slot.begin_watcher_kickoff() else {
                        return RuntimeLoopTeardownFinish::Ended(Ok(()));
                    };
                    let Some(upgraded) = machine.upgrade() else {
                        return RuntimeLoopTeardownFinish::Ended(Ok(()));
                    };
                    let recheck = upgraded
                        .join_unregister_if_observed_runtime_loop_became_draining(
                            session_id,
                            &observed_epoch,
                            observed_teardown_slot,
                        )
                        .await;
                    drop(upgraded);
                    drop(kickoff);
                    match recheck {
                        Ok(next) => next,
                        Err(error) => return RuntimeLoopTeardownFinish::Ended(Err(error)),
                    }
                }
            };
        }
    }
}

/// Install-or-join outcome of the one owned ordinary-stop coordinator.
enum RuntimeStopCleanupJoin {
    /// The outcome is already known; nothing is left to wait for.
    Completed(RuntimeStopCleanupResult),
    /// The exact coordinator's result channel.
    Joined(crate::tokio::sync::watch::Receiver<Option<RuntimeStopCleanupResult>>),
}

async fn wait_for_runtime_stop_cleanup_result(
    result_rx: &mut crate::tokio::sync::watch::Receiver<Option<RuntimeStopCleanupResult>>,
    session_id: &SessionId,
) -> RuntimeStopCleanupResult {
    loop {
        if let Some(result) = result_rx.borrow().clone() {
            return result;
        }
        result_rx.changed().await.map_err(|_| {
            RuntimeDriverError::Internal(format!(
                "runtime-stop cleanup coordinator result channel closed for session {session_id}"
            ))
        })?;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RuntimeStopCleanupCaller {
    ExplicitStop,
    /// An explicit stop whose caller awaits the owned cleanup coordinator to
    /// terminal completion instead of returning at the caller grace.
    ExplicitStopUntilTerminal,
    ExplicitUnregister,
    RuntimeLoopWatcher,
}

/// How long an explicit stop caller waits for the owned cleanup coordinator.
///
/// The coordinator and exact executor remain owned either way; this only
/// selects what the CALLER observes when cleanup outlives the grace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RuntimeStopCallerWait {
    /// Return typed `RuntimeStopInProgress` after `RUNTIME_STOP_CALLER_WAIT_GRACE`.
    CallerGrace,
    /// Await the coordinator's terminal result with no outer bound.
    UntilTerminal,
}

enum RuntimeStopCleanupWork {
    Request { reason: String },
    CleanupOnly,
}

/// How the owned stop coordinator's request was settled by the generated
/// authority.
enum RuntimeStopRequestDispatch {
    /// The machine accepted StopRuntimeExecutor; the receiver (if a live loop
    /// took the effect) acknowledges the loop's stop cleanup.
    Dispatched(Option<crate::tokio::sync::oneshot::Receiver<Result<(), RuntimeDriverError>>>),
    /// The machine refused StopRuntimeExecutor because the registration's
    /// lifecycle is already the Stopped terminal (its typed guard refusal
    /// from that phase). The request is satisfied by the reached terminal;
    /// only the cleanup still owed runs.
    AlreadyTerminal,
}

fn pending_unregister_finalization_matches(
    current: Option<&PendingUnregisterFinalization>,
    expected: Option<&PendingUnregisterFinalization>,
) -> bool {
    match (current, expected) {
        (None, None) => true,
        (Some(current), Some(expected)) => {
            current.finalization_id == expected.finalization_id
                && current.durability_authority.action == expected.durability_authority.action
                && current.committed_snapshot.state() == expected.committed_snapshot.state()
        }
        _ => false,
    }
}

/// A durable lifecycle row is process cleanup authority only while it carries
/// unfinished realization. A checkpoint snapshot is deliberately excluded:
/// it proves session content, never that a process-local runtime still exists.
pub(super) fn machine_lifecycle_has_runtime_archive_residue(
    lifecycle: &crate::store::MachineLifecycleSnapshot,
) -> bool {
    if matches!(
        lifecycle.runtime_state(),
        RuntimeState::Retired | RuntimeState::Destroyed
    ) {
        return false;
    }
    if lifecycle.runtime_state() != RuntimeState::Idle {
        return true;
    }

    let binding = lifecycle.binding();
    let run = lifecycle.run();
    // Placement-only, matching the generated reconciliation classifier: a
    // persisted entry epoch is a registration fact of the process that wrote the
    // row, not unfinished realization, so it is not archive residue.
    let clean_unbound_idle = binding.agent_runtime_id().is_none()
        && binding.fence_token().is_none()
        && binding.runtime_generation().is_none()
        && run.current_run_id().is_none()
        && run.pre_run_phase().is_none()
        && lifecycle.unregister_progress().is_none()
        && matches!(
            lifecycle.supervisor_authority(),
            crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt
        );
    !clean_unbound_idle
}

#[derive(Clone)]
struct UnregisterEntryIncarnationWitness {
    mutation_gate: SessionMutationGate,
    ops_lifecycle: Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
    #[cfg(feature = "live")]
    live_lifecycle_gate: Arc<Mutex<()>>,
}

/// How an unregister saga step waits for the exact session mutation gate.
#[derive(Clone, Copy)]
enum UnregisterGateWait {
    /// Before the final `UnregisterSession` is staged: once the session
    /// degrades, a holder that keeps the gate (for example the post-stop fence
    /// an exited loop retains) ends the wait typed, so the saga releases its
    /// coordinator for the reload-required discard instead of waiting for that
    /// holder.
    EndsOnDegradation,
    /// Once the final `UnregisterSession` is staged: the saga waits for the
    /// gate however long its holder keeps it, to roll the staged finalization
    /// back or to finish its process-local half. Ending here would strand the
    /// pending finalization, which the reload-required discard refuses.
    UntilFree,
}

impl UnregisterEntryIncarnationWitness {
    fn matches(&self, entry: &RuntimeSessionEntry) -> bool {
        if !entry.mutation_gate.same_gate(&self.mutation_gate)
            || !Arc::ptr_eq(&entry.ops_lifecycle, &self.ops_lifecycle)
        {
            return false;
        }
        #[cfg(feature = "live")]
        if !Arc::ptr_eq(&entry.live_lifecycle_gate, &self.live_lifecycle_gate) {
            return false;
        }
        true
    }
}

/// Maximum time a caller waits synchronously for the independently-owned
/// unregister saga. Elapsing this grace never cancels the saga or its exact
/// runtime-loop JoinHandle; it only returns typed in-progress truth.
const UNREGISTER_CALLER_WAIT_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) struct IdempotentBindingPreparationAttempt {
    deadline: meerkat_core::time_compat::Instant,
    observer: Option<RuntimeSessionUnregisterObserver>,
}

impl IdempotentBindingPreparationAttempt {
    pub(super) fn new() -> Self {
        Self {
            deadline: meerkat_core::time_compat::Instant::now() + UNREGISTER_CALLER_WAIT_GRACE,
            observer: None,
        }
    }

    pub(super) fn deadline(&self) -> meerkat_core::time_compat::Instant {
        self.deadline
    }

    fn remaining(&self) -> std::time::Duration {
        self.deadline
            .checked_duration_since(meerkat_core::time_compat::Instant::now())
            .unwrap_or_default()
    }

    fn capture(&mut self, observer: RuntimeSessionUnregisterObserver) {
        self.observer.get_or_insert(observer);
    }

    pub(super) async fn wait_for_captured_unregister(
        &mut self,
        session_id: &SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        let Some(mut observer) = self.observer.take() else {
            return Ok(false);
        };
        if let Some(result) = observer.try_result()? {
            return result.map(|()| true);
        }
        let remaining = self.remaining();
        if remaining.is_zero() {
            return Err(RuntimeDriverError::UnregisterInProgress {
                runtime_id: LogicalRuntimeId::for_session(session_id),
            });
        }
        let wait_for_result = async {
            loop {
                if let Some(result) = observer.try_result()? {
                    return result;
                }
                observer.result_rx.changed().await.map_err(|_| {
                    RuntimeDriverError::Internal(format!(
                        "unregister coordinator result channel closed for session {session_id}"
                    ))
                })?;
            }
        };
        match crate::tokio::time::timeout(remaining, wait_for_result).await {
            Ok(result) => result.map(|()| true),
            Err(_elapsed) => Err(RuntimeDriverError::UnregisterInProgress {
                runtime_id: LogicalRuntimeId::for_session(session_id),
            }),
        }
    }
}

fn unregister_caller_wait_deadline() -> meerkat_core::time_compat::Instant {
    meerkat_core::time_compat::Instant::now() + UNREGISTER_CALLER_WAIT_GRACE
}

/// Outcome of the runtime loop's empty-resume teardown prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeLoopTeardownUnregisterAdmission {
    /// MeerkatMachine's empty-resume verdict was `Retire`:
    /// `BeginUnregisterSession` was staged and its progress persisted; the
    /// loop must hand off its exact executor to the unregister saga.
    Began,
    /// MeerkatMachine's empty-resume verdict was `KeepServing` (admitted
    /// input is queued, or the composition owns the registration's
    /// residency): nothing was staged and the registration keeps serving.
    KeepServing,
}

/// The work a gated `BeginUnregisterSession` prefix yields to. It is checked
/// under the same session mutation gate that ingress admission and runtime
/// loop queue admission take, so the check and the drain window are one
/// total order with every admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BeginUnregisterYield {
    /// Teardown is required: stage regardless of retained work.
    Nothing,
    /// The runtime loop's empty-resume teardown: stage only on
    /// MeerkatMachine's `Retire` verdict (`ResolveEmptyResumeRetirement`,
    /// asked with whether admitted input is queued in any lane).
    EmptyResumeVerdict,
}

/// What a quiescent close hands its owned unregister worker: the mutation
/// gate it checked quiescence under, still held, and the exact driver.
struct QuiescentClosePrefix {
    mutation_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    driver: SharedDriver,
}

/// How a freshly installed unregister coordinator's owned worker starts.
enum OwnedUnregisterStart {
    /// An ordinary admission: the registration transaction it installed the
    /// coordinator under, handed to the saga.
    Admitted(crate::tokio::sync::OwnedMutexGuard<()>),
    /// A quiescent close: its admission already released the registration
    /// transaction. The worker commits the close's `BeginUnregisterSession`
    /// prefix under the still-held mutation gate, releases that gate, and
    /// only then takes the registration transaction for the saga, so the
    /// transaction-before-gate order holds and no persistence runs under the
    /// transaction.
    QuiescentPrefix(QuiescentClosePrefix),
}

/// Outcome of one gated `BeginUnregisterSession` prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GatedBeginUnregister {
    /// `BeginUnregisterSession` committed (or the drain window was already
    /// open) and its progress was persisted.
    Began,
    /// The empty-resume verdict kept the registration serving; nothing was
    /// staged.
    KeepServing,
}

/// Maximum time an explicit stop caller waits for the independently-owned
/// cleanup coordinator. The coordinator and exact executor remain owned after
/// this elapses; only the caller receives typed in-progress truth.
const RUNTIME_STOP_CALLER_WAIT_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Live interrupt delivery is cooperative and therefore cannot be allowed to
/// hold the owned unregister saga forever. Dropping an elapsed interrupt
/// future does not touch the exact executor, which remains owned by the loop.
const UNREGISTER_INTERRUPT_DELIVERY_GRACE: std::time::Duration =
    std::time::Duration::from_millis(250);

std::thread_local! {
    /// Coordinator identity is scoped to each poll of the owned saga future.
    ///
    /// Tokio exposes task IDs on native targets, but the browser runtime does
    /// not. Poll scoping preserves exact self-join detection on both runtimes:
    /// concurrent tasks on one thread restore the prior value before another
    /// future can be polled, while a native task may freely migrate threads
    /// between polls.
    static ACTIVE_UNREGISTER_COORDINATOR: std::cell::Cell<Option<uuid::Uuid>> =
        const { std::cell::Cell::new(None) };
    static ACTIVE_RUNTIME_STOP_COORDINATOR: std::cell::Cell<Option<uuid::Uuid>> =
        const { std::cell::Cell::new(None) };
}

struct UnregisterCoordinatorPollScope<F> {
    coordinator_id: uuid::Uuid,
    future: Pin<Box<F>>,
}

struct RestoreUnregisterCoordinator(Option<uuid::Uuid>);

impl Drop for RestoreUnregisterCoordinator {
    fn drop(&mut self) {
        ACTIVE_UNREGISTER_COORDINATOR.with(|active| active.set(self.0));
    }
}

impl<F: Future> Future for UnregisterCoordinatorPollScope<F> {
    type Output = F::Output;

    fn poll(
        self: Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let this = self.get_mut();
        let previous =
            ACTIVE_UNREGISTER_COORDINATOR.with(|active| active.replace(Some(this.coordinator_id)));
        let _restore = RestoreUnregisterCoordinator(previous);
        this.future.as_mut().poll(context)
    }
}

fn unregister_coordinator_poll_scope<F: Future>(
    coordinator_id: uuid::Uuid,
    future: F,
) -> UnregisterCoordinatorPollScope<F> {
    UnregisterCoordinatorPollScope {
        coordinator_id,
        future: Box::pin(future),
    }
}

fn active_unregister_coordinator() -> Option<uuid::Uuid> {
    ACTIVE_UNREGISTER_COORDINATOR.with(std::cell::Cell::get)
}

struct RuntimeStopCoordinatorPollScope<F> {
    coordinator_id: uuid::Uuid,
    future: Pin<Box<F>>,
}

struct RestoreRuntimeStopCoordinator(Option<uuid::Uuid>);

impl Drop for RestoreRuntimeStopCoordinator {
    fn drop(&mut self) {
        ACTIVE_RUNTIME_STOP_COORDINATOR.with(|active| active.set(self.0));
    }
}

impl<F: Future> Future for RuntimeStopCoordinatorPollScope<F> {
    type Output = F::Output;

    fn poll(
        self: Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        let this = self.get_mut();
        let previous = ACTIVE_RUNTIME_STOP_COORDINATOR
            .with(|active| active.replace(Some(this.coordinator_id)));
        let _restore = RestoreRuntimeStopCoordinator(previous);
        this.future.as_mut().poll(context)
    }
}

fn runtime_stop_coordinator_poll_scope<F: Future>(
    coordinator_id: uuid::Uuid,
    future: F,
) -> RuntimeStopCoordinatorPollScope<F> {
    RuntimeStopCoordinatorPollScope {
        coordinator_id,
        future: Box::pin(future),
    }
}

fn active_runtime_stop_coordinator() -> Option<uuid::Uuid> {
    ACTIVE_RUNTIME_STOP_COORDINATOR.with(std::cell::Cell::get)
}

#[derive(Debug, Clone)]
pub(super) struct RuntimeOpsLifecycleDurabilityAuthority {
    action: crate::meerkat_machine::dsl::RuntimeOpsLifecycleDurabilityAction,
}

/// Private-field witness that the generated final-unregister durability
/// verdict selected `DeleteSnapshot`. Store finalization tokens must consume
/// this witness, so callers cannot turn a generic lifecycle commit into an
/// ops-snapshot deletion.
pub(crate) struct DeleteOpsFinalizationAuthority {
    _private: (),
}

/// Private-field witness that the generated final-unregister durability
/// verdict selected `RetainSnapshot`. The runtime may preserve the retired ops
/// epoch, but it must still persist the completed lifecycle image without an
/// unfinished unregister-progress prefix.
pub(crate) struct RetainOpsFinalizationAuthority {
    _private: (),
}

#[cfg(test)]
impl DeleteOpsFinalizationAuthority {
    pub(crate) fn for_store_test() -> Self {
        Self { _private: () }
    }
}

impl RuntimeOpsLifecycleDurabilityAuthority {
    #[cfg(test)]
    pub(super) fn action(
        &self,
    ) -> crate::meerkat_machine::dsl::RuntimeOpsLifecycleDurabilityAction {
        self.action
    }

    fn deletes_snapshot(&self) -> bool {
        self.action
            == crate::meerkat_machine::dsl::RuntimeOpsLifecycleDurabilityAction::DeleteSnapshot
    }

    fn delete_ops_finalization_authority(&self) -> Option<DeleteOpsFinalizationAuthority> {
        self.deletes_snapshot()
            .then_some(DeleteOpsFinalizationAuthority { _private: () })
    }

    fn retain_ops_finalization_authority(&self) -> Option<RetainOpsFinalizationAuthority> {
        (self.action
            == crate::meerkat_machine::dsl::RuntimeOpsLifecycleDurabilityAction::RetainSnapshot)
            .then_some(RetainOpsFinalizationAuthority { _private: () })
    }
}

/// Runtime-owned decorator for surface executors that delegate adapter
/// unregister to `MeerkatMachine`.
///
/// The machine mints the attachment ID and retains the matching ID beside the
/// loop `JoinHandle`; neither a surface nor a stale executor can manufacture
/// authority over a replacement attachment.
pub(super) enum MachineManagedPostStopFence {
    AwaitingStop,
    Retained(crate::tokio::sync::OwnedMutexGuard<()>),
    UnregisterSagaOwned,
    NeedsFence,
}

struct MachineManagedPostStopExecutor {
    inner: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    machine: std::sync::Weak<MeerkatMachine>,
    session_id: SessionId,
    attachment_id: RuntimeLoopAttachmentId,
    post_stop_fence: MachineManagedPostStopFence,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl meerkat_core::lifecycle::CoreExecutor for MachineManagedPostStopExecutor {
    // The loop speaks to this decorator; the executor inside it is the one
    // that reads which dispatch an apply is. The body is the bare call: the
    // effect-authority audit reads a pure forward as one tail call.
    #[allow(clippy::semicolon_if_nothing_returned)]
    fn state_first_dispatch(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
        first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
    ) {
        self.inner.state_first_dispatch(run_id, first_dispatch)
    }

    fn supports_work_authorization(&self) -> bool {
        self.inner.supports_work_authorization()
    }

    fn boundary_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorBoundaryHandle>> {
        self.inner.boundary_handle()
    }

    fn interrupt_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorInterruptHandle>> {
        self.inner.interrupt_handle()
    }

    fn publication_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>> {
        self.inner.publication_handle()
    }

    fn machine_managed_post_stop_unregister(&self) -> bool {
        // The machine samples this capability from `inner` before constructing
        // the decorator and retains the exact attachment-local cleanup handle.
        // Reporting it again here would make an already-managed executor look
        // eligible for a second layer of machine-managed decoration.
        false
    }

    fn post_stop_cleanup_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPostStopCleanupHandle>> {
        // The inner handle is captured before decoration and published beside
        // the exact attachment. The decorated loop owns only the fenced handoff
        // into that machine-retained cleanup authority.
        None
    }

    fn turn_finalization_boundary_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationBoundaryHandle>> {
        self.inner.turn_finalization_boundary_handle()
    }

    fn pre_dequeue_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPreDequeueHandle>> {
        self.inner.pre_dequeue_handle()
    }

    fn transcript_notice_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle>> {
        self.inner.transcript_notice_handle()
    }

    async fn apply(
        &mut self,
        run_id: meerkat_core::lifecycle::RunId,
        primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<
        meerkat_core::lifecycle::core_executor::CoreApplyOutput,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        self.inner.apply(run_id, primitive).await
    }

    async fn checkpoint_committed_session_snapshot(
        &mut self,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner
            .checkpoint_committed_session_snapshot(session_snapshot)
            .await
    }

    async fn acknowledge_committed_session_boundary(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner
            .acknowledge_committed_session_boundary(authority)
            .await
    }

    async fn reconcile_committed_compaction_projections(
        &mut self,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner
            .reconcile_committed_compaction_projections(intents)
            .await
    }

    async fn acknowledge_compaction_finalization(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner
            .acknowledge_compaction_finalization(authority)
            .await
    }

    async fn abort_uncommitted_compaction_projections(
        &mut self,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner.abort_uncommitted_compaction_projections().await
    }

    async fn abort_rejected_run_projections(
        &mut self,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner.abort_rejected_run_projections().await
    }

    async fn publish_boundary_appends_discarded(
        &mut self,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner
            .publish_boundary_appends_discarded(discarded)
            .await
    }

    async fn publish_interaction_terminals(
        &mut self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        self.inner.publish_interaction_terminals(events).await
    }

    async fn cancel_after_boundary(
        &mut self,
        reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        self.inner.cancel_after_boundary(reason).await
    }

    async fn stop_runtime_executor(
        &mut self,
        reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        use meerkat_core::lifecycle::core_executor::CoreExecutorError;

        self.inner.stop_runtime_executor(reason).await?;
        let machine = self.machine.upgrade().ok_or_else(|| {
            CoreExecutorError::control_failed_runtime(format!(
                "runtime machine disappeared before post-stop cleanup fencing for session {}",
                self.session_id
            ))
        })?;
        self.post_stop_fence = machine
            .lock_post_stop_cleanup_attachment(&self.session_id, self.attachment_id)
            .await
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))?;
        Ok(())
    }

    async fn cleanup_after_runtime_stop_terminalized(
        &mut self,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        use meerkat_core::lifecycle::core_executor::CoreExecutorError;

        let machine = self.machine.upgrade().ok_or_else(|| {
            CoreExecutorError::control_failed_runtime(format!(
                "runtime machine disappeared before post-stop unregister for session {}",
                self.session_id
            ))
        })?;
        let fence = std::mem::replace(
            &mut self.post_stop_fence,
            MachineManagedPostStopFence::NeedsFence,
        );
        let gate_guard = match fence {
            MachineManagedPostStopFence::Retained(gate_guard) => gate_guard,
            MachineManagedPostStopFence::UnregisterSagaOwned => return Ok(()),
            MachineManagedPostStopFence::NeedsFence => {
                match machine
                    .lock_post_stop_cleanup_attachment(&self.session_id, self.attachment_id)
                    .await
                    .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))?
                {
                    MachineManagedPostStopFence::Retained(gate_guard) => gate_guard,
                    MachineManagedPostStopFence::UnregisterSagaOwned => return Ok(()),
                    MachineManagedPostStopFence::AwaitingStop
                    | MachineManagedPostStopFence::NeedsFence => {
                        return Err(CoreExecutorError::control_failed_runtime(format!(
                            "post-stop cleanup for session {} failed to reacquire its exact mutation fence",
                            self.session_id
                        )));
                    }
                }
            }
            MachineManagedPostStopFence::AwaitingStop => {
                self.post_stop_fence = MachineManagedPostStopFence::AwaitingStop;
                return Err(CoreExecutorError::control_failed_runtime(format!(
                    "post-stop cleanup for session {} has no retained mutation fence",
                    self.session_id
                )));
            }
        };
        machine
            .complete_terminalized_runtime_loop_cleanup_if_current_with_guard(
                &self.session_id,
                self.attachment_id,
                gate_guard,
            )
            .await
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))
    }
}

#[cfg(test)]
mod machine_managed_executor_forwarding_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ProjectionForwardingProbe {
        reconciles: Arc<AtomicUsize>,
        compaction_aborts: Arc<AtomicUsize>,
        rejected_run_aborts: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for ProjectionForwardingProbe {
        async fn apply(
            &mut self,
            _run_id: meerkat_core::RunId,
            _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<
            meerkat_core::lifecycle::core_executor::CoreApplyOutput,
            meerkat_core::lifecycle::CoreExecutorError,
        > {
            Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                "compaction forwarding probe cannot apply turns".to_string(),
            ))
        }

        async fn reconcile_committed_compaction_projections(
            &mut self,
            intents: &[meerkat_core::CompactionProjectionIntent],
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            assert!(intents.is_empty());
            self.reconciles.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn abort_uncommitted_compaction_projections(
            &mut self,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            self.compaction_aborts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn abort_rejected_run_projections(
            &mut self,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            self.rejected_run_aborts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn machine_managed_post_stop_decorator_forwards_projection_contract() {
        let reconciles = Arc::new(AtomicUsize::new(0));
        let compaction_aborts = Arc::new(AtomicUsize::new(0));
        let rejected_run_aborts = Arc::new(AtomicUsize::new(0));
        let mut executor = MachineManagedPostStopExecutor {
            inner: Box::new(ProjectionForwardingProbe {
                reconciles: Arc::clone(&reconciles),
                compaction_aborts: Arc::clone(&compaction_aborts),
                rejected_run_aborts: Arc::clone(&rejected_run_aborts),
            }),
            machine: std::sync::Weak::new(),
            session_id: SessionId::new(),
            attachment_id: RuntimeLoopAttachmentId::new(),
            post_stop_fence: MachineManagedPostStopFence::AwaitingStop,
        };

        meerkat_core::lifecycle::CoreExecutor::reconcile_committed_compaction_projections(
            &mut executor,
            &[],
        )
        .await
        .expect("decorator must forward exact empty compaction authority");
        meerkat_core::lifecycle::CoreExecutor::abort_uncommitted_compaction_projections(
            &mut executor,
        )
        .await
        .expect("decorator must forward rejected-boundary compaction cleanup");
        meerkat_core::lifecycle::CoreExecutor::abort_rejected_run_projections(&mut executor)
            .await
            .expect("decorator must forward whole rejected-run projection cleanup");

        assert_eq!(reconciles.load(Ordering::SeqCst), 1);
        assert_eq!(compaction_aborts.load(Ordering::SeqCst), 1);
        assert_eq!(rejected_run_aborts.load(Ordering::SeqCst), 1);
    }

    /// Keeps what it is told of a dispatch, with the run it names.
    struct FirstDispatchProbe {
        stated: Arc<
            std::sync::Mutex<
                Vec<(
                    meerkat_core::RunId,
                    meerkat_core::lifecycle::RunFirstDispatch,
                )>,
            >,
        >,
    }

    #[async_trait::async_trait]
    impl meerkat_core::lifecycle::CoreExecutor for FirstDispatchProbe {
        fn state_first_dispatch(
            &mut self,
            run_id: &meerkat_core::RunId,
            first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
        ) {
            self.stated
                .lock()
                .expect("the stated dispatches")
                .push((run_id.clone(), first_dispatch));
        }

        async fn apply(
            &mut self,
            _run_id: meerkat_core::RunId,
            _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
        ) -> Result<
            meerkat_core::lifecycle::core_executor::CoreApplyOutput,
            meerkat_core::lifecycle::CoreExecutorError,
        > {
            Err(meerkat_core::lifecycle::CoreExecutorError::Internal(
                "the first dispatch probe applies no turn".to_string(),
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), meerkat_core::lifecycle::CoreExecutorError> {
            Ok(())
        }
    }

    /// The executor the machine wraps for its post-stop cleanup is the one
    /// the loop speaks to. What the loop states of a dispatch reaches the
    /// executor inside it, for the run it names: without that the inner
    /// executor reads every dispatch as one that cannot be shown first.
    #[test]
    fn machine_managed_post_stop_decorator_hands_on_what_the_loop_states_of_a_dispatch() {
        use meerkat_core::lifecycle::RunFirstDispatch;

        let stated = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut executor = MachineManagedPostStopExecutor {
            inner: Box::new(FirstDispatchProbe {
                stated: Arc::clone(&stated),
            }),
            machine: std::sync::Weak::new(),
            session_id: SessionId::new(),
            attachment_id: RuntimeLoopAttachmentId::new(),
            post_stop_fence: MachineManagedPostStopFence::AwaitingStop,
        };
        let first_run = meerkat_core::RunId::new();
        let later_run = meerkat_core::RunId::new();

        meerkat_core::lifecycle::CoreExecutor::state_first_dispatch(
            &mut executor,
            &first_run,
            RunFirstDispatch::Shown,
        );
        meerkat_core::lifecycle::CoreExecutor::state_first_dispatch(
            &mut executor,
            &later_run,
            RunFirstDispatch::NotShown,
        );

        assert_eq!(
            *stated.lock().expect("the stated dispatches"),
            vec![
                (first_run, RunFirstDispatch::Shown),
                (later_run, RunFirstDispatch::NotShown)
            ],
            "the inner executor is told each statement, with its run"
        );
    }
}

/// Mechanical result of publishing a runtime session entry. The generated
/// registration phase remains authoritative; this only tells the command
/// shell whether the entry it just inserted was reconstructed at the durable
/// unregister retry boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegisterSessionInnerOutcome {
    Existing,
    Inserted,
    InsertedColdRecoveredDraining,
}

impl RegisterSessionInnerOutcome {
    #[must_use]
    pub(super) const fn inserted(self) -> bool {
        matches!(self, Self::Inserted | Self::InsertedColdRecoveredDraining)
    }

    #[must_use]
    const fn from_storeless_inserted(inserted: bool) -> Self {
        if inserted {
            Self::Inserted
        } else {
            Self::Existing
        }
    }
}

/// Register a fresh entry authority under the entry's runtime epoch. The epoch
/// is non-optional for the same reason as in
/// [`super::dsl_authority::new_registered_authority`]: this constructor only
/// serves lanes that own a runtime session entry.
fn fresh_registered_runtime_authority(
    session_id: &SessionId,
    runtime_epoch_id: &meerkat_core::RuntimeEpochId,
    context: &'static str,
) -> Result<crate::meerkat_machine::dsl::MeerkatMachineAuthority, RuntimeDriverError> {
    let mut authority = super::dsl_authority::new_initialized_authority(context);
    crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut authority,
        crate::meerkat_machine::dsl::MeerkatMachineInput::RegisterSession {
            session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
            runtime_epoch_id: Some(crate::meerkat_machine::dsl::RuntimeEpochId::from_domain(
                runtime_epoch_id,
            )),
            initial_run_start_holds: std::collections::BTreeSet::new(),
        },
    )
    .map_err(|err| {
        RuntimeDriverError::Internal(super::dsl_authority::map_error(
            err,
            "fresh session registration",
        ))
    })?;
    Ok(authority)
}

#[cfg(test)]
pub(super) fn replay_durable_unregister_progress(
    authority: &mut crate::meerkat_machine::dsl::MeerkatMachineAuthority,
    session_id: &SessionId,
    progress: Option<&crate::store::MachineUnregisterProgressSnapshot>,
) -> Result<(), RuntimeDriverError> {
    replay_durable_unregister_progress_id(
        authority,
        // A test's own authority value counts for itself.
        &crate::session_quiescence::SessionQuiescenceCounter::new(),
        &crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
        progress,
    )
}

/// `quiescence` is the counter that belongs to `authority`.
pub(super) fn replay_durable_unregister_progress_id(
    authority: &mut crate::meerkat_machine::dsl::MeerkatMachineAuthority,
    quiescence: &crate::session_quiescence::SessionQuiescenceCounter,
    session_id: &crate::meerkat_machine::dsl::SessionId,
    progress: Option<&crate::store::MachineUnregisterProgressSnapshot>,
) -> Result<(), RuntimeDriverError> {
    let Some(progress) = progress else {
        return Ok(());
    };
    let state = authority.state();
    // The recovered convergence replays the disposition the unregister began
    // with. In process, it keeps exactly the inputs the uninterrupted stop
    // would. After a real restart every non-terminal input comes back
    // recovered, so a replayed Keep keeps every input still open in the store,
    // one admitted live before the crash included. That is crash-consistent:
    // no caller was told its input was refused before the stop committed, and
    // a registration that served live work before the unregister began
    // recorded Stop.
    let (queued_inputs, requeue_max_age_ms) = match progress.requeue_max_age_ms() {
        Some(max_age_ms) => (
            crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Requeue,
            max_age_ms,
        ),
        None if progress.keeps_recovered_inputs() => (
            crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Keep,
            0,
        ),
        None => (
            crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Stop,
            0,
        ),
    };
    let begin = crate::meerkat_machine::dsl::MeerkatMachineInput::BeginUnregisterSession {
        session_id: session_id.clone(),
        agent_runtime_id: state.active_runtime_id.clone(),
        fence_token: state.active_fence_token,
        generation: state.active_runtime_generation,
        runtime_epoch_id: state.active_runtime_epoch_id.clone(),
        queued_inputs,
        requeue_max_age_ms,
    };
    crate::session_quiescence::doors::counted_apply(authority, quiescence, begin).map_err(
        |error| RuntimeDriverError::RecoveryCorruption {
            reason: format!(
                "failed to replay durable unregister drain for session {}: {error}",
                session_id.0
            ),
        },
    )?;

    let mut feedback = Vec::new();
    if !progress.runtime_loop_drain_pending() {
        feedback.push(
            crate::meerkat_machine::dsl::MeerkatMachineInput::RuntimeLoopStoppedForUnregister {
                session_id: session_id.clone(),
                forced_abort: progress.runtime_loop_forced_abort(),
            },
        );
    }
    if !progress.comms_drain_exit_pending() {
        feedback.push(
            crate::meerkat_machine::dsl::MeerkatMachineInput::CommsDrainExitedForUnregister {
                session_id: session_id.clone(),
                forced_abort: progress.comms_drain_forced_abort(),
            },
        );
    }
    if !progress.completion_waiter_drain_pending() {
        feedback.push(
            crate::meerkat_machine::dsl::MeerkatMachineInput::CompletionWaitersResolvedForUnregister {
                session_id: session_id.clone(),
            },
        );
    }
    for input in feedback {
        crate::session_quiescence::doors::counted_apply(authority, quiescence, input).map_err(
            |error| RuntimeDriverError::RecoveryCorruption {
                reason: format!(
                    "failed to replay durable unregister feedback for session {}: {error}",
                    session_id.0
                ),
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod unregister_progress_recovery_tests {
    use super::*;

    // An in-process reload can keep the durable epoch while publishing
    // a different registration with a new mutation gate. Keep the old
    // gate alive to exercise delayed callers that still own a reference.
    async fn reloaded_registration() -> (
        Arc<MeerkatMachine>,
        RuntimeSessionRegistrationWitness,
        SessionMutationGate,
        RuntimeSessionRegistrationWitness,
    ) {
        let machine = Arc::new(
            MeerkatMachine::persistent_without_blobs(Arc::new(
                crate::store::InMemoryRuntimeStore::new(),
            ))
            .expect("persistent machine"),
        );
        let session = SessionId::new();
        machine
            .register_session(session.clone())
            .await
            .expect("first registration");
        let before = machine
            .current_session_registration_witness(&session)
            .await
            .expect("exact predecessor");
        let gate = before.registration_gate().expect("retain predecessor gate");
        machine
            .persist_current_ops_lifecycle_for_test(&session)
            .await
            .expect("stored epoch");
        assert!(
            machine
                .force_session_durability_reload_required_for_test(&session)
                .await
        );
        assert_eq!(
            machine
                .recover_or_discard_reload_required_registration_if_current(&before)
                .await
                .expect("reload"),
            ReloadRequiredRegistrationDisposition::Discarded
        );
        let after = machine
            .current_session_registration_witness(&session)
            .await
            .expect("exact successor");
        assert_eq!(before.epoch_id(), after.epoch_id());
        assert_ne!(before, after);
        (machine, before, gate, after)
    }

    #[tokio::test]
    async fn a_delayed_cold_drain_cannot_unregister_a_reloaded_session() {
        let (machine, before, _gate, after) = reloaded_registration().await;
        machine
            .conclude_cold_recovered_unregister_drain_before(
                &before,
                unregister_caller_wait_deadline(),
            )
            .await
            .expect("obsolete drain is already settled");
        assert_eq!(
            machine
                .current_session_registration_witness(before.session_id())
                .await,
            Some(after.clone()),
        );
        assert!(
            machine
                .unregister_session_registration_until_terminal_if_current(&after)
                .await
                .expect("the exact successor can still retire")
        );
    }

    #[tokio::test]
    async fn rejected_materialization_cannot_unregister_a_reloaded_session() {
        let (machine, before, _gate, after) = reloaded_registration().await;
        machine
            .unregister_rejected_materialization(&before)
            .await
            .expect("rejecting an old materialization is idempotent");
        assert_eq!(
            machine
                .current_session_registration_witness(before.session_id())
                .await,
            Some(after.clone()),
        );
        machine
            .unregister_rejected_materialization(&after)
            .await
            .expect("a failed materialization may retire its own registration");
        assert!(
            machine
                .current_session_registration_witness(after.session_id())
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_delayed_watcher_cannot_unregister_a_reloaded_session() {
        let (machine, before, _gate, after) = reloaded_registration().await;
        // The callback observed its slot before the registration changed.
        // Admission must recheck the slot even when the epoch still agrees.
        let slot = crate::runtime_loop::RuntimeLoopTeardownSlot::pending();
        let wait = machine
            .join_or_start_unregister_teardown_for_watcher(
                before.session_id(),
                before.epoch_id(),
                &slot,
                unregister_caller_wait_deadline(),
            )
            .await
            .expect("ignore the late watcher");
        assert!(matches!(wait, RuntimeLoopTeardownWait::Settled));
        assert_eq!(
            machine
                .current_session_registration_witness(before.session_id())
                .await,
            Some(after.clone()),
        );
        assert!(
            machine
                .unregister_session_registration_until_terminal_if_current(&after)
                .await
                .expect("the exact successor can still retire")
        );
    }

    #[tokio::test]
    async fn a_delayed_unregister_never_waits_on_the_replaced_registration_gate() {
        let (machine, before, gate, after) = reloaded_registration().await;
        let _held = gate.try_lock().expect("old gate is free after reload");
        let changed = crate::tokio::time::timeout(
            std::time::Duration::from_secs(2),
            machine.unregister_session_registration_until_terminal_if_current(&before),
        )
        .await
        .expect("a stale unregister must not wait on the old gate")
        .expect("a stale unregister is not a durability error");
        assert!(!changed);
        assert_eq!(
            machine
                .current_session_registration_witness(before.session_id())
                .await,
            Some(after.clone()),
        );
        assert!(
            machine
                .unregister_session_registration_until_terminal_if_current(&after)
                .await
                .expect("the held gate belongs to another registration")
        );
    }

    #[test]
    fn durable_unregister_progress_replays_through_generated_feedback() {
        let session_id = SessionId::new();
        let mut authority = fresh_registered_runtime_authority(
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
            "durable unregister progress replay test",
        )
        .expect("fresh authority");
        let progress =
            crate::store::MachineUnregisterProgressSnapshot::new(false, true, false, true, false);

        replay_durable_unregister_progress(&mut authority, &session_id, Some(&progress))
            .expect("generated unregister progress replay");

        let state = authority.state();
        assert_eq!(
            state.registration_phase,
            crate::meerkat_machine::dsl::RegistrationPhase::Draining
        );
        assert!(!state.unregister_runtime_loop_drain_pending);
        assert!(state.unregister_comms_drain_exit_pending);
        assert!(!state.unregister_completion_waiter_drain_pending);
        assert!(state.unregister_runtime_loop_forced_abort);
        assert!(!state.unregister_comms_drain_forced_abort);
    }

    /// A crash after an unregister began with the requeue disposition, and
    /// before its stop committed, leaves the disposition in the unregister's
    /// progress record. The recovered convergence replays it, so its stop
    /// keeps the eligible queued prompt, marked with the same max age, as the
    /// uninterrupted stop would. A progress record without it replays the
    /// stop disposition, which keeps nothing.
    #[tokio::test]
    async fn a_recovered_unregister_keeps_what_the_interrupted_one_would() {
        use crate::traits::RuntimeDriver as _;

        for (recorded_max_age_ms, expect_kept) in [(Some(900_000), true), (None, false)] {
            let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(
                crate::identifiers::LogicalRuntimeId::new("recovered-requeue-unregister"),
            );
            driver
                .ensure_contract_session_authority()
                .expect("contract session authority");
            let prompt = crate::input::Input::Prompt(crate::input::PromptInput::new(
                "queued when the process stopped",
                None,
            ));
            let prompt_id = prompt.id().clone();
            assert!(driver.accept_input(prompt).await.unwrap().is_accepted());
            let progress = crate::store::MachineUnregisterProgressSnapshot::new(
                true, true, true, false, false,
            )
            .with_requeue_max_age_ms(recorded_max_age_ms);
            {
                let authority = driver.shared_dsl_authority();
                let mut authority = authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let session_id = authority
                    .state()
                    .session_id
                    .clone()
                    .expect("the contract session is registered");
                replay_durable_unregister_progress_id(
                    &mut authority,
                    &crate::session_quiescence::SessionQuiescenceCounter::new(),
                    &session_id,
                    Some(&progress),
                )
                .expect("the recovered convergence replays the unregister");
            }

            let active = driver.active_input_ids();
            let before_exit = driver.stop_retained_input_ids(&active).unwrap();
            let retained = driver.stop_non_terminal_inputs(&before_exit).unwrap();

            let state = driver.input_state(&prompt_id).expect("the prompt's row");
            if expect_kept {
                assert_eq!(retained, vec![prompt_id.clone()]);
                assert_eq!(
                    state.stop_requeue.map(|mark| mark.max_age_ms),
                    Some(900_000)
                );
                assert_eq!(
                    driver.input_phase(&prompt_id),
                    Some(crate::input_state::InputLifecycleState::Queued)
                );
            } else {
                assert!(retained.is_empty());
                assert!(state.stop_requeue.is_none());
                assert_eq!(
                    driver.input_terminal_outcome(&prompt_id),
                    Some(crate::input_state::InputTerminalOutcome::Abandoned {
                        reason: crate::input_state::InputAbandonReason::Stopped
                    })
                );
            }
        }
    }

    /// The machine grants a keep only to a registration that served no live
    /// work. A keep unregister begun after an input was admitted live to the
    /// registration (here, replayed from a progress record that carries the
    /// keep) records Stop: its stop ends the admitted input as stopped and
    /// keeps nothing. A crash recovery replays the keep before anything is
    /// admitted, so its keep stands
    /// (`a_replayed_keep_unregister_keeps_what_the_new_process_recovered`).
    #[tokio::test]
    async fn a_keep_unregister_after_a_live_admission_begins_as_stop() {
        use crate::traits::RuntimeDriver as _;

        let mut driver = crate::driver::ephemeral::EphemeralRuntimeDriver::new(
            crate::identifiers::LogicalRuntimeId::new("recovered-keep-unregister"),
        );
        driver
            .ensure_contract_session_authority()
            .expect("contract session authority");
        let prompt = crate::input::Input::Prompt(crate::input::PromptInput::new(
            "admitted while the registration stood",
            None,
        ));
        let prompt_id = prompt.id().clone();
        assert!(driver.accept_input(prompt).await.unwrap().is_accepted());
        let progress =
            crate::store::MachineUnregisterProgressSnapshot::new(true, true, true, false, false)
                .with_keeps_recovered_inputs(true);
        {
            let authority = driver.shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let session_id = authority
                .state()
                .session_id
                .clone()
                .expect("the contract session is registered");
            replay_durable_unregister_progress_id(
                &mut authority,
                &crate::session_quiescence::SessionQuiescenceCounter::new(),
                &session_id,
                Some(&progress),
            )
            .expect("the unregister begins");
            assert_eq!(
                authority.state().unregister_queued_inputs,
                crate::meerkat_machine::dsl::UnregisterQueuedInputsDisposition::Stop,
                "a registration that served live work keeps nothing"
            );
            assert_eq!(authority.state().unregister_requeue_max_age_ms, 0);
        }

        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        let retained = driver.stop_non_terminal_inputs(&before_exit).unwrap();
        assert!(retained.is_empty(), "an admitted input is not kept");
        let state = driver.input_state(&prompt_id).expect("the prompt's row");
        assert!(state.stop_requeue.is_none());
        assert_eq!(
            driver.input_terminal_outcome(&prompt_id),
            Some(crate::input_state::InputTerminalOutcome::Abandoned {
                reason: crate::input_state::InputAbandonReason::Stopped
            })
        );
    }

    #[test]
    fn crash_recovered_pending_producers_close_as_forced_process_loss() {
        let session_id = SessionId::new();
        let progress =
            crate::store::MachineUnregisterProgressSnapshot::new(true, true, true, false, false);
        let observations = UnregisterTeardownMechanicalObservations::from_durable_process_recovery(
            Some(&progress),
        );
        assert!(
            observations
                .runtime_loop_forced_abort
                .load(std::sync::atomic::Ordering::Acquire)
        );
        assert!(
            observations
                .comms_drain_forced_abort
                .load(std::sync::atomic::Ordering::Acquire)
        );

        let mut authority = fresh_registered_runtime_authority(
            &session_id,
            &meerkat_core::RuntimeEpochId::new(),
            "crash-recovered unregister process-loss test",
        )
        .expect("fresh authority");
        replay_durable_unregister_progress(&mut authority, &session_id, Some(&progress))
            .expect("durable BeginUnregister replay");
        for input in [
            crate::meerkat_machine::dsl::MeerkatMachineInput::RuntimeLoopStoppedForUnregister {
                session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                forced_abort: observations
                    .runtime_loop_forced_abort
                    .load(std::sync::atomic::Ordering::Acquire),
            },
            crate::meerkat_machine::dsl::MeerkatMachineInput::CommsDrainExitedForUnregister {
                session_id: crate::meerkat_machine::dsl::SessionId::from_domain(&session_id),
                forced_abort: observations
                    .comms_drain_forced_abort
                    .load(std::sync::atomic::Ordering::Acquire),
            },
        ] {
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(&mut authority, input)
                .expect("recovered producer feedback must apply");
        }
        let state = authority.state();
        assert!(!state.unregister_runtime_loop_drain_pending);
        assert!(!state.unregister_comms_drain_exit_pending);
        assert!(state.unregister_runtime_loop_forced_abort);
        assert!(state.unregister_comms_drain_forced_abort);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod ops_persistence_worker_tests {
    use super::*;
    use meerkat_core::ops_lifecycle::{
        OperationId, OperationKind, OperationSpec, OpsLifecycleError, OpsLifecycleRegistry,
    };

    #[tokio::test]
    async fn cancelled_prepared_archive_candidate_never_starts_detached_persistence_worker() {
        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let machine = MeerkatMachine::persistent(
            Arc::clone(&store),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine");
        let session_id = SessionId::new();
        machine
            .register_session(session_id.clone())
            .await
            .expect("register durable preparation fixture");

        let prepared = machine
            .prepare_archive_session_registration(session_id.clone(), false, None)
            .await
            .expect("prepare cold candidate without publishing it");
        assert!(
            prepared.ops_lifecycle_persistence_receiver.is_some(),
            "prepared candidate must retain the unstarted persistence receiver"
        );
        assert!(
            prepared.entry.ops_lifecycle_persistence_worker.is_none(),
            "pre-publication candidate must not own a started persistence worker"
        );

        // Dropping the prepared candidate models cancellation or a stale
        // publication witness. The receiver and its entry-owned sender close
        // synchronously; no JoinHandle exists to detach.
        drop(prepared);

        machine
            .unregister_session(&session_id)
            .await
            .expect("cleanup original registration and its owned worker");
    }

    // Idle-CPU regression gate: the persistence worker is change-notified
    // (it blocks on the mpsc request channel), never interval-polled. An
    // idle session must cost the worker zero store traffic — the loop only
    // wakes for queued snapshot requests and exits when the channel closes.
    #[tokio::test]
    async fn idle_persistence_worker_writes_nothing_and_exits_on_channel_close() {
        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let runtime_id = LogicalRuntimeId::new("ops-worker-idle-test");
        let (persist_tx, persist_rx) = crate::tokio::sync::mpsc::unbounded_channel();
        let worker = spawn_ops_lifecycle_persistence_worker(
            Arc::clone(&store),
            runtime_id.clone(),
            persist_rx,
            store
                .execution_custody()
                .map(|owner| owner.try_acquire_shared().map(Arc::new))
                .transpose(),
        )
        .expect("persistence worker");

        drop(persist_tx);
        join_ops_lifecycle_persistence_worker(worker)
            .await
            .expect("idle worker must join once the request channel closes");

        assert!(
            store
                .load_ops_lifecycle(&runtime_id)
                .await
                .expect("in-memory store read")
                .is_none(),
            "idle persistence worker persisted a snapshot without any request"
        );
    }

    #[tokio::test]
    async fn unregister_closes_and_joins_ops_persistence_before_late_callback() {
        let store: Arc<dyn RuntimeStore> = Arc::new(crate::store::InMemoryRuntimeStore::new());
        let runtime_id = LogicalRuntimeId::new("ops-worker-unregister-test");
        let epoch_id = meerkat_core::RuntimeEpochId::new();
        let cursor_state = Arc::new(meerkat_core::EpochCursorState::new());
        let registry = Arc::new(crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new());
        let (persist_tx, persist_rx) = crate::tokio::sync::mpsc::unbounded_channel();
        let worker = spawn_ops_lifecycle_persistence_worker(
            Arc::clone(&store),
            runtime_id.clone(),
            persist_rx,
            store
                .execution_custody()
                .map(|owner| owner.try_acquire_shared().map(Arc::new))
                .transpose(),
        )
        .expect("persistence worker");
        registry.set_persistence_channel(persist_tx, epoch_id.clone(), cursor_state);

        let operation_id = OperationId::new();
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: SessionId::new(),
                display_name: "detached callback".into(),
                source_label: "ops worker test".into(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();
        retire_ops_lifecycle_owner_for_unregister(Arc::clone(&registry), "test unregister".into())
            .await
            .unwrap();
        join_ops_lifecycle_persistence_worker(worker)
            .await
            .expect("closed persistence worker must join");

        let persisted = store
            .load_ops_lifecycle(&runtime_id)
            .await
            .unwrap()
            .expect("terminal owner snapshot must be durable before join");
        assert_eq!(persisted.epoch_id, epoch_id);
        assert_eq!(
            registry.report_progress(
                &operation_id,
                meerkat_core::ops_lifecycle::OperationProgressUpdate {
                    message: "late".into(),
                    percent: None,
                },
            ),
            Err(OpsLifecycleError::OwnerRetired)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn unregister_ops_retirement_does_not_block_its_async_persistence_owner() {
        let epoch_id = meerkat_core::RuntimeEpochId::new();
        let cursor_state = Arc::new(meerkat_core::EpochCursorState::new());
        let registry = Arc::new(crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new());
        let (persist_tx, mut persist_rx) = crate::tokio::sync::mpsc::unbounded_channel();
        registry.set_persistence_channel(persist_tx, epoch_id, cursor_state);

        let operation_id = OperationId::new();
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: SessionId::new(),
                display_name: "current-thread persistence".into(),
                source_label: "ops worker liveness test".into(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .unwrap();
        registry.provisioning_succeeded(&operation_id).unwrap();

        let persistence_owner = crate::tokio::spawn(async move {
            while let Some(request) = persist_rx.recv().await {
                request.complete(Ok(()));
            }
        });
        crate::tokio::time::timeout(
            std::time::Duration::from_secs(1),
            retire_ops_lifecycle_owner_for_unregister(
                Arc::clone(&registry),
                "current-thread unregister".into(),
            ),
        )
        .await
        .expect("owned blocking retirement must leave the async persistence owner runnable")
        .expect("ops retirement must converge");
        persistence_owner
            .await
            .expect("sealed persistence owner must exit");
    }
}

fn runtime_ops_lifecycle_durability_authority_from_effects(
    session_id: &SessionId,
    effects: &[crate::meerkat_machine::dsl::MeerkatMachineEffect],
) -> Result<RuntimeOpsLifecycleDurabilityAuthority, RuntimeDriverError> {
    let expected_session_id = crate::meerkat_machine::dsl::SessionId::from_domain(session_id);
    effects
        .iter()
        .find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RuntimeOpsLifecycleDurabilityResolved {
                session_id,
                action,
                ..
            } if session_id == &expected_session_id => {
                Some(RuntimeOpsLifecycleDurabilityAuthority { action: *action })
            }
            _ => None,
        })
        .ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "UnregisterSession for session '{session_id}' emitted no RuntimeOpsLifecycleDurabilityResolved effect"
            ))
        })
}

async fn persist_ops_lifecycle_request(
    store: &Arc<dyn RuntimeStore>,
    runtime_id: &LogicalRuntimeId,
    request: crate::ops_lifecycle::OpsLifecyclePersistenceRequest,
) {
    let result = store
        .persist_ops_lifecycle(runtime_id, request.snapshot())
        .await
        .map_err(|error| {
            meerkat_core::ops_lifecycle::OpsLifecycleError::Internal(format!(
                "failed to persist ops lifecycle snapshot: {error}"
            ))
        });
    if let Err(error) = &result {
        tracing::warn!(
            %runtime_id,
            error = %error,
            "failed to persist ops lifecycle snapshot"
        );
    }
    request.complete(result);
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_ops_lifecycle_persistence_worker(
    store: Arc<dyn RuntimeStore>,
    runtime_id: LogicalRuntimeId,
    mut persist_rx: OpsLifecyclePersistenceReceiver,
    execution_custody: Result<
        Option<Arc<crate::store::RuntimeStoreExecutionClaim>>,
        crate::store::RuntimeStoreExecutionCustodyError,
    >,
) -> Result<OpsLifecyclePersistenceWorker, RuntimeDriverError> {
    let execution_custody = execution_custody.map_err(super::execution_custody_error)?;
    let thread_name = format!("ops-lifecycle-persist-{runtime_id}");
    let worker_runtime_id = runtime_id.clone();
    let handle = std::thread::Builder::new()
        .name(thread_name)
        .spawn(move || {
            let _execution_custody = execution_custody;
            let runtime = match crate::tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    tracing::error!(
                        %worker_runtime_id,
                        error = %error,
                        "failed to start ops lifecycle persistence worker runtime"
                    );
                    return;
                }
            };
            runtime.block_on(async move {
                while let Some(request) = persist_rx.recv().await {
                    persist_ops_lifecycle_request(&store, &worker_runtime_id, request).await;
                }
            });
        })
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "failed to spawn ops lifecycle persistence worker for {runtime_id}: {error}"
            ))
        })?;
    Ok(OpsLifecyclePersistenceWorker { handle })
}

#[cfg(target_arch = "wasm32")]
fn spawn_ops_lifecycle_persistence_worker(
    store: Arc<dyn RuntimeStore>,
    runtime_id: LogicalRuntimeId,
    mut persist_rx: OpsLifecyclePersistenceReceiver,
    execution_custody: Result<
        Option<Arc<crate::store::RuntimeStoreExecutionClaim>>,
        crate::store::RuntimeStoreExecutionCustodyError,
    >,
) -> Result<OpsLifecyclePersistenceWorker, RuntimeDriverError> {
    let execution_custody = execution_custody.map_err(super::execution_custody_error)?;
    let handle = crate::tokio::spawn(async move {
        let _execution_custody = execution_custody;
        while let Some(request) = persist_rx.recv().await {
            persist_ops_lifecycle_request(&store, &runtime_id, request).await;
        }
    });
    Ok(OpsLifecyclePersistenceWorker { handle })
}

#[cfg(not(target_arch = "wasm32"))]
async fn join_ops_lifecycle_persistence_worker(
    worker: OpsLifecyclePersistenceWorker,
) -> Result<(), RuntimeDriverError> {
    crate::tokio::task::spawn_blocking(move || worker.handle.join())
        .await
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "ops lifecycle persistence join task failed: {error}"
            ))
        })?
        .map_err(|_| {
            RuntimeDriverError::Internal("ops lifecycle persistence worker panicked".into())
        })
}

#[cfg(target_arch = "wasm32")]
async fn join_ops_lifecycle_persistence_worker(
    worker: OpsLifecyclePersistenceWorker,
) -> Result<(), RuntimeDriverError> {
    worker.handle.await.map_err(|error| {
        RuntimeDriverError::Internal(format!("ops lifecycle persistence worker failed: {error}"))
    })
}

/// What a reload asks the registration it builds to keep.
pub(super) struct ReloadOperationPreservation {
    /// The operation to keep, as its owner names it.
    pub(super) request: meerkat_core::OperationRetentionRequest,
    /// The sealed operations snapshot of the registration the reload
    /// replaces, when it was not stored: the store refuses that
    /// registration's handle (its runtime's generation advanced, or its
    /// scope is still refused), so nothing of that registration is written.
    /// The registration being built takes the kept operation's record from
    /// it, and nothing else.
    pub(super) handed: Option<crate::ops_lifecycle::PersistedOpsSnapshot>,
}

/// What a reload answers when the registration it builds was not recovered
/// with the operation it was asked to keep. A refusal to keep the operation
/// answers [`RuntimeDriverError::ReloadOperationNotKept`], which names the
/// session, the operation and why it is not kept.
fn reload_operation_retention_error(
    session_id: &SessionId,
    error: crate::ops_lifecycle::OperationRetentionError,
) -> RuntimeDriverError {
    match error {
        crate::ops_lifecycle::OperationRetentionError::Refused {
            operation_id,
            refusal,
        } => RuntimeDriverError::ReloadOperationNotKept {
            session_id: session_id.clone(),
            operation_id,
            refusal,
        },
        crate::ops_lifecycle::OperationRetentionError::Lifecycle(error) => {
            RuntimeDriverError::Internal(error.to_string())
        }
    }
}

/// Seal the operations registry of a registration that is removed from the
/// session table without an unregister: the one a predecessor settlement
/// published for its drain, and the one an archive recovered.
///
/// The caller holds the table's write lock, T and the registration's
/// mutation gate, has found the entry to be exactly the one it may remove,
/// and removes it next. From the seal on, a caller that kept the registry
/// is refused every change of an operation and nothing more reaches the
/// persistence worker. The seal waits for a write in flight: that change
/// reached the registry while its registration stood, and is the session's
/// own. A failed seal removes nothing: the entry stays, with its worker, for
/// an exact retry.
pub(super) fn seal_ops_lifecycle_for_registration_removal(
    entry: &RuntimeSessionEntry,
    session_id: &SessionId,
) -> Result<(), RuntimeDriverError> {
    entry
        .ops_lifecycle
        .seal_owner_for_registration_removal()
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "failed to seal the operations registry of session {session_id} before its \
                 registration is removed: {error}"
            ))
        })
}

/// Join the persistence worker of a registration that was removed from the
/// session table with its operations registry sealed
/// ([`seal_ops_lifecycle_for_registration_removal`]).
///
/// The caller still holds T, so the worker has ended before a successor can
/// register. The seal took the worker's producer with nothing queued, so the
/// join waits for no write. An entry that never started a worker (a runtime
/// without a store) has none to join.
pub(super) async fn join_removed_registration_ops_persistence(
    entry: &mut RuntimeSessionEntry,
) -> Result<(), RuntimeDriverError> {
    match entry.ops_lifecycle_persistence_worker.take() {
        Some(worker) => join_ops_lifecycle_persistence_worker(worker).await,
        None => Ok(()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn retire_ops_lifecycle_owner_for_unregister(
    registry: Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
    reason: String,
) -> Result<(), RuntimeDriverError> {
    crate::tokio::task::spawn_blocking(move || registry.retire_owner_for_unregister(reason))
        .await
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "ops lifecycle unregister retirement task failed: {error}"
            ))
        })?
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "failed to terminalize ops lifecycle before unregister: {error}"
            ))
        })
}

#[cfg(target_arch = "wasm32")]
async fn retire_ops_lifecycle_owner_for_unregister(
    registry: Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
    reason: String,
) -> Result<(), RuntimeDriverError> {
    registry
        .retire_owner_for_unregister(reason)
        .map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "failed to terminalize ops lifecycle before unregister: {error}"
            ))
        })
}

impl MeerkatMachine {
    /// Whether an assistant-producing run input of `session_id` still awaits
    /// its boundary commit on the session's current driver, under healthy
    /// durability.
    ///
    /// Such an input is `Staged`, `Applied` or `AppliedPendingConsumption`: a
    /// run has taken it up and the run's boundary commit, the commit that
    /// makes the turn's transcript durable, has not consumed it yet. `true`
    /// covers the whole active turn, including one already terminal in the
    /// live agent whose commit is still landing. It is a machine phase, not a
    /// transcript comparison, so a turn that compacted reads the same.
    ///
    /// `Ok(false)` means exactly: durability is ready, every input of the
    /// current driver was read, and none is `Staged`, `Applied` or
    /// `AppliedPendingConsumption`. `Queued` input (and the compatibility
    /// `Accepted`) does not count, so queued work that has not started does
    /// not hold a reader back. It is not a promise that no later run will
    /// start, or that background operations are done.
    ///
    /// Everything else is an error, never `Ok(false)`:
    /// - no runtime holds the session, including a session removed while this
    ///   waited for its driver: [`RuntimeDriverError::NotReady`];
    /// - the session was given a new driver while this waited for the old
    ///   one: [`RuntimeDriverError::StaleAuthority`];
    /// - durability is degraded, for example after a failed boundary commit,
    ///   which consumes the inputs in memory before persistence fails:
    ///   [`RuntimeDriverError::RecoveryRepairBlocked`];
    /// - an input without its generated phase: [`RuntimeDriverError::Internal`].
    ///
    /// The read waits for the session driver, which a boundary commit holds
    /// until it lands, so the call can take as long as that commit. Callers
    /// bound it; a read that times out is inconclusive.
    pub async fn session_has_uncommitted_run_input(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        let (driver, durability_health) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            (Arc::clone(&entry.driver), entry.durability_health.clone())
        };
        let driver_guard = super::lock_driver_live(&driver, durability_health.as_ref())
            .await
            .map_err(degraded_gate_wait_refusal)?;
        // Only the session's current driver answers: while this waited for
        // the lock, the session may have been removed (NotReady) or given a
        // new driver (StaleAuthority), and the one held here would describe
        // nothing current.
        {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            if !Arc::ptr_eq(&entry.driver, &driver) {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "session {session_id} changed its runtime driver while its run inputs were read"
                    ),
                });
            }
            entry.require_durability_ready().map_err(|required| {
                RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: required.to_string(),
                }
            })?;
        }
        driver_guard.run_input_awaits_boundary()
    }

    fn binding_unregister_observer(
        &self,
        session_id: &SessionId,
        entry: &RuntimeSessionEntry,
    ) -> Option<RuntimeSessionUnregisterObserver> {
        let coordinator = entry.unregister_coordinator.as_ref()?;
        (coordinator.epoch_id == entry.epoch_id).then(|| {
            RuntimeSessionUnregisterObserver::new(
                RuntimeSessionRegistrationWitness::new(
                    Arc::downgrade(&self.shared),
                    session_id.clone(),
                    entry.epoch_id.clone(),
                    entry.mutation_gate.downgrade(),
                ),
                coordinator.coordinator_id,
                coordinator.result_rx.clone(),
                Arc::clone(&coordinator.recorded),
            )
        })
    }

    async fn validate_binding_registration_transaction(
        &self,
        session_id: &SessionId,
        attempt: &mut IdempotentBindingPreparationAttempt,
    ) -> Result<(), RuntimeDriverError> {
        let sessions = self.sessions.read().await;
        if let Some(entry) = sessions.get(session_id)
            && let Some(error) = entry.registration_blocked_by_unregister(session_id)
        {
            if matches!(error, RuntimeDriverError::NotReady { .. })
                && let Some(observer) = self.binding_unregister_observer(session_id, entry)
            {
                attempt.capture(observer);
            }
            return Err(error);
        }
        Ok(())
    }

    async fn lock_binding_registration_transaction(
        &self,
        session_id: &SessionId,
        attempt: &mut IdempotentBindingPreparationAttempt,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, RuntimeDriverError> {
        self.validate_binding_registration_transaction(session_id, attempt)
            .await?;

        let slot = self.session_registration_transaction_slot(session_id);
        let remaining = attempt.remaining();
        if !remaining.is_zero()
            && let Ok(guard) = crate::tokio::time::timeout(
                remaining,
                self.lock_session_registration_transaction(session_id),
            )
            .await
        {
            self.validate_binding_registration_transaction(session_id, attempt)
                .await?;
            return Ok(guard);
        }
        if let Ok(guard) = Arc::clone(&slot).try_lock_owned() {
            self.validate_binding_registration_transaction(session_id, attempt)
                .await?;
            return Ok(guard);
        }
        let sessions = self.sessions.read().await;
        if let Some(entry) = sessions.get(session_id)
            && let Some(error) = entry.registration_blocked_by_unregister(session_id)
        {
            if matches!(error, RuntimeDriverError::NotReady { .. })
                && let Some(observer) = self.binding_unregister_observer(session_id, entry)
            {
                attempt.capture(observer);
            }
            return Err(error);
        }
        Err(RuntimeDriverError::Internal(format!(
            "session registration transaction remained busy past binding preparation deadline for {session_id}"
        )))
    }

    /// Acquire the same session-scoped lease as `live/open`. A missing session
    /// is idempotent (`Ok(None)`). The unregister owner opens `Draining` under
    /// the matching mutation gate before proving physical channel absence, so
    /// close callbacks cannot deadlock on that gate and terminal cleanup
    /// cannot replace the entry between exact revalidation and close.
    ///
    /// Callers must acquire this before the ordinary mutation gate and retain
    /// it through the final unregister marker and entry removal.
    #[cfg(feature = "live")]
    pub(super) async fn acquire_unregister_live_lifecycle_lease(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<crate::member_live::MemberLiveLifecycleLease>, RuntimeDriverError> {
        if self.session_live_lifecycle_gate(session_id).await.is_none() {
            return Ok(None);
        }
        match self.acquire_live_open_lifecycle_lease(session_id).await {
            Ok(lease) => Ok(Some(lease)),
            Err(_) if self.session_live_lifecycle_gate(session_id).await.is_none() => Ok(None),
            Err(error) => Err(RuntimeDriverError::Internal(error.to_string())),
        }
    }

    /// Acquire the entry's ops-lifecycle authority, runtime epoch, and cursor
    /// state BEFORE the session authority is registered.
    ///
    /// The runtime epoch is a registration-time fact, so it must be known
    /// before registration builds the authority. On the persistent path this
    /// means registration touches the store (ops-lifecycle initialization)
    /// first; a competing cold registrar that wins that boundary therefore
    /// decides the epoch this entry carries, which is exactly the epoch the
    /// entry owns. `registration_store` is the handle the registration being
    /// built writes through ([`Self::open_registration_store`]).
    async fn ops_state_for_registration(
        &self,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
        registration_store: &RegistrationStore,
    ) -> Result<
        (
            Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
            meerkat_core::RuntimeEpochId,
            Arc<meerkat_core::EpochCursorState>,
        ),
        RuntimeDriverError,
    > {
        if registration_store.handle().is_some() {
            self.recover_or_create_ops_state(session_id, runtime_id, registration_store)
                .await
        } else {
            Ok(Self::fresh_ops_state())
        }
    }

    /// The registration's runtime authority, from the session's converged
    /// lifecycle row. `placement_witness` is a predecessor settlement's: the
    /// converged row also carries it until the settlement's sweep commit.
    /// `registration_store` is the handle the registration being built
    /// writes through.
    async fn runtime_authority_for_registration(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_id: &SessionId,
        runtime_epoch_id: &meerkat_core::RuntimeEpochId,
        placement_witness: Option<&crate::input_state::InteractionTerminalPlacement>,
        registration_store: &RegistrationStore,
    ) -> Result<super::driver::ReconciledRuntimeAuthority, RuntimeDriverError> {
        let mut reconciled = self
            .unheld_runtime_authority_for_registration(
                runtime_id,
                session_id,
                runtime_epoch_id,
                placement_witness,
                registration_store,
            )
            .await?;
        // A new entry's authority carries the staged run-start holds (#1500)
        // before any runtime loop exists for it.
        for reason in self.registration_run_start_holds(session_id) {
            dsl::MeerkatMachineMutator::apply(
                &mut reconciled.authority,
                dsl::MeerkatMachineInput::HoldRunStarts { reason },
            )
            .map_err(|error| {
                RuntimeDriverError::Internal(super::dsl_authority::map_error(
                    error,
                    "staged run-start hold at registration",
                ))
            })?;
        }
        Ok(reconciled)
    }

    async fn unheld_runtime_authority_for_registration(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_id: &SessionId,
        runtime_epoch_id: &meerkat_core::RuntimeEpochId,
        placement_witness: Option<&crate::input_state::InteractionTerminalPlacement>,
        registration_store: &RegistrationStore,
    ) -> Result<super::driver::ReconciledRuntimeAuthority, RuntimeDriverError> {
        let Some(store) = registration_store.handle() else {
            return Ok(super::driver::ReconciledRuntimeAuthority {
                authority: super::dsl_authority::new_registered_authority(
                    session_id,
                    runtime_epoch_id,
                )
                .map_err(|error| {
                    RuntimeDriverError::Internal(super::dsl_authority::map_error(
                        error,
                        "fresh session registration",
                    ))
                })?,
                unregister_progress: None,
            });
        };
        super::driver::reconcile_runtime_authority_for_cold_recovery_with_placement_witness(
            store.as_ref(),
            runtime_id,
            session_id,
            runtime_epoch_id,
            placement_witness,
        )
        .await
    }

    /// Observe the exact durable cold lifecycle row for one session.
    ///
    /// Successfully read bytes are classified totally as Missing, Decoded,
    /// Unsupported, or Malformed. Transport/capability failure remains a
    /// RuntimeStoreError. The returned wrapper binds the raw-content version
    /// to this exact session/runtime target.
    pub async fn observe_cold_runtime_lifecycle(
        &self,
        session_id: &SessionId,
    ) -> Result<RuntimeSessionLifecycleObservation, crate::store::RuntimeStoreError> {
        let store = self.store.as_ref().ok_or_else(|| {
            crate::store::RuntimeStoreError::Unsupported(
                "observe_cold_runtime_lifecycle requires a persistent RuntimeStore".to_string(),
            )
        })?;
        let runtime_id = Self::logical_runtime_id(session_id);
        let lifecycle = store.observe_machine_lifecycle(&runtime_id).await?;
        Ok(RuntimeSessionLifecycleObservation::new(
            session_id.clone(),
            runtime_id,
            lifecycle,
        ))
    }

    /// Register a fresh process-local runtime shell only while both the exact
    /// durable lifecycle observation and an external write fence are current.
    ///
    /// The external fence is generic and never participates in lifecycle-row
    /// content. The RuntimeStore retains it across the exact target CAS/commit;
    /// this method obtains a fresh guarded admission around the later live-map
    /// publication. A fence that answers Backoff there is tried again for a
    /// bounded time, with the session map released between attempts.
    /// Conflict never spins internally: callers re-observe and requeue one
    /// level-triggered pass.
    pub async fn register_session_if_runtime_lifecycle_current(
        &self,
        observed: RuntimeSessionLifecycleObservation,
        write_fence: Arc<dyn crate::store::RuntimeStoreWriteFence>,
    ) -> RuntimeSessionRegistrationOutcome {
        let RuntimeSessionLifecycleObservation {
            session_id,
            runtime_id,
            lifecycle: expected_lifecycle,
        } = observed;
        let expected_runtime_id = Self::logical_runtime_id(&session_id);
        if runtime_id != expected_runtime_id {
            return RuntimeSessionRegistrationOutcome::RepairBlocked {
                evidence_digest: expected_lifecycle.evidence_digest().map(ToOwned::to_owned),
                reason: format!(
                    "runtime observation target {runtime_id} does not belong to session {session_id}"
                ),
            };
        }

        let _registration_transaction_guard = self
            .lock_session_registration_transaction(&session_id)
            .await;
        let Some(store) = self.store.as_ref() else {
            return RuntimeSessionRegistrationOutcome::RepairBlocked {
                evidence_digest: expected_lifecycle.evidence_digest().map(ToOwned::to_owned),
                reason: "conditional runtime registration requires a persistent RuntimeStore"
                    .to_string(),
            };
        };

        if self.sessions.read().await.contains_key(&session_id) {
            return match store.observe_machine_lifecycle(&runtime_id).await {
                Ok(current) => RuntimeSessionRegistrationOutcome::Conflict {
                    current: RuntimeSessionLifecycleObservation::new(
                        session_id, runtime_id, current,
                    ),
                    reason: "a live runtime registration already occupies this session".to_string(),
                },
                Err(error) => RuntimeSessionRegistrationOutcome::Backoff {
                    reason: format!(
                        "failed to re-observe an already-live runtime registration: {error}"
                    ),
                },
            };
        }

        // #1813: no registration (and no durable write for one) without this
        // runtime owner's hosting claim.
        let hosting_claim = match self.grant_session_hosting(&session_id) {
            Ok(claim) => claim,
            Err(crate::session_hosting::HostingRefused::ServedElsewhere(_)) => {
                return RuntimeSessionRegistrationOutcome::ServedElsewhere { session_id };
            }
            Err(crate::session_hosting::HostingRefused::Unavailable(_)) => {
                return RuntimeSessionRegistrationOutcome::HostingUnavailable { session_id };
            }
        };

        match super::driver::runtime_authority_reconcile_decision_for_observation(
            &expected_lifecycle,
        ) {
            Ok(
                crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::Converged
                | crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::NormalizeOrReplace,
            ) => {}
            Ok(
                crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::RepairBlocked
                | crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::Quarantine,
            ) => {
                return RuntimeSessionRegistrationOutcome::RepairBlocked {
                    evidence_digest: expected_lifecycle.evidence_digest().map(ToOwned::to_owned),
                    reason: "generated runtime lifecycle classifier blocked automatic repair"
                        .to_string(),
                };
            }
            Ok(crate::meerkat_machine::dsl::RuntimeAuthorityReconcileDecision::Backoff) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: "generated runtime lifecycle classifier requested backoff".to_string(),
                };
            }
            Err(error) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: error.to_string(),
                };
            }
        }

        let live_bridge_recovery = match &expected_lifecycle {
            crate::store::MachineLifecycleObservation::Decoded { record, .. } => {
                record.live_bridge_recovery().clone()
            }
            _ => crate::live_execution::LiveBridgeRecoveryImage::default(),
        };
        let expected = expected_lifecycle.expected_version();
        let replacement = crate::store::MachineLifecycleCommit::new_with_binding_run_unregister_progress_and_live_bridge(
                RuntimeState::Idle,
                crate::store::MachineLifecycleBindingFacts::default(),
                crate::store::MachineLifecycleRunFacts::default(),
                crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                None,
                live_bridge_recovery,
            );
        let durable_outcome = match store
            .compare_and_swap_machine_lifecycle_with_fence(
                &runtime_id,
                expected,
                replacement,
                Arc::clone(&write_fence),
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(crate::store::RuntimeStoreError::MachineLifecycleRepairBlocked {
                evidence_digest,
                detail,
            }) => {
                return RuntimeSessionRegistrationOutcome::RepairBlocked {
                    evidence_digest,
                    reason: detail,
                };
            }
            Err(crate::store::RuntimeStoreError::Unsupported(reason)) => {
                return RuntimeSessionRegistrationOutcome::RepairBlocked {
                    evidence_digest: expected_lifecycle.evidence_digest().map(ToOwned::to_owned),
                    reason: format!(
                        "runtime store lacks conditional lifecycle registration capability: {reason}"
                    ),
                };
            }
            Err(error) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: error.to_string(),
                };
            }
        };

        enum DurableWrite {
            Applied,
            AlreadyExact,
        }
        let (durable_write, record, version) = match durable_outcome {
            crate::store::FencedMachineLifecycleCasOutcome::Applied { record, version } => {
                (DurableWrite::Applied, record, version)
            }
            crate::store::FencedMachineLifecycleCasOutcome::AlreadyExact { record, version } => {
                (DurableWrite::AlreadyExact, record, version)
            }
            crate::store::FencedMachineLifecycleCasOutcome::Conflict { current } => {
                return RuntimeSessionRegistrationOutcome::Conflict {
                    current: RuntimeSessionLifecycleObservation::new(
                        session_id, runtime_id, current,
                    ),
                    reason: "runtime lifecycle observation changed before conditional registration"
                        .to_string(),
                };
            }
            crate::store::FencedMachineLifecycleCasOutcome::FenceConflict { reason } => {
                return RuntimeSessionRegistrationOutcome::Conflict {
                    current: RuntimeSessionLifecycleObservation::new(
                        session_id,
                        runtime_id,
                        expected_lifecycle,
                    ),
                    reason,
                };
            }
            crate::store::FencedMachineLifecycleCasOutcome::FenceBackoff { reason } => {
                return RuntimeSessionRegistrationOutcome::Backoff { reason };
            }
        };

        let committed_lifecycle = RuntimeSessionLifecycleObservation::new(
            session_id.clone(),
            runtime_id.clone(),
            crate::store::MachineLifecycleObservation::Decoded {
                record: record.clone(),
                version,
            },
        );
        // The compare above is a compared write of the lifecycle row through
        // the machine's own handle. The registration is built from the store
        // from here on: the handle it writes through is asked for first.
        let registration_store = match self.open_registration_store(&session_id, &runtime_id).await
        {
            Ok(registration_store) => registration_store,
            Err(error) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: error.to_string(),
                };
            }
        };
        // The entry's runtime epoch is a registration fact, so it is acquired
        // before the authority that registers under it.
        let ops_state = match self
            .ops_state_for_registration(&session_id, &runtime_id, &registration_store)
            .await
        {
            Ok(ops_state) => ops_state,
            Err(error) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: error.to_string(),
                };
            }
        };
        let recovery = match super::driver::registered_runtime_authority_from_converged_record(
            &session_id,
            &ops_state.1,
            &record,
        ) {
            Ok(recovery) => recovery,
            Err(RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest,
                reason,
            }) => {
                return RuntimeSessionRegistrationOutcome::RepairBlocked {
                    evidence_digest,
                    reason,
                };
            }
            Err(RuntimeDriverError::RecoveryCorruption { reason }) => {
                return RuntimeSessionRegistrationOutcome::RepairBlocked {
                    evidence_digest: committed_lifecycle
                        .lifecycle()
                        .evidence_digest()
                        .map(ToOwned::to_owned),
                    reason,
                };
            }
            Err(error) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: error.to_string(),
                };
            }
        };
        let (session_entry, _) = match self
            .prepare_registered_session_entry(
                &session_id,
                &runtime_id,
                recovery,
                ops_state,
                None,
                Some(Arc::clone(&write_fence)),
                hosting_claim,
                registration_store,
            )
            .await
        {
            Ok(prepared) => prepared,
            Err(RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest,
                reason,
            }) => {
                return RuntimeSessionRegistrationOutcome::RepairBlocked {
                    evidence_digest,
                    reason,
                };
            }
            Err(RuntimeDriverError::RecoveryCorruption { reason }) => {
                return RuntimeSessionRegistrationOutcome::RepairBlocked {
                    evidence_digest: committed_lifecycle
                        .lifecycle()
                        .evidence_digest()
                        .map(ToOwned::to_owned),
                    reason,
                };
            }
            Err(RuntimeDriverError::StaleAuthority { reason }) => {
                return RuntimeSessionRegistrationOutcome::Conflict {
                    current: committed_lifecycle,
                    reason,
                };
            }
            Err(error) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: error.to_string(),
                };
            }
        };

        let registration = RuntimeSessionRegistrationWitness::new(
            Arc::downgrade(&self.shared),
            session_id.clone(),
            session_entry.epoch_id.clone(),
            session_entry.mutation_gate.downgrade(),
        );
        let owner_loss = match self.reserve_consent_owner_loss(&session_entry._hosting_claim) {
            Ok(owner_loss) => owner_loss,
            Err(error) => {
                return RuntimeSessionRegistrationOutcome::Backoff {
                    reason: error.to_string(),
                };
            }
        };
        // A fence that answers Backoff is tried again with the session map
        // released between attempts. The entry and its owner-loss
        // reservation stay here until an attempt publishes them, and a
        // registration dropped at an await has published nothing.
        let mut pending = Some((session_entry, owner_loss));
        let mut retry = crate::store::FenceBackoffRetry::for_fence(Some(write_fence.as_ref()));
        let publication = loop {
            let mut sessions = self.sessions.write().await;
            if sessions.contains_key(&session_id) {
                return RuntimeSessionRegistrationOutcome::Conflict {
                    current: committed_lifecycle,
                    reason: "a live runtime registration appeared before publication".to_string(),
                };
            }
            let attempt =
                crate::store::execute_runtime_store_write_fence(write_fence.as_ref(), || {
                    let (mut session_entry, owner_loss) = pending.take().ok_or_else(|| {
                        crate::store::RuntimeStoreError::Internal(
                            "a runtime registration was published twice".to_string(),
                        )
                    })?;
                    session_entry.complete_owner_loss(owner_loss);
                    if let Some(displaced) = sessions.insert(session_id.clone(), session_entry) {
                        displaced.agent_binding.retire();
                    }
                    Ok(())
                });
            match attempt {
                Ok(crate::store::RuntimeStoreWriteFenceOutcome::Backoff { reason }) => {
                    drop(sessions);
                    if !retry.pause().await {
                        break Ok(crate::store::RuntimeStoreWriteFenceOutcome::Backoff { reason });
                    }
                }
                attempt => break attempt,
            }
        };
        match publication {
            Ok(crate::store::RuntimeStoreWriteFenceOutcome::Applied) => match durable_write {
                DurableWrite::Applied => RuntimeSessionRegistrationOutcome::Applied {
                    registration,
                    lifecycle: committed_lifecycle,
                },
                DurableWrite::AlreadyExact => RuntimeSessionRegistrationOutcome::AlreadyExact {
                    registration,
                    lifecycle: committed_lifecycle,
                },
            },
            Ok(crate::store::RuntimeStoreWriteFenceOutcome::Conflict { reason }) => {
                RuntimeSessionRegistrationOutcome::Conflict {
                    current: committed_lifecycle,
                    reason,
                }
            }
            Ok(crate::store::RuntimeStoreWriteFenceOutcome::Backoff { reason }) => {
                RuntimeSessionRegistrationOutcome::Backoff { reason }
            }
            Err(error) => RuntimeSessionRegistrationOutcome::Backoff {
                reason: error.to_string(),
            },
        }
    }

    pub(super) async fn register_session_inner_for_actor_materialization(
        &self,
        session_id: SessionId,
        claim_state: Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        attempt: Option<&mut IdempotentBindingPreparationAttempt>,
    ) -> Result<(bool, crate::tokio::sync::OwnedMutexGuard<()>), RuntimeDriverError> {
        let (outcome, registration_guard) = self
            .register_session_settling_cold_recovered_drain_with_transaction(
                &session_id,
                Some(claim_state),
                attempt,
            )
            .await?;
        Ok((outcome.inserted(), registration_guard))
    }

    pub(super) async fn register_session_settling_cold_recovered_drain(
        &self,
        session_id: &SessionId,
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
    ) -> Result<RegisterSessionInnerOutcome, RuntimeDriverError> {
        let (outcome, _registration_guard) = self
            .register_session_settling_cold_recovered_drain_with_transaction(
                session_id,
                materialization_claim_state,
                None,
            )
            .await?;
        Ok(outcome)
    }

    async fn register_session_settling_cold_recovered_drain_with_transaction(
        &self,
        session_id: &SessionId,
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
        mut attempt: Option<&mut IdempotentBindingPreparationAttempt>,
    ) -> Result<
        (
            RegisterSessionInnerOutcome,
            crate::tokio::sync::OwnedMutexGuard<()>,
        ),
        RuntimeDriverError,
    > {
        // Settle a cold-recovered unregister drain before reporting the
        // registration. Collapsing the witness to a bool here (as this did
        // through 0.8.23) hid `InsertedColdRecoveredDraining` from actor
        // materialization, which then staged RegisterSession into a Draining
        // authority and got a bare guard rejection - the permanent
        // resume wedge.
        let mut registration_guard = match attempt.as_deref_mut() {
            Some(attempt) => {
                self.lock_binding_registration_transaction(session_id, attempt)
                    .await?
            }
            None => self.lock_session_registration_transaction(session_id).await,
        };
        let mut outcome = self
            .register_session_inner_under_registration_transaction(
                session_id.clone(),
                materialization_claim_state.clone(),
            )
            .await?;
        if outcome == RegisterSessionInnerOutcome::InsertedColdRecoveredDraining {
            let registration = self
                .current_session_registration_witness(session_id)
                .await
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            drop(registration_guard);
            let wait = attempt
                .as_ref()
                .map_or(UnregisterTeardownWait::UntilTerminal, |attempt| {
                    UnregisterTeardownWait::CallerGrace(attempt.deadline())
                });
            self.join_or_start_unregister_teardown_with_admission(
                session_id,
                Some(registration.epoch_id()),
                UnregisterTeardownCaller::ObservedRegistration(&registration),
                UnregisterTeardownAdmission::AnyCurrentRegistration,
                None,
                wait,
            )
            .await?
            .require_completed()?;
            registration_guard = match attempt {
                Some(attempt) => {
                    self.lock_binding_registration_transaction(session_id, attempt)
                        .await?
                }
                None => self.lock_session_registration_transaction(session_id).await,
            };
            outcome = self
                .register_session_inner_under_registration_transaction(
                    session_id.clone(),
                    materialization_claim_state,
                )
                .await?;
            if outcome == RegisterSessionInnerOutcome::InsertedColdRecoveredDraining {
                return Err(RuntimeDriverError::Internal(format!(
                    "session {session_id} re-entered a cold-recovered unregister drain window \
                     immediately after its teardown was concluded"
                )));
            }
        }
        Ok((outcome, registration_guard))
    }

    /// Register while the caller owns this session's stable absent-entry
    /// transaction. Archive uses this form so its durable absence decision,
    /// optional cold recovery, and exact entry capture are one transaction;
    /// ordinary registration enters through the guarded wrapper above.
    pub(super) async fn register_session_inner_under_registration_transaction(
        &self,
        session_id: SessionId,
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
    ) -> Result<RegisterSessionInnerOutcome, RuntimeDriverError> {
        let storeless = self.store.is_none();
        tracing::debug!(%session_id, storeless, "MeerkatMachine::register_session_inner start");
        #[cfg(target_arch = "wasm32")]
        if storeless {
            {
                tracing::debug!(%session_id, "MeerkatMachine::register_session_inner attempting storeless existing check lock");
                let mut sessions = self.sessions.try_write().map_err(|_| {
                    tracing::warn!(
                        %session_id,
                        "storeless session map busy while checking existing registration"
                    );
                    RuntimeDriverError::Internal(format!(
                        "storeless session map busy while registering {session_id}"
                    ))
                })?;
                tracing::debug!(%session_id, "MeerkatMachine::register_session_inner locked storeless existing check");
                if let Some(existing) = sessions.get_mut(&session_id) {
                    tracing::debug!(
                        %session_id,
                        "MeerkatMachine::register_session_inner found existing session"
                    );
                    if let Some(error) = existing.registration_blocked_by_unregister(&session_id) {
                        return Err(error);
                    }
                    // Reusing the registration as it is hands it to this caller.
                    existing.stamp_adoption(self.next_registration_use());
                    if existing.clear_dead_attachment() {
                        existing.stage_generated_executor_exit_observation().map_err(|reason| {
                            RuntimeDriverError::Internal(format!(
                                "generated MeerkatMachine rejected executor-exit observation: {reason}"
                            ))
                        })?;
                    }
                    return Ok(RegisterSessionInnerOutcome::Existing);
                }
            }
            return self
                .register_storeless_session_inner_sync_build_step(
                    session_id,
                    materialization_claim_state,
                )
                .map(RegisterSessionInnerOutcome::from_storeless_inserted);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if storeless {
            return Box::pin(
                self.register_storeless_session_inner(session_id, materialization_claim_state),
            )
            .await
            .map(RegisterSessionInnerOutcome::from_storeless_inserted);
        }
        Box::pin(self.register_session_inner_impl(session_id, materialization_claim_state)).await
    }

    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    pub(super) fn register_storeless_session_inner_sync_build_step(
        &self,
        session_id: SessionId,
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
    ) -> Result<bool, RuntimeDriverError> {
        let (runtime_id, session_entry) =
            self.make_storeless_session_entry_sync(&session_id, materialization_claim_state)?;
        self.insert_storeless_session_sync(session_id, runtime_id, session_entry)
    }

    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    fn make_storeless_session_entry_sync(
        &self,
        session_id: &SessionId,
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
    ) -> Result<(LogicalRuntimeId, RuntimeSessionEntry), RuntimeDriverError> {
        let runtime_id = Self::logical_runtime_id(session_id);
        // A registration with no store handle: refused on a machine that has
        // a store.
        let registration_store = RegistrationStore::storeless(self.store.as_ref(), session_id)?;
        // Mint the entry's ops state (and with it the runtime epoch) before the
        // authority: registration owns the epoch.
        let (ops_lifecycle, epoch_id, cursor_state) = Self::fresh_ops_state();
        let recovered_authority = fresh_registered_runtime_authority(
            session_id,
            &epoch_id,
            "fresh storeless session registration",
        )?;
        let initial_runtime_state =
            super::dsl_authority::runtime_phase_from_authority(&recovered_authority);
        let dsl_authority = Arc::new(std::sync::Mutex::new(recovered_authority));
        // The entry's quiescence counter is created with its authority and
        // handed to everything that authority is handed to.
        let quiescence = crate::session_quiescence::SessionQuiescenceCounter::new();
        ops_lifecycle.bind_session_quiescence_counter(quiescence.clone());
        let entry = self.make_driver(
            runtime_id.clone(),
            Arc::clone(&dsl_authority),
            quiescence.clone(),
            initial_runtime_state,
            None,
            &registration_store,
        )?;
        let control_projection = entry.control_projection_handle();
        let run_start_window = entry.run_start_window_handle();
        let handle_teardown_gate = crate::handles::HandleTeardownGate::open();
        let tool_visibility_owner = Arc::new(MachineToolVisibilityOwner::new());
        tool_visibility_owner.bind_dsl_authority(Arc::clone(&dsl_authority));
        let session_entry = RuntimeSessionEntry {
            registration_use: std::sync::atomic::AtomicU64::new(self.next_registration_use()),
            agent_binding: super::agent_mandate::SessionAgentBinding::default(),
            tool_surface_gate: meerkat_core::ToolSurfaceGateSlot::default(),
            resumed_run_admission: Default::default(),
            mcp_observation: meerkat_core::McpObservationSlot::default(),
            legacy_host_trust_noted: std::sync::atomic::AtomicBool::new(false),
            runtime_id: runtime_id.clone(),
            _hosting_claim: self.grant_registration_hosting(session_id)?,
            // A storeless machine is the only possible host: its claim is
            // unclaimed and proves no owner loss.
            owner_loss_proof: None,
            mechanical_registration: None,
            mutation_gate: SessionMutationGate::new(None),
            durability_health: None,
            #[cfg(feature = "live")]
            live_lifecycle_gate: Arc::new(Mutex::new(())),
            supervisor_rotation_task: Arc::new(SupervisorRotationTaskSlot::new()),
            control_projection,
            run_start_window,
            driver: Arc::new(Mutex::new(entry)),
            ops_lifecycle,
            registration_store,
            ops_lifecycle_persistence_worker: None,
            epoch_id,
            handle_teardown_gate,
            materialization_claim_state: materialization_claim_state.unwrap_or_else(|| {
                Arc::new(std::sync::Mutex::new(
                    crate::RuntimeActorMaterializationClaimState::new(false),
                ))
            }),
            cursor_state,
            post_commit_hooks: Arc::new(meerkat_core::PostCommitHookDispatcher::new(
                session_id.clone(),
            )),
            completions: Arc::new(Mutex::new(
                self.scoped_completion_registry(session_id, Arc::clone(&dsl_authority)),
            )),
            tool_visibility_owner,
            canonical_runtime_bindings: None,
            attachment_slot: RuntimeLoopAttachmentSlot::Empty,
            runtime_loop_teardown: None,
            unregister_coordinator: None,
            runtime_stop_cleanup_coordinator: None,
            reload_required_discard_coordinator: None,
            pending_revival_lifecycle_persist: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            interrupted_tool_notices: Arc::default(),
            pending_unregister_finalization: None,
            unregister_teardown_observations: Arc::new(
                UnregisterTeardownMechanicalObservations::new(),
            ),
            publication_handle: None,
            post_stop_cleanup_handle: None,
            post_stop_cleanup_attachment_id: None,
            post_stop_cleanup_complete: false,
            post_stop_cleanup_gate: Arc::new(Mutex::new(())),
            provisional_interrupt_handle: None,
            pending_user_interrupt_dispatch: None,
            provisional_materialization_claim_id: None,
            dsl_authority,
            drain_in_flight: crate::session_quiescence::SessionDrainInFlightMarker::new(
                quiescence.clone(),
            ),
            live_opens_admitted: crate::session_quiescence::SessionLiveOpensAdmitted::new(),
            quiescence,
            dsl_commits: Arc::new(crate::tokio::sync::watch::Sender::new(0)),
            drain_slot: CommsDrainSlot::new(),
            composition_signal_dispatcher: None,
            composition_materialization_claim_id: None,
        };
        Ok((runtime_id, session_entry))
    }

    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    fn insert_storeless_session_sync(
        &self,
        session_id: SessionId,
        runtime_id: LogicalRuntimeId,
        session_entry: RuntimeSessionEntry,
    ) -> Result<bool, RuntimeDriverError> {
        let mut sessions = self.sessions.try_write().map_err(|_| {
            tracing::warn!(
                %session_id,
                "storeless session map busy while inserting registration"
            );
            RuntimeDriverError::Internal(format!(
                "storeless session map busy while inserting {session_id}"
            ))
        })?;
        tracing::debug!(%session_id, "MeerkatMachine::register_storeless_session_inner_sync locked insert");
        if let Some(existing) = sessions.get_mut(&session_id) {
            if let Some(error) = existing.registration_blocked_by_unregister(&session_id) {
                return Err(error);
            }
            // Reusing the registration as it is hands it to this caller.
            existing.stamp_adoption(self.next_registration_use());
            if existing.clear_dead_attachment() {
                existing
                    .stage_generated_executor_exit_observation()
                    .map_err(|reason| {
                        RuntimeDriverError::Internal(format!(
                            "generated MeerkatMachine rejected executor-exit observation: {reason}"
                        ))
                    })?;
            }
            Ok(false)
        } else {
            if let Some(displaced) = sessions.insert(session_id, session_entry) {
                displaced.agent_binding.retire();
            }
            tracing::debug!(
                %runtime_id,
                "MeerkatMachine::register_session_inner inserted storeless session"
            );
            Ok(true)
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn register_storeless_session_inner(
        &self,
        session_id: SessionId,
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
    ) -> Result<bool, RuntimeDriverError> {
        {
            let mut sessions = self.sessions.write().await;
            if let Some(existing) = sessions.get_mut(&session_id) {
                tracing::debug!(
                    %session_id,
                    "MeerkatMachine::register_session_inner found existing session"
                );
                if let Some(error) = existing.registration_blocked_by_unregister(&session_id) {
                    return Err(error);
                }
                // Reusing the registration as it is hands it to this caller.
                existing.stamp_adoption(self.next_registration_use());
                if existing.clear_dead_attachment() {
                    existing.stage_generated_executor_exit_observation().map_err(|reason| {
                        RuntimeDriverError::Internal(format!(
                            "generated MeerkatMachine rejected executor-exit observation: {reason}"
                        ))
                    })?;
                }
                return Ok(false);
            }
        }

        let runtime_id = Self::logical_runtime_id(&session_id);
        // A registration with no store handle: refused on a machine that has
        // a store.
        let registration_store = RegistrationStore::storeless(self.store.as_ref(), &session_id)?;
        // Mint the entry's ops state (and with it the runtime epoch) before the
        // authority: registration owns the epoch.
        let (ops_lifecycle, epoch_id, cursor_state) = Self::fresh_ops_state();
        let recovered_authority = fresh_registered_runtime_authority(
            &session_id,
            &epoch_id,
            "fresh storeless session registration",
        )?;
        let initial_runtime_state =
            super::dsl_authority::runtime_phase_from_authority(&recovered_authority);
        let dsl_authority = Arc::new(std::sync::Mutex::new(recovered_authority));
        // The entry's quiescence counter is created with its authority and
        // handed to everything that authority is handed to.
        let quiescence = crate::session_quiescence::SessionQuiescenceCounter::new();
        ops_lifecycle.bind_session_quiescence_counter(quiescence.clone());
        let mut entry = self.make_driver(
            runtime_id.clone(),
            Arc::clone(&dsl_authority),
            quiescence.clone(),
            initial_runtime_state,
            None,
            &registration_store,
        )?;
        tracing::debug!(
            %session_id,
            %runtime_id,
            "MeerkatMachine::register_session_inner recovering storeless driver"
        );
        if let Err(err) = entry.as_driver_mut().recover().await {
            tracing::error!(%session_id, error = %err, "failed to recover runtime driver during registration");
            return Err(err);
        }
        let control_projection = entry.control_projection_handle();
        let run_start_window = entry.run_start_window_handle();

        let handle_teardown_gate = crate::handles::HandleTeardownGate::open();
        let tool_visibility_owner = Arc::new(MachineToolVisibilityOwner::new());
        tool_visibility_owner.bind_dsl_authority(Arc::clone(&dsl_authority));
        let session_entry = RuntimeSessionEntry {
            registration_use: std::sync::atomic::AtomicU64::new(self.next_registration_use()),
            agent_binding: super::agent_mandate::SessionAgentBinding::default(),
            tool_surface_gate: meerkat_core::ToolSurfaceGateSlot::default(),
            resumed_run_admission: Default::default(),
            mcp_observation: meerkat_core::McpObservationSlot::default(),
            legacy_host_trust_noted: std::sync::atomic::AtomicBool::new(false),
            runtime_id: runtime_id.clone(),
            _hosting_claim: self.grant_registration_hosting(&session_id)?,
            // A storeless machine is the only possible host: its claim is
            // unclaimed and proves no owner loss.
            owner_loss_proof: None,
            mechanical_registration: None,
            mutation_gate: SessionMutationGate::new(None),
            durability_health: None,
            #[cfg(feature = "live")]
            live_lifecycle_gate: Arc::new(Mutex::new(())),
            supervisor_rotation_task: Arc::new(SupervisorRotationTaskSlot::new()),
            control_projection,
            run_start_window,
            driver: Arc::new(Mutex::new(entry)),
            ops_lifecycle,
            registration_store,
            ops_lifecycle_persistence_worker: None,
            epoch_id,
            handle_teardown_gate,
            materialization_claim_state: materialization_claim_state.unwrap_or_else(|| {
                Arc::new(std::sync::Mutex::new(
                    crate::RuntimeActorMaterializationClaimState::new(false),
                ))
            }),
            cursor_state,
            post_commit_hooks: Arc::new(meerkat_core::PostCommitHookDispatcher::new(
                session_id.clone(),
            )),
            completions: Arc::new(Mutex::new(
                self.scoped_completion_registry(&session_id, Arc::clone(&dsl_authority)),
            )),
            tool_visibility_owner,
            canonical_runtime_bindings: None,
            attachment_slot: RuntimeLoopAttachmentSlot::Empty,
            runtime_loop_teardown: None,
            unregister_coordinator: None,
            runtime_stop_cleanup_coordinator: None,
            reload_required_discard_coordinator: None,
            pending_revival_lifecycle_persist: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            interrupted_tool_notices: Arc::default(),
            pending_unregister_finalization: None,
            unregister_teardown_observations: Arc::new(
                UnregisterTeardownMechanicalObservations::new(),
            ),
            publication_handle: None,
            post_stop_cleanup_handle: None,
            post_stop_cleanup_attachment_id: None,
            post_stop_cleanup_complete: false,
            post_stop_cleanup_gate: Arc::new(Mutex::new(())),
            provisional_interrupt_handle: None,
            pending_user_interrupt_dispatch: None,
            provisional_materialization_claim_id: None,
            dsl_authority,
            drain_in_flight: crate::session_quiescence::SessionDrainInFlightMarker::new(
                quiescence.clone(),
            ),
            live_opens_admitted: crate::session_quiescence::SessionLiveOpensAdmitted::new(),
            quiescence,
            dsl_commits: Arc::new(crate::tokio::sync::watch::Sender::new(0)),
            drain_slot: CommsDrainSlot::new(),
            composition_signal_dispatcher: None,
            composition_materialization_claim_id: None,
        };
        {
            let mut sessions = self.sessions.write().await;
            // Defensive: the caller holds this session's registration
            // transaction, and every publication from an absent entry holds it
            // too, so no registration can appear between the existence check
            // above and this insert.
            if let Some(existing) = sessions.get_mut(&session_id) {
                if let Some(error) = existing.registration_blocked_by_unregister(&session_id) {
                    return Err(error);
                }
                // Reusing the registration as it is hands it to this caller.
                existing.stamp_adoption(self.next_registration_use());
                if existing.clear_dead_attachment() {
                    existing
                        .stage_generated_executor_exit_observation()
                        .map_err(|reason| {
                            RuntimeDriverError::Internal(format!(
                                "generated MeerkatMachine rejected executor-exit observation: {reason}"
                            ))
                        })?;
                }
                Ok(false)
            } else {
                if let Some(displaced) = sessions.insert(session_id, session_entry) {
                    displaced.agent_binding.retire();
                }
                tracing::debug!(
                    %runtime_id,
                    "MeerkatMachine::register_session_inner inserted storeless session"
                );
                Ok(true)
            }
        }
    }

    /// This runtime owner's authority to grant session hosting claims
    /// (#1813): its owner identity and its store's hosting capability. A
    /// machine without a durable store is the only possible host of its
    /// sessions.
    pub fn hosting_authority(&self) -> crate::session_hosting::SessionHostingAuthority {
        let capability = match self.store.as_ref() {
            Some(store) => store.hosting_capability(),
            None => crate::session_hosting::HostingCapability::ProcessLocal,
        };
        crate::session_hosting::SessionHostingAuthority::new(capability, self.hosting_owner.clone())
    }

    /// Take this runtime owner's hosting claim for `session_id` (#1813),
    /// shared with every claim of this machine's lineage, or refuse at once
    /// when another runtime owner (another process, or another machine of
    /// this process) hosts the session, or when the store's cross-process
    /// claim cannot be taken. Never waits.
    pub fn grant_session_hosting(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::session_hosting::HostingClaim, crate::session_hosting::HostingRefused>
    {
        self.hosting_authority().grant(session_id)
    }

    /// Where `session_id` is served for this runtime owner (#1813), read from
    /// this process's claim registry only (it never touches the session's
    /// lock): held by this machine's lineage, held by another machine of this
    /// process, or not held in this process. A machine without a
    /// cross-process store answers held here: there is no other host.
    pub fn session_serving(
        &self,
        session_id: &SessionId,
    ) -> crate::session_hosting::SessionServing {
        self.hosting_authority().serving(session_id)
    }

    /// Consent owner loss: reserve the attached claim lineage's owner-loss
    /// settlement and have the installed issuing consent owner settle it,
    /// under that live reservation, before this registration publishes.
    /// Called under the session's registration transaction and outside the
    /// session table lock. The caller completes the reservation only at its
    /// winning publication; dropping it returns the proof to the lineage. A
    /// settlement in progress for another attachment of the lineage, or one
    /// that fails or stays incomplete, refuses the registration retryably:
    /// nothing is admitted first. Without an installed consent owner nothing
    /// is settled, so nothing is reserved or completed: the lineage keeps
    /// owing its settlement.
    fn reserve_consent_owner_loss(
        &self,
        claim: &meerkat_core::session_hosting::HostingClaim,
    ) -> Result<Option<meerkat_core::session_hosting::OwnerLossReservation>, RuntimeDriverError>
    {
        use meerkat_core::session_hosting::OwnerLossAttachment;
        let Some(settlement) = self.consent_owner_loss_settlement.get() else {
            return Ok(None);
        };
        let reservation = match claim.reserve_owner_loss() {
            OwnerLossAttachment::Settled => return Ok(None),
            OwnerLossAttachment::InProgress => {
                return Err(RuntimeDriverError::ConsentOwnerLossUnsettled {
                    session_id: claim.session_id().clone(),
                });
            }
            OwnerLossAttachment::Reserved(reservation) => reservation,
        };
        if let Err(error) = settlement.settle(&reservation) {
            tracing::warn!(
                session_id = %claim.session_id(),
                %error,
                "consent owner-loss settlement is incomplete; the registration is refused until it settles"
            );
            return Err(RuntimeDriverError::ConsentOwnerLossUnsettled {
                session_id: claim.session_id().clone(),
            });
        }
        Ok(Some(reservation))
    }

    /// Consent owner loss: finish, or refuse, the settlement that
    /// `session_id`'s registered claim lineage still owes, before the caller
    /// accepts the registration as reusable (its attachment, or a new
    /// executor claim on it). Takes the session's registration transaction
    /// itself; never call it while holding that transaction. Without a
    /// registration here, or when the lineage owes nothing or no issuing
    /// consent owner is installed, there is nothing to finish. A settlement
    /// in progress for another attachment of the lineage, or one that fails
    /// or stays incomplete, is not success: the reuse is refused retryably.
    pub async fn require_consent_owner_loss_settlement(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let _registration_transaction =
            self.lock_session_registration_transaction(session_id).await;
        self.finish_consent_owner_loss_under_transaction(session_id)
            .await
    }

    /// [`Self::require_consent_owner_loss_settlement`] under the session's
    /// registration transaction, already held, and outside the session table
    /// lock. The installed issuing consent owner settles under the lineage's
    /// live reservation, and the registered entry records the completion.
    async fn finish_consent_owner_loss_under_transaction(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        let Some((claim, gate)) = self
            .sessions
            .read()
            .await
            .get(session_id)
            .map(|entry| (entry._hosting_claim.clone(), entry.mutation_gate.clone()))
        else {
            return Ok(());
        };
        let Some(reservation) = self.reserve_consent_owner_loss(&claim)? else {
            return Ok(());
        };
        let mut sessions = self.sessions.write().await;
        match sessions.get_mut(session_id) {
            Some(entry) if entry.mutation_gate.same_gate(&gate) => {
                entry.complete_owner_loss(Some(reservation));
                Ok(())
            }
            // The registration changed meanwhile: the reservation returns to
            // its lineage, and the reuse is not accepted.
            _ => Err(RuntimeDriverError::ConsentOwnerLossUnsettled {
                session_id: session_id.clone(),
            }),
        }
    }

    /// Take this owner's hosting claim for a registration (#1813), before any
    /// durable recovery for it runs, to hand to the registration entry by
    /// move. A session another runtime owner hosts, or whose claim is
    /// unavailable, is refused typed, so this machine never registers (or
    /// recovers) it.
    fn grant_registration_hosting(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_core::session_hosting::HostingClaim, RuntimeDriverError> {
        self.grant_session_hosting(session_id)
            .map_err(|refused| match refused {
                crate::session_hosting::HostingRefused::ServedElsewhere(refused) => {
                    RuntimeDriverError::ServedElsewhere {
                        session_id: refused.session_id,
                    }
                }
                crate::session_hosting::HostingRefused::Unavailable(unavailable) => {
                    RuntimeDriverError::HostingUnavailable {
                        session_id: unavailable.session_id,
                    }
                }
            })
    }

    /// Build the entry around an authority that is ALREADY registered under
    /// `ops_state`'s runtime epoch (see [`Self::ops_state_for_registration`]):
    /// the epoch cannot be minted here, because registration already needed it.
    /// `registration_store` is the handle this registration writes through
    /// ([`Self::open_registration_store`]): its driver is built on it and the
    /// entry keeps it.
    #[allow(clippy::too_many_arguments)]
    async fn prepare_registered_session_entry(
        &self,
        session_id: &SessionId,
        runtime_id: &LogicalRuntimeId,
        mut recovery: super::driver::ReconciledRuntimeAuthority,
        ops_state: (
            Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
            meerkat_core::RuntimeEpochId,
            Arc<meerkat_core::EpochCursorState>,
        ),
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
        write_fence: Option<Arc<dyn crate::store::RuntimeStoreWriteFence>>,
        hosting_claim: meerkat_core::session_hosting::HostingClaim,
        registration_store: RegistrationStore,
    ) -> Result<(RuntimeSessionEntry, bool), RuntimeDriverError> {
        let recovered_unregister_progress = recovery.unregister_progress.take();
        let recovered_teardown_observations = Arc::new(
            UnregisterTeardownMechanicalObservations::from_durable_process_recovery(
                recovered_unregister_progress.as_ref(),
            ),
        );
        let recovered_unregister_retry = recovered_unregister_progress.is_some();
        // Recover durable input work against the fresh Idle runtime shell
        // first. `machine_recover_persistent_inputs` then replays the durable
        // unregister prefix exactly once, after ordinary input recovery can no
        // longer rebuild the runtime phase beneath it. Replaying here as well
        // would apply BeginUnregisterSession twice and reject the second pass
        // on the already-Draining authority.
        let initial_runtime_state =
            super::dsl_authority::runtime_phase_from_authority(&recovery.authority);
        let dsl_authority = Arc::new(std::sync::Mutex::new(recovery.authority));
        // The entry's quiescence counter is created with its authority and
        // handed to everything that authority is handed to.
        let quiescence = crate::session_quiescence::SessionQuiescenceCounter::new();
        ops_state
            .0
            .bind_session_quiescence_counter(quiescence.clone());
        tracing::debug!(
            %session_id,
            %runtime_id,
            ?initial_runtime_state,
            "MeerkatMachine::register_session_inner recovered authority"
        );
        let (durability_health, rehydration_authority) = if self.store.is_some() {
            let (health, rehydration) = super::durability_health::begin_registration_cold_install();
            (Some(health), Some(rehydration))
        } else {
            (None, None)
        };
        let mut entry = self.make_driver(
            runtime_id.clone(),
            Arc::clone(&dsl_authority),
            quiescence.clone(),
            initial_runtime_state,
            durability_health.clone(),
            &registration_store,
        )?;
        entry.set_consent_hosting(hosting_claim.clone());
        tracing::debug!(
            %session_id,
            %runtime_id,
            "MeerkatMachine::register_session_inner recovering driver"
        );
        // A run the durable session left open keeps its inputs bound: the
        // persistent recovery marks it resumable on this registration's live
        // authority before it normalizes them.
        let resumable_run = match &entry {
            super::driver::DriverEntry::Persistent(_) => {
                self.observe_resumable_run_for_registration(session_id)
                    .await?
            }
            super::driver::DriverEntry::Ephemeral(_) => None,
        };
        let recover_result = match &mut entry {
            super::driver::DriverEntry::Ephemeral(driver) => {
                crate::traits::RuntimeDriver::recover(driver).await
            }
            super::driver::DriverEntry::Persistent(driver) => {
                if let Some(write_fence) = write_fence {
                    driver.set_input_state_write_fence(Arc::clone(&write_fence));
                    driver
                        .recover_inputs_after_runtime_authority_with_fence(
                            recovered_unregister_progress.as_ref(),
                            write_fence,
                            resumable_run.as_ref(),
                        )
                        .await
                } else {
                    driver
                        .recover_inputs_after_runtime_authority(
                            recovered_unregister_progress.as_ref(),
                            resumable_run.as_ref(),
                        )
                        .await
                }
            }
        };
        if let Err(err) = recover_result {
            tracing::error!(%session_id, error = %err, "failed to recover runtime driver during registration");
            return Err(err);
        }
        tracing::debug!(
            %session_id,
            %runtime_id,
            "MeerkatMachine::register_session_inner recovered driver"
        );
        let cold_recovered_generated_draining = recovered_unregister_retry
            && dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase
                == crate::meerkat_machine::dsl::RegistrationPhase::Draining;
        let control_projection = entry.control_projection_handle();
        let run_start_window = entry.run_start_window_handle();

        let (ops_lifecycle, epoch_id, cursor_state) = ops_state;
        tracing::debug!(
            %session_id,
            %runtime_id,
            %epoch_id,
            "MeerkatMachine::register_session_inner adopted pre-registration ops state"
        );

        let tool_visibility_owner = Arc::new(MachineToolVisibilityOwner::new());
        tool_visibility_owner.bind_dsl_authority(Arc::clone(&dsl_authority));
        tool_visibility_owner.bind_durability_health(durability_health.clone());
        let handle_teardown_gate = crate::handles::HandleTeardownGate::open();
        let session_entry = RuntimeSessionEntry {
            registration_use: std::sync::atomic::AtomicU64::new(self.next_registration_use()),
            agent_binding: super::agent_mandate::SessionAgentBinding::default(),
            tool_surface_gate: meerkat_core::ToolSurfaceGateSlot::default(),
            resumed_run_admission: Default::default(),
            mcp_observation: meerkat_core::McpObservationSlot::default(),
            legacy_host_trust_noted: std::sync::atomic::AtomicBool::new(false),
            runtime_id: runtime_id.clone(),
            _hosting_claim: hosting_claim,
            // Taken only by the winning publication, after every fallible
            // step of the preparation.
            owner_loss_proof: None,
            mechanical_registration: None,
            mutation_gate: SessionMutationGate::new(durability_health.clone()),
            durability_health: durability_health.clone(),
            #[cfg(feature = "live")]
            live_lifecycle_gate: Arc::new(Mutex::new(())),
            supervisor_rotation_task: Arc::new(SupervisorRotationTaskSlot::new()),
            control_projection,
            run_start_window,
            driver: Arc::new(Mutex::new(entry)),
            ops_lifecycle,
            registration_store,
            ops_lifecycle_persistence_worker: None,
            epoch_id,
            handle_teardown_gate,
            // A cold-recovered Draining entry exists only to conclude the
            // unregister an exit cut, and that teardown fences the
            // materialization claim the entry carries. The caller's claim
            // belongs to the fresh registration that follows the teardown,
            // so this entry carries a private one.
            materialization_claim_state: match materialization_claim_state {
                Some(claim_state) if !cold_recovered_generated_draining => claim_state,
                _ => Arc::new(std::sync::Mutex::new(
                    crate::RuntimeActorMaterializationClaimState::new(false),
                )),
            },
            cursor_state,
            post_commit_hooks: Arc::new(meerkat_core::PostCommitHookDispatcher::new(
                session_id.clone(),
            )),
            completions: Arc::new(Mutex::new(
                self.scoped_completion_registry(session_id, Arc::clone(&dsl_authority)),
            )),
            tool_visibility_owner,
            canonical_runtime_bindings: None,
            attachment_slot: RuntimeLoopAttachmentSlot::Empty,
            runtime_loop_teardown: None,
            unregister_coordinator: None,
            runtime_stop_cleanup_coordinator: None,
            reload_required_discard_coordinator: None,
            pending_revival_lifecycle_persist: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            interrupted_tool_notices: Arc::default(),
            pending_unregister_finalization: None,
            unregister_teardown_observations: recovered_teardown_observations,
            publication_handle: None,
            post_stop_cleanup_handle: None,
            post_stop_cleanup_attachment_id: None,
            post_stop_cleanup_complete: false,
            post_stop_cleanup_gate: Arc::new(Mutex::new(())),
            provisional_interrupt_handle: None,
            pending_user_interrupt_dispatch: None,
            provisional_materialization_claim_id: None,
            dsl_authority,
            drain_in_flight: crate::session_quiescence::SessionDrainInFlightMarker::new(
                quiescence.clone(),
            ),
            live_opens_admitted: crate::session_quiescence::SessionLiveOpensAdmitted::new(),
            quiescence,
            dsl_commits: Arc::new(crate::tokio::sync::watch::Sender::new(0)),
            drain_slot: CommsDrainSlot::new(),
            composition_signal_dispatcher: None,
            composition_materialization_claim_id: None,
        };
        if let Some(rehydration_authority) = rehydration_authority {
            rehydration_authority.mark_ready().map_err(|required| {
                RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: required.to_string(),
                }
            })?;
        }
        Ok((session_entry, cold_recovered_generated_draining))
    }

    /// Recover one persistent session entry without holding the stable
    /// registration transaction. The caller must publish the returned
    /// candidate only through
    /// `commit_prepared_archive_session_registration_under_transaction`.
    pub(super) async fn prepare_archive_session_registration(
        &self,
        session_id: SessionId,
        durable_lifecycle_was_quiescent: bool,
        operation_preservation: Option<ReloadOperationPreservation>,
    ) -> Result<super::PreparedArchiveSessionRegistration, RuntimeDriverError> {
        let mut prepared = self
            .prepare_mechanical_session_registration(session_id, operation_preservation, None)
            .await?;
        prepared.entry.mechanical_registration = Some(super::MechanicalRegistration::Archive {
            from_quiescent: durable_lifecycle_was_quiescent,
        });
        Ok(prepared)
    }

    /// Recover one persistent session entry without serving it, as archive
    /// preparation does, for a predecessor settlement. The caller publishes
    /// it only through
    /// [`Self::commit_prepared_predecessor_settlement_registration_under_transaction`],
    /// which marks it unless it came back as a cold-recovered unregister
    /// drain. With `placement_witness`, the converged lifecycle row carries
    /// it until the settlement's sweep commit.
    pub(super) async fn prepare_predecessor_settlement_registration(
        &self,
        session_id: SessionId,
        placement_witness: Option<&crate::input_state::InteractionTerminalPlacement>,
    ) -> Result<super::PreparedArchiveSessionRegistration, RuntimeDriverError> {
        self.prepare_mechanical_session_registration(session_id, None, placement_witness)
            .await
    }

    /// The preparation archive and predecessor settlement share: recover one
    /// persistent session entry mechanically (its claim granted, its ops
    /// state and runtime authority reconciled, its durable input work
    /// recovered), without serving it and without its purpose, which the
    /// caller sets.
    async fn prepare_mechanical_session_registration(
        &self,
        session_id: SessionId,
        operation_preservation: Option<ReloadOperationPreservation>,
        placement_witness: Option<&crate::input_state::InteractionTerminalPlacement>,
    ) -> Result<super::PreparedArchiveSessionRegistration, RuntimeDriverError> {
        let hosting_claim = self.grant_registration_hosting(&session_id)?;
        let runtime_id = Self::logical_runtime_id(&session_id);
        // The registration is built from the store: the handle it writes
        // through is asked for first.
        let registration_store = self
            .open_registration_store(&session_id, &runtime_id)
            .await?;
        let ops_state = self
            .ops_state_for_registration(&session_id, &runtime_id, &registration_store)
            .await?;
        let recovery = self
            .runtime_authority_for_registration(
                &runtime_id,
                &session_id,
                &ops_state.1,
                placement_witness,
                &registration_store,
            )
            .await?;
        let (mut entry, cold_recovered_generated_draining) = self
            .prepare_registered_session_entry(
                &session_id,
                &runtime_id,
                recovery,
                ops_state,
                None,
                None,
                hosting_claim,
                registration_store,
            )
            .await?;
        if let Some(preservation) = operation_preservation {
            let store = entry.registration_store.handle().cloned().ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "ReloadRequired operation preservation requires a durable store".to_string(),
                )
            })?;
            let snapshot = store
                .load_ops_lifecycle(&runtime_id)
                .await
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "failed to reload exact operation authority: {error}"
                    ))
                })?
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "ReloadRequired operation preservation found no durable ops snapshot"
                            .to_string(),
                    )
                })?;
            entry.ops_lifecycle = Arc::new(
                crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::from_recovered_preserving_operation(
                    snapshot,
                    &session_id,
                    &preservation.request,
                    preservation.handed.as_ref(),
                )
                .map_err(|error| reload_operation_retention_error(&session_id, error))?,
            );
            // This registry replaces the one bound during ordinary cold recovery.
            entry
                .ops_lifecycle
                .bind_session_quiescence_counter(entry.quiescence.clone());
        }
        let ops_lifecycle_persistence_receiver = if self.store.is_some() {
            let (persist_tx, persist_rx) = crate::tokio::sync::mpsc::unbounded_channel::<
                crate::ops_lifecycle::OpsLifecyclePersistenceRequest,
            >();
            entry
                .ops_lifecycle
                .install_recovered_persistence_channel(
                    persist_tx,
                    entry.epoch_id.clone(),
                    Arc::clone(&entry.cursor_state),
                )
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "failed to activate recovered ops persistence for session {session_id}: {error}"
                    ))
                })?;
            Some(persist_rx)
        } else {
            None
        };
        Ok(super::PreparedArchiveSessionRegistration {
            session_id,
            runtime_id,
            entry,
            cold_recovered_generated_draining,
            ops_lifecycle_persistence_receiver,
        })
    }

    /// Publish a predecessor settlement's prepared registration while the
    /// settlement holds T. It never adopts: an entry the session already has
    /// refuses the publication. The claim lineage's consent owner-loss
    /// settlement is reserved and settled by the installed issuing consent
    /// owner before the table lock, and completed at this publication, as
    /// every registration's is. The entry is marked as the settlement's own,
    /// unless it came back as a cold-recovered unregister drain, which is
    /// published unmarked so the ordinary unregister concludes it first.
    pub(super) async fn commit_prepared_predecessor_settlement_registration_under_transaction(
        &self,
        prepared: super::PreparedArchiveSessionRegistration,
    ) -> Result<
        super::predecessor_settlement::PublishedSettlementRegistration,
        super::predecessor_settlement::SettlementRegistrationRefused,
    > {
        use super::predecessor_settlement::{
            PublishedSettlementRegistration, SettlementRegistrationRefused,
        };
        let super::PreparedArchiveSessionRegistration {
            session_id,
            runtime_id,
            entry,
            cold_recovered_generated_draining,
            ops_lifecycle_persistence_receiver,
        } = prepared;
        let consent_owner_installed = self.consent_owner_loss_settlement.get().is_some();
        let owner_loss = self
            .reserve_consent_owner_loss(&entry._hosting_claim)
            .map_err(SettlementRegistrationRefused::Runtime)?;
        let mut sessions = self.sessions.write().await;
        // Never a reuse branch: any entry the session already has refuses
        // the publication. The reservation returns to its lineage as it
        // drops.
        if let Some(current) = sessions.get(&session_id) {
            return Err(
                match current.registration_blocked_by_unregister(&session_id) {
                    Some(error) => SettlementRegistrationRefused::Runtime(error),
                    None => SettlementRegistrationRefused::Registered,
                },
            );
        }
        let mut entry = entry;
        // The worker is started on the handle the registration was built on.
        entry.ops_lifecycle_persistence_worker = match (
            entry.registration_store.handle().cloned(),
            ops_lifecycle_persistence_receiver,
        ) {
            (Some(store), Some(receiver)) => Some(
                spawn_ops_lifecycle_persistence_worker(
                    store,
                    runtime_id.clone(),
                    receiver,
                    Ok(self.execution_custody.clone()),
                )
                .map_err(SettlementRegistrationRefused::Runtime)?,
            ),
            (None, None) => None,
            _ => {
                return Err(SettlementRegistrationRefused::Runtime(
                    RuntimeDriverError::Internal(format!(
                        "prepared settlement registration for {session_id} had mismatched ops \
                         persistence authority"
                    )),
                ));
            }
        };
        entry.mechanical_registration = if cold_recovered_generated_draining {
            None
        } else {
            Some(super::MechanicalRegistration::PredecessorSettlement)
        };
        entry.complete_owner_loss(owner_loss);
        let published = PublishedSettlementRegistration {
            runtime_id: runtime_id.clone(),
            driver: Arc::clone(&entry.driver),
            completions: Arc::clone(&entry.completions),
            post_commit_hooks: Arc::clone(&entry.post_commit_hooks),
            mutation_gate: entry.mutation_gate.clone(),
            epoch_id: entry.epoch_id.clone(),
            registration: RuntimeSessionRegistrationWitness::new(
                Arc::downgrade(&self.shared),
                session_id.clone(),
                entry.epoch_id.clone(),
                entry.mutation_gate.downgrade(),
            ),
            registration_use: entry.registration_use(),
            consent_owner_installed,
            completed_owner_loss: entry.owner_loss_proof.clone(),
            cold_recovered_draining: cold_recovered_generated_draining,
        };
        if let Some(displaced) = sessions.insert(session_id, entry) {
            displaced.agent_binding.retire();
        }
        tracing::debug!(
            %runtime_id,
            cold_recovered_draining = cold_recovered_generated_draining,
            "MeerkatMachine published a predecessor settlement's registration"
        );
        Ok(published)
    }

    /// Conclude a cold-recovered unregister drain the predecessor left, as
    /// every registration concludes it before it registers: the ordinary
    /// unregister teardown of that exact epoch, awaited until `deadline`.
    /// The caller released T first; the teardown takes it.
    pub(super) async fn conclude_cold_recovered_unregister_drain_before(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_unregister_teardown_with_admission(
            registration.session_id(),
            Some(registration.epoch_id()),
            UnregisterTeardownCaller::ObservedRegistration(registration),
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            None,
            UnregisterTeardownWait::CallerGrace(deadline),
        )
        .await?
        .require_completed()
        .map(|_| ())
    }

    /// Publish an already recovered archive candidate while T is held. This
    /// method performs no RuntimeStore I/O (a consent owner-loss settlement it
    /// owes runs through the issuing approval owner, before the session table
    /// lock). A concurrent ordinary registration that won T is authoritative
    /// and causes the candidate to be discarded.
    pub(super) async fn commit_prepared_archive_session_registration_under_transaction(
        &self,
        prepared: super::PreparedArchiveSessionRegistration,
    ) -> Result<RegisterSessionInnerOutcome, RuntimeDriverError> {
        let super::PreparedArchiveSessionRegistration {
            session_id,
            runtime_id,
            entry,
            cold_recovered_generated_draining,
            ops_lifecycle_persistence_receiver,
        } = prepared;
        let owner_loss = self.reserve_consent_owner_loss(&entry._hosting_claim)?;
        let mut sessions = self.sessions.write().await;
        if let Some(existing) = sessions.get_mut(&session_id) {
            if let Some(error) = existing.registration_blocked_by_unregister(&session_id) {
                return Err(error);
            }
            // Reusing the registration as it is hands it to this caller.
            existing.stamp_adoption(self.next_registration_use());
            if existing.clear_dead_attachment() {
                existing
                    .stage_generated_executor_exit_observation()
                    .map_err(|reason| {
                        RuntimeDriverError::Internal(format!(
                            "generated MeerkatMachine rejected executor-exit observation: {reason}"
                        ))
                    })?;
            }
            return Ok(RegisterSessionInnerOutcome::Existing);
        }
        let mut entry = entry;
        // The worker is started on the handle the registration was built on.
        entry.ops_lifecycle_persistence_worker = match (
            entry.registration_store.handle().cloned(),
            ops_lifecycle_persistence_receiver,
        ) {
            (Some(store), Some(receiver)) => Some(spawn_ops_lifecycle_persistence_worker(
                store,
                runtime_id.clone(),
                receiver,
                Ok(self.execution_custody.clone()),
            )?),
            (None, None) => None,
            _ => {
                return Err(RuntimeDriverError::Internal(format!(
                    "prepared archive registration for {session_id} had mismatched ops persistence authority"
                )));
            }
        };
        entry.complete_owner_loss(owner_loss);
        if let Some(displaced) = sessions.insert(session_id, entry) {
            displaced.agent_binding.retire();
        }
        tracing::debug!(
            %runtime_id,
            "MeerkatMachine published pre-recovered archive session"
        );
        if cold_recovered_generated_draining {
            Ok(RegisterSessionInnerOutcome::InsertedColdRecoveredDraining)
        } else {
            Ok(RegisterSessionInnerOutcome::Inserted)
        }
    }

    async fn register_session_inner_impl(
        &self,
        session_id: SessionId,
        materialization_claim_state: Option<
            Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
    ) -> Result<RegisterSessionInnerOutcome, RuntimeDriverError> {
        {
            let mut sessions = self.sessions.write().await;
            if let Some(existing) = sessions.get_mut(&session_id) {
                tracing::debug!(
                    %session_id,
                    "MeerkatMachine::register_session_inner found existing session"
                );
                if let Some(error) = existing.registration_blocked_by_unregister(&session_id) {
                    return Err(error);
                }
                // Reusing the registration as it is hands it to this caller.
                existing.stamp_adoption(self.next_registration_use());
                if existing.clear_dead_attachment() {
                    // The staged transition (~18 KiB) is discarded; stage it in
                    // its own boxed frame (#1474).
                    crate::stack_relief::box_in_own_frame(|| async move {
                        existing.stage_generated_executor_exit_observation().map_err(|reason| {
                        RuntimeDriverError::Internal(format!(
                            "generated MeerkatMachine rejected executor-exit observation: {reason}"
                        ))
                    })?;
                        Ok::<_, RuntimeDriverError>(())
                    })
                    .await?;
                }
                return Ok(RegisterSessionInnerOutcome::Existing);
            }
        }

        let hosting_claim = self.grant_registration_hosting(&session_id)?;
        let runtime_id = Self::logical_runtime_id(&session_id);
        tracing::debug!(
            %session_id,
            %runtime_id,
            "MeerkatMachine::register_session_inner loading durable lifecycle"
        );
        // #1446: the durable load and the insert run in their own boxed
        // blocks, so neither section's temporaries are reserved in this frame
        // while the other runs. Bodies are unchanged.
        let (session_entry, cold_recovered_generated_draining) =
            crate::stack_relief::box_in_own_frame(|| async {
                // The registration is built from the store: the handle it
                // writes through is asked for first.
                let registration_store = crate::stack_relief::box_in_own_frame(|| {
                    self.open_registration_store(&session_id, &runtime_id)
                })
                .await?;
                let ops_state = crate::stack_relief::box_in_own_frame(|| {
                    self.ops_state_for_registration(&session_id, &runtime_id, &registration_store)
                })
                .await?;
                // Large hand-off values (#1474): the recovered authority and the
                // prepared entry stay boxed until the call that consumes them,
                // instead of being copied through this frame and the caller's.
                let recovery = crate::stack_relief::box_in_own_frame(|| async {
                    self.runtime_authority_for_registration(
                        &runtime_id,
                        &session_id,
                        &ops_state.1,
                        None,
                        &registration_store,
                    )
                    .await
                    .map(Box::new)
                })
                .await?;
                tracing::debug!(
                    %session_id,
                    %runtime_id,
                    "MeerkatMachine::register_session_inner loaded durable lifecycle"
                );
                let (session_entry, cold_recovered_generated_draining) =
                    crate::stack_relief::box_in_own_frame(|| async {
                        self.prepare_registered_session_entry(
                            &session_id,
                            &runtime_id,
                            *recovery,
                            ops_state,
                            materialization_claim_state,
                            None,
                            hosting_claim,
                            registration_store,
                        )
                        .await
                        .map(|(session_entry, draining)| (Box::new(session_entry), draining))
                    })
                    .await?;

                Ok::<_, RuntimeDriverError>((session_entry, cold_recovered_generated_draining))
            })
            .await?;
        crate::stack_relief::box_in_own_frame(|| async {
            tracing::debug!(
                %session_id,
                %runtime_id,
                "MeerkatMachine::register_session_inner inserting session"
            );
            let owner_loss = self.reserve_consent_owner_loss(&session_entry._hosting_claim)?;
            let mut sessions = self.sessions.write().await;
            // Defensive: the caller holds this session's registration
            // transaction, and every publication from an absent entry holds it
            // too, so no registration can appear between the existence check
            // above and this insert.
            if let Some(existing) = sessions.get_mut(&session_id) {
                tracing::debug!(
                    %session_id,
                    %runtime_id,
                    "MeerkatMachine::register_session_inner found existing session before insert"
                );
                if let Some(error) = existing.registration_blocked_by_unregister(&session_id) {
                    return Err(error);
                }
                // Reusing the registration as it is hands it to this caller.
                existing.stamp_adoption(self.next_registration_use());
                if existing.clear_dead_attachment() {
                    crate::stack_relief::box_in_own_frame(|| async move {
                        existing
                    .stage_generated_executor_exit_observation()
                    .map_err(|reason| {
                        RuntimeDriverError::Internal(format!(
                            "generated MeerkatMachine rejected executor-exit observation: {reason}"
                        ))
                    })?;
                        Ok::<_, RuntimeDriverError>(())
                    })
                    .await?;
                }
                Ok(RegisterSessionInnerOutcome::Existing)
            } else {
                let mut session_entry = session_entry;
                session_entry.complete_owner_loss(owner_loss);
                if let Some(displaced) = sessions.insert(session_id, *session_entry) {
                    displaced.agent_binding.retire();
                }
                tracing::debug!(
                    %runtime_id,
                    "MeerkatMachine::register_session_inner inserted session"
                );
                if cold_recovered_generated_draining {
                    Ok(RegisterSessionInnerOutcome::InsertedColdRecoveredDraining)
                } else {
                    Ok(RegisterSessionInnerOutcome::Inserted)
                }
            }
        })
        .await
    }

    pub(super) async fn unregister_rejected_materialization(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_unregister_teardown(
            registration.session_id(),
            Some(registration.epoch_id()),
            UnregisterTeardownCaller::ObservedRegistration(registration),
        )
        .await
    }

    /// Set the silent comms intents for a session's runtime driver.
    ///
    /// Peer requests whose intent matches one of these strings will be accepted
    /// without triggering an LLM turn (ApplyMode::Ignore, WakeMode::None).
    pub async fn set_session_silent_intents(
        &self,
        session_id: &SessionId,
        intents: Vec<String>,
    ) -> Result<(), RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::SetSilentIntents {
                    session_id: session_id.clone(),
                    intents,
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::Unit => Ok(()),
            other => Err(RuntimeDriverError::Internal(format!(
                "set_session_silent_intents: unexpected command result variant: {other:?}"
            ))),
        }
    }

    /// Register a runtime driver for a session WITH a RuntimeLoop backed by a
    /// `CoreExecutor`. Takes `self: &Arc<Self>` because executor attachment is
    /// routed through the Arc-backed command path that owns runtime-loop spawn.
    pub async fn register_session_with_executor(
        self: &Arc<Self>,
        session_id: SessionId,
        executor: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    ) -> Result<(), RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                Some(Arc::clone(self)),
                MeerkatMachineCommand::EnsureSessionWithExecutor {
                    session_id,
                    executor,
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::Unit => Ok(()),
            other => Err(RuntimeDriverError::Internal(format!(
                "register_session_with_executor: unexpected command result variant: {other:?}"
            ))),
        }
    }

    /// Ensure a runtime driver with executor exists for the session.
    ///
    /// If a session was already registered without a loop, upgrade the
    /// existing driver in place so queued inputs remain attached to the same
    /// runtime ledger and can start draining immediately. See
    /// `register_session_with_executor` for why this takes `self: &Arc<Self>`.
    pub async fn ensure_session_with_executor(
        self: &Arc<Self>,
        session_id: SessionId,
        executor: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    ) -> Result<(), RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                Some(Arc::clone(self)),
                MeerkatMachineCommand::EnsureSessionWithExecutor {
                    session_id,
                    executor,
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::Unit => Ok(()),
            other => Err(RuntimeDriverError::Internal(format!(
                "ensure_session_with_executor: unexpected command result variant: {other:?}"
            ))),
        }
    }

    /// Ensure an exact runtime attachment whose executor may retain the
    /// machine-issued attachment witness before construction.
    ///
    /// A newly attached executor is returned as a non-clone pending lease.
    /// Its runtime loop has reconciled startup state, but it is not exposed as
    /// serving and is not woken until the caller publishes any surface
    /// sidecars and commits the lease. If a committed attachment already
    /// exists, the factory is not invoked and its exact witness is returned.
    pub async fn ensure_session_with_executor_factory<F>(
        self: &Arc<Self>,
        session_id: SessionId,
        executor_factory: F,
    ) -> Result<EnsureRuntimeExecutorAttachment, RuntimeDriverError>
    where
        F: FnOnce(
                RuntimeExecutorAttachmentWitness,
            ) -> Box<dyn meerkat_core::lifecycle::CoreExecutor>
            + Send
            + 'static,
    {
        let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()?;
        let machine = Arc::clone(self);
        cleanup_spawner
            .spawn(async move {
                machine
                    .ensure_session_with_executor_factory_inner(
                        session_id,
                        None,
                        false,
                        executor_factory,
                    )
                    .await
            })
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "owned exact executor attachment saga ended without a result: {error}"
                ))
            })?
    }

    /// Boundary-owned variant of [`Self::ensure_session_with_executor_factory`].
    ///
    /// The caller already owns the service turn-finalization boundary and
    /// must finish a returned pending lease through the matching
    /// boundary-aware commit/abort methods before releasing that boundary.
    pub async fn ensure_session_with_executor_factory_under_runtime_turn_finalization_boundary<F>(
        self: &Arc<Self>,
        session_id: SessionId,
        executor_factory: F,
    ) -> Result<EnsureRuntimeExecutorAttachment, RuntimeDriverError>
    where
        F: FnOnce(
                RuntimeExecutorAttachmentWitness,
            ) -> Box<dyn meerkat_core::lifecycle::CoreExecutor>
            + Send
            + 'static,
    {
        let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()?;
        let machine = Arc::clone(self);
        cleanup_spawner
            .spawn(async move {
                machine
                    .ensure_session_with_executor_factory_inner(
                        session_id,
                        None,
                        true,
                        executor_factory,
                    )
                    .await
            })
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "owned boundary-aware exact executor attachment saga ended without a result: {error}"
                ))
            })?
    }

    pub(super) async fn ensure_session_with_executor_factory_for_materialization<F>(
        self: &Arc<Self>,
        session_id: SessionId,
        expected_claim: super::RuntimeExecutorAttachmentMaterializationClaim,
        turn_finalization_boundary_already_held: bool,
        executor_factory: F,
    ) -> Result<EnsureRuntimeExecutorAttachment, RuntimeDriverError>
    where
        F: FnOnce(
                RuntimeExecutorAttachmentWitness,
            ) -> Box<dyn meerkat_core::lifecycle::CoreExecutor>
            + Send
            + 'static,
    {
        let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()?;
        let machine = Arc::clone(self);
        cleanup_spawner
            .spawn(async move {
                machine
                    .ensure_session_with_executor_factory_inner(
                        session_id,
                        Some(expected_claim),
                        turn_finalization_boundary_already_held,
                        executor_factory,
                    )
                    .await
            })
            .await
            .map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "owned claim-bound executor attachment saga ended without a result: {error}"
                ))
            })?
    }

    /// Open an actor-only reconstruction interval for one exact committed
    /// executor attachment. The returned lease retains this session's mutation
    /// gate, so teardown or same-SessionId replacement cannot cross the service
    /// actor build. It carries no authority to attach or unregister an executor.
    /// Callers that also need the session service's turn-finalization boundary
    /// must acquire that boundary first (canonical B -> M order).
    pub async fn prepare_attached_session_actor_recovery(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
    ) -> Result<super::PreparedAttachedSessionActorRecovery, RuntimeDriverError> {
        self.prepare_attached_session_actor_recovery_checked(witness, None)
            .await
    }

    /// [`Self::prepare_attached_session_actor_recovery`] for a member whose
    /// session document is bound to a scoped destination. Under the same
    /// session mutation gate the returned lease retains, `registration` must
    /// be the session's current registration, paired with `attachment`, and
    /// the document's current binding must be exactly `expected` at its
    /// generation. A retired, rebound or replaced binding refuses the
    /// recovery with no state change, and no binding can change between this
    /// check and the recovery the lease admits.
    ///
    /// In the same check, the registration's agent binding must be exactly
    /// `expected_mandate`: the mandate its trusted host bound, or unbound for
    /// `None`. Recovery never binds or rebinds the agent; a registration
    /// bound to another mandate (or unexpectedly bound or unbound) refuses,
    /// leaving the binding as it is. The comparison changes no registration
    /// state itself; a caller may already have installed other state before
    /// it (the mob provisioner installs a missing tool-surface gate first).
    pub async fn prepare_attached_session_actor_recovery_in_scope(
        self: &Arc<Self>,
        registration: &RuntimeSessionRegistrationWitness,
        attachment: &RuntimeExecutorAttachmentWitness,
        expected: &meerkat_authorization_contracts::work_association::NativeWorkTarget,
        expected_mandate: Option<&super::SessionAgentMandate>,
    ) -> Result<super::PreparedAttachedSessionActorRecovery, RuntimeDriverError> {
        let binding = crate::input_authority::context_target_binding(expected)?;
        self.prepare_attached_session_actor_recovery_checked(
            attachment,
            Some(ExpectedScopedContext {
                registration,
                binding,
                generation: expected.context_generation,
                mandate: expected_mandate,
            }),
        )
        .await
    }

    async fn prepare_attached_session_actor_recovery_checked(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
        expected_scope: Option<ExpectedScopedContext<'_>>,
    ) -> Result<super::PreparedAttachedSessionActorRecovery, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "actor-recovery witness belongs to another machine".to_string(),
            });
        }
        let mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(witness.session_id())
            .await?;
        if let Some(expected) = expected_scope {
            let stale = || RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "registration of session {} is not the attachment's current registration",
                    witness.session_id()
                ),
            };
            if !expected.registration.belongs_to(self)
                || expected.registration.session_id() != witness.session_id()
            {
                return Err(stale());
            }
            let driver = {
                let sessions = self.sessions.read().await;
                let entry = sessions.get(witness.session_id()).ok_or_else(stale)?;
                if !expected.registration.matches_entry(entry)
                    || &entry.epoch_id != expected.registration.epoch_id()
                    || entry.epoch_id != witness.epoch_id
                {
                    return Err(stale());
                }
                if entry.agent_binding.current().ok() != expected.mandate {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "session {} is not bound to the expected agent mandate",
                            witness.session_id()
                        ),
                    });
                }
                Arc::clone(&entry.driver)
            };
            let mut driver = driver.lock().await;
            if !driver.scoped_context_is(&expected.binding, expected.generation) {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "session {} is not bound to the expected scoped destination",
                        witness.session_id()
                    ),
                });
            }
        }
        let (claim_id, previous_phase, claim_state, bindings) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(witness.session_id())
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            let exact_attached = entry.epoch_id == witness.epoch_id
                && entry.generated_executor_registration_active()
                && matches!(
                    &entry.attachment_slot,
                    RuntimeLoopAttachmentSlot::Attached(attachment)
                        if attachment.id == witness.attachment_id
                            && !attachment.wake_tx.is_closed()
                            && !attachment.effect_tx.is_closed()
                );
            if !exact_attached {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "executor attachment for session {} changed before actor recovery",
                        witness.session_id()
                    ),
                });
            }
            let claim_id = uuid::Uuid::new_v4();
            let previous_phase;
            {
                let mut state = entry
                    .materialization_claim_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.current.is_some()
                    || !matches!(
                        state.phase,
                        crate::RuntimeActorMaterializationClaimPhase::Vacant
                            | crate::RuntimeActorMaterializationClaimPhase::RetainedActor
                    )
                {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "session {} already has an actor-materialization owner",
                            witness.session_id()
                        ),
                    });
                }
                previous_phase = state.phase;
                state.current = Some(claim_id);
                state.phase = crate::RuntimeActorMaterializationClaimPhase::Prepared;
            }
            // Recovering the attachment's actor hands the registration to
            // this caller.
            entry.stamp_adoption(self.next_registration_use());
            let claim_state = Arc::clone(&entry.materialization_claim_state);
            let runtime_authority = crate::attached_actor_recovery_bindings_authority(
                witness.session_id().clone(),
                entry.epoch_id.clone(),
                Arc::clone(&entry.dsl_authority),
                Arc::clone(&entry.handle_teardown_gate),
                claim_id,
                Arc::clone(&claim_state),
                Arc::downgrade(&self.shared),
            );
            let bindings = match entry.canonical_runtime_bindings.as_ref() {
                Some(canonical) => canonical.__clone_with_runtime_authority(runtime_authority),
                None => {
                    let changed = {
                        let mut state = claim_state
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if state.current == Some(claim_id) {
                            state.current = None;
                            state.phase = previous_phase;
                            Some(Arc::clone(&state.changed))
                        } else {
                            None
                        }
                    };
                    if let Some(changed) = changed {
                        changed.notify_waiters();
                    }
                    return Err(RuntimeDriverError::Internal(format!(
                        "serving executor attachment for session {} lost its canonical runtime handle bundle",
                        witness.session_id()
                    )));
                }
            };
            (claim_id, previous_phase, claim_state, bindings)
        };
        Ok(super::PreparedAttachedSessionActorRecovery::new(
            bindings,
            witness.clone(),
            claim_id,
            claim_state,
            previous_phase,
            mutation_guard,
        ))
    }

    /// Install a temporary live interrupt handle for a prepared session before
    /// its runtime loop executor is attached.
    ///
    /// Runtime-backed surfaces use this during eager session materialization:
    /// the session service owns the first turn until `create_session` returns,
    /// but explicit user interrupts must still route through
    /// `MeerkatMachine::hard_cancel_current_run`.
    pub async fn install_prepared_session_interrupt_handle(
        &self,
        session_id: &SessionId,
        handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorInterruptHandle>,
    ) -> Result<(), RuntimeDriverError> {
        let mut sessions = self.sessions.write().await;
        let entry = sessions
            .get_mut(session_id)
            .ok_or(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            })?;
        if entry.clear_dead_attachment() {
            entry
                .stage_generated_executor_exit_observation()
                .map_err(|reason| {
                    RuntimeDriverError::Internal(format!(
                        "generated MeerkatMachine rejected executor-exit observation: {reason}"
                    ))
                })?;
        }
        if !entry.physical_attachment_is_live() {
            entry.provisional_interrupt_handle = Some(handle);
        }
        Ok(())
    }

    /// Install the temporary interrupt and service-cleanup authorities for a
    /// prepared session before its runtime loop executor is attached.
    ///
    /// The cleanup authority is load-bearing for prepare -> actor-create: a raw
    /// unregister can enter `Draining` before executor attachment, so it must
    /// still acquire the session recovery gate and remove any actor whose
    /// creation already won that gate. The provisional incarnation is replaced
    /// atomically when the real runtime-loop attachment is published.
    pub async fn install_prepared_session_executor_handles(
        &self,
        bindings: &meerkat_core::SessionRuntimeBindings,
        interrupt_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorInterruptHandle>,
        cleanup_handle: Arc<dyn meerkat_core::lifecycle::CoreExecutorPostStopCleanupHandle>,
    ) -> Result<(), RuntimeDriverError> {
        let authority = bindings
            .__runtime_authority()
            .downcast_ref::<crate::SessionRuntimeBindingsAuthority>()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "prepared session handles require MeerkatMachine binding authority"
                    .to_string(),
            })?;
        if bindings.session_id() != &authority.session_id
            || bindings.epoch_id() != &authority.epoch_id
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "prepared session binding identity does not match its runtime authority"
                    .to_string(),
            });
        }
        let claim_id = authority.materialization_claim_id.ok_or_else(|| {
            RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "prepared binding for session {} has no actor-materialization authority",
                    bindings.session_id()
                ),
            }
        })?;
        let session_id = bindings.session_id();
        let expected_dsl_authority = Arc::clone(&authority.dsl_authority);
        let expected_teardown_gate = Arc::clone(&authority.teardown_gate);
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let mut sessions = self.sessions.write().await;
        let entry = sessions
            .get_mut(session_id)
            .ok_or(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            })?;
        if entry.epoch_id != *bindings.epoch_id()
            || !Arc::ptr_eq(&entry.dsl_authority, &expected_dsl_authority)
            || !Arc::ptr_eq(&entry.handle_teardown_gate, &expected_teardown_gate)
            || !Arc::ptr_eq(
                &entry.materialization_claim_state,
                &authority.materialization_claim_state,
            )
        {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "prepared binding epoch/authority for session {session_id} was replaced"
                ),
            });
        }
        {
            let state = entry
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !state.exact_claim_is(
                claim_id,
                &[
                    crate::RuntimeActorMaterializationClaimPhase::Prepared,
                    crate::RuntimeActorMaterializationClaimPhase::Staged,
                ],
            ) {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "prepared materialization claim for session {session_id} is no longer current"
                    ),
                });
            }
        }
        if entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .registration_phase
            == crate::meerkat_machine::dsl::RegistrationPhase::Draining
        {
            return Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            });
        }
        if entry.clear_dead_attachment() {
            entry
                .stage_generated_executor_exit_observation()
                .map_err(|reason| {
                    RuntimeDriverError::Internal(format!(
                        "generated MeerkatMachine rejected executor-exit observation: {reason}"
                    ))
                })?;
        }
        if entry.physical_attachment_is_live() {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "session {session_id} attached an executor before provisional handle installation"
                ),
            });
        }
        if entry
            .provisional_materialization_claim_id
            .is_some_and(|installed| installed != claim_id)
        {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "session {session_id} already has a different provisional materialization owner"
                ),
            });
        }
        entry.install_provisional_interrupt_handle(claim_id, interrupt_handle);
        entry.install_provisional_post_stop_cleanup_handle(claim_id, cleanup_handle);
        Ok(())
    }

    /// Transfer rollback ownership to a published staged-session slot while
    /// preserving the exact claim for its later actor creation.
    pub async fn commit_prepared_session_materialization_staged(
        &self,
        bindings: &meerkat_core::SessionRuntimeBindings,
    ) -> Result<(), RuntimeDriverError> {
        let authority = bindings
            .__runtime_authority()
            .downcast_ref::<crate::SessionRuntimeBindingsAuthority>()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "staged materialization commit requires MeerkatMachine authority"
                    .to_string(),
            })?;
        let claim_id = authority.materialization_claim_id.ok_or_else(|| {
            RuntimeDriverError::StaleAuthority {
                reason: "staged materialization binding has no exact claim".to_string(),
            }
        })?;
        let _gate_guard = self
            .lock_current_durability_ready_session_mutation_gate(bindings.session_id())
            .await?;
        let sessions = self.sessions.read().await;
        let entry = sessions
            .get(bindings.session_id())
            .ok_or(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            })?;
        if entry.epoch_id != *bindings.epoch_id()
            || !Arc::ptr_eq(
                &entry.materialization_claim_state,
                &authority.materialization_claim_state,
            )
        {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "staged materialization registration was replaced".to_string(),
            });
        }
        let mut state = entry
            .materialization_claim_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.exact_claim_is(
            claim_id,
            &[crate::RuntimeActorMaterializationClaimPhase::Prepared],
        ) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "staged materialization claim is no longer prepared".to_string(),
            });
        }
        state.phase = crate::RuntimeActorMaterializationClaimPhase::Staged;
        Ok(())
    }

    /// Commit a created actor that intentionally remains without an executor.
    /// The exact provisional cleanup remains retained for ordinary unregister.
    pub async fn commit_prepared_session_actor_unattached(
        &self,
        bindings: &meerkat_core::SessionRuntimeBindings,
    ) -> Result<(), RuntimeDriverError> {
        let authority = bindings
            .__runtime_authority()
            .downcast_ref::<crate::SessionRuntimeBindingsAuthority>()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "actor materialization commit requires MeerkatMachine authority"
                    .to_string(),
            })?;
        let claim_id = authority.materialization_claim_id.ok_or_else(|| {
            RuntimeDriverError::StaleAuthority {
                reason: "actor materialization binding has no exact claim".to_string(),
            }
        })?;
        let _gate_guard = self
            .lock_current_durability_ready_session_mutation_gate(bindings.session_id())
            .await?;
        let changed = {
            let sessions = self.sessions.read().await;
            let entry =
                sessions
                    .get(bindings.session_id())
                    .ok_or(RuntimeDriverError::NotReady {
                        state: RuntimeState::Destroyed,
                    })?;
            if entry.epoch_id != *bindings.epoch_id()
                || !Arc::ptr_eq(
                    &entry.materialization_claim_state,
                    &authority.materialization_claim_state,
                )
            {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: "actor materialization registration was replaced".to_string(),
                });
            }
            let mut state = entry
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !state.exact_claim_is(
                claim_id,
                &[crate::RuntimeActorMaterializationClaimPhase::ActorMaterializedPendingCommit],
            ) {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: "actor materialization claim is no longer committable".to_string(),
                });
            }
            state.current = None;
            state.phase = crate::RuntimeActorMaterializationClaimPhase::RetainedActor;
            state.rollback_registration_available = false;
            Arc::clone(&state.changed)
        };
        changed.notify_waiters();
        Ok(())
    }

    /// Roll back only the runtime registration created by the exact
    /// `prepare_bindings` call represented by `bindings`.
    ///
    /// Idempotent preparation of a pre-existing entry does not mint rollback
    /// authority, and a stale binding can never unregister a same-SessionId
    /// replacement. The rollback keeps every input the registration recovered
    /// from the store, unless the registration served live work, in which
    /// case the machine stops every input. Either way, the inputs bound to a
    /// run the registration marked resumable whose stop was asked end as
    /// stopped, so no later start resumes that run
    /// ([`PreparedSessionMaterialization::rollback_now`](super::PreparedSessionMaterialization::rollback_now)).
    pub async fn unregister_session_if_bindings_owned_registration(
        &self,
        bindings: &meerkat_core::SessionRuntimeBindings,
    ) -> Result<bool, RuntimeDriverError> {
        self.rollback_session_materialization_bindings(bindings, false)
            .await
    }

    /// Exact rollback variant for runtime-loop rematerialization, where the
    /// caller already owns the persistent service turn-finalization boundary.
    pub async fn unregister_session_if_bindings_owned_registration_under_turn_finalization_boundary(
        &self,
        bindings: &meerkat_core::SessionRuntimeBindings,
    ) -> Result<bool, RuntimeDriverError> {
        self.rollback_session_materialization_bindings(bindings, true)
            .await
    }

    async fn rollback_session_materialization_bindings(
        &self,
        bindings: &meerkat_core::SessionRuntimeBindings,
        turn_finalization_boundary_already_held: bool,
    ) -> Result<bool, RuntimeDriverError> {
        let authority = bindings
            .__runtime_authority()
            .downcast_ref::<crate::SessionRuntimeBindingsAuthority>()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: "runtime registration rollback requires MeerkatMachine binding authority"
                    .to_string(),
            })?;
        if bindings.session_id() != &authority.session_id
            || bindings.epoch_id() != &authority.epoch_id
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "runtime registration rollback binding identity mismatch".to_string(),
            });
        }
        let Some(claim_id) = authority.materialization_claim_id else {
            return Ok(false);
        };
        if authority.attached_actor_recovery {
            // An attached actor recovery owns no registration or attachment
            // rollback: its lease reverts the claim when it drops, and the
            // abort below would wait for the gate that lease holds.
            return Ok(false);
        }
        let exact_claim = {
            let mut state = authority
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.current != Some(claim_id) {
                false
            } else if state.phase == crate::RuntimeActorMaterializationClaimPhase::Aborting {
                true
            } else if matches!(
                state.phase,
                crate::RuntimeActorMaterializationClaimPhase::Prepared
                    | crate::RuntimeActorMaterializationClaimPhase::Staged
                    | crate::RuntimeActorMaterializationClaimPhase::ActorCreating
                    | crate::RuntimeActorMaterializationClaimPhase::ActorMaterializedPendingCommit
            ) {
                state.phase = crate::RuntimeActorMaterializationClaimPhase::Aborting;
                true
            } else {
                false
            }
        };
        if !exact_claim {
            return Ok(false);
        }
        self.abort_prepared_session_materialization_claim(
            bindings.session_id(),
            claim_id,
            Some(bindings.epoch_id()),
            Some(&authority.materialization_claim_state),
            turn_finalization_boundary_already_held,
            UnregisterDisposition::KEEP,
        )
        .await
    }

    /// Abort the exact materialization claim `claim_id`. A registration this
    /// claim inserted is unregistered with `queued_inputs`: Keep (every
    /// materialization rollback) keeps every input the registration
    /// recovered from the store exactly as the store holds it, Stop ends
    /// every non-terminal input. The machine records a requested Keep as
    /// Stop once the registration served live work. Either way, the inputs
    /// bound to a run the registration marked resumable whose stop was asked
    /// end as stopped. A claim on a registration it did not insert only
    /// clears the claim, and the disposition is unused.
    pub(super) async fn abort_prepared_session_materialization_claim(
        &self,
        session_id: &SessionId,
        claim_id: uuid::Uuid,
        expected_epoch: Option<&meerkat_core::RuntimeEpochId>,
        expected_claim_state: Option<
            &Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        >,
        turn_finalization_boundary_already_held: bool,
        queued_inputs: UnregisterDisposition,
    ) -> Result<bool, RuntimeDriverError> {
        let Some(gate_guard) = self
            .lock_current_settled_session_mutation_gate(session_id, SettledGateWait::PreInstall)
            .await
        else {
            return Ok(false);
        };
        let (rollback_registration, provisional_cleanup_attachment_id) = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(session_id) else {
                return Ok(false);
            };
            if expected_epoch.is_some_and(|epoch| &entry.epoch_id != epoch)
                || expected_claim_state
                    .is_some_and(|state| !Arc::ptr_eq(&entry.materialization_claim_state, state))
            {
                return Ok(false);
            }
            let mut state = entry
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.current != Some(claim_id) {
                return Ok(false);
            }
            if state.phase != crate::RuntimeActorMaterializationClaimPhase::Aborting {
                if matches!(
                    state.phase,
                    crate::RuntimeActorMaterializationClaimPhase::RetainedActor
                        | crate::RuntimeActorMaterializationClaimPhase::Vacant
                ) {
                    return Ok(false);
                }
                state.phase = crate::RuntimeActorMaterializationClaimPhase::Aborting;
            }
            if entry.composition_materialization_claim_id == Some(claim_id) {
                entry.composition_signal_dispatcher = None;
                entry.composition_materialization_claim_id = None;
            }
            (
                state
                    .rollback_registration_available
                    .then(|| self.registration_for_entry(session_id, entry)),
                (entry.provisional_materialization_claim_id == Some(claim_id))
                    .then_some(entry.post_stop_cleanup_attachment_id)
                    .flatten(),
            )
        };

        if let Some(registration) = rollback_registration {
            // Lock ordering is live/lifecycle -> mutation everywhere. The
            // claim inspection above needed the mutation fence first, so drop
            // it, acquire the raw live lease, then re-acquire the mutation
            // gate tied to that exact lease and revalidate before unregister.
            // Physical absence is proved only after canonical unregister has
            // published Draining and released the mutation gate for callbacks.
            #[cfg(feature = "live")]
            let (gate_guard, live_lifecycle_lease) = {
                drop(gate_guard);
                let Some(live_lifecycle_lease) = self
                    .acquire_unregister_live_lifecycle_lease(session_id)
                    .await?
                else {
                    return Ok(false);
                };
                let Some(gate_guard) = self
                    .lock_session_mutation_gate_for_live_lifecycle_lease(
                        session_id,
                        &live_lifecycle_lease,
                        SessionMutationGateWait::Settled(SettledGateWait::PreInstall),
                    )
                    .await
                    .map_err(degraded_gate_wait_refusal)?
                else {
                    return Ok(false);
                };
                let still_owns_rollback = {
                    let sessions = self.sessions.read().await;
                    sessions.get(session_id).is_some_and(|entry| {
                        registration.matches_entry(entry)
                            && !expected_epoch.is_some_and(|epoch| &entry.epoch_id != epoch)
                            && !expected_claim_state.is_some_and(|state| {
                                !Arc::ptr_eq(&entry.materialization_claim_state, state)
                            })
                            && {
                                let state = entry
                                    .materialization_claim_state
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                state.current == Some(claim_id)
                                    && state.phase
                                        == crate::RuntimeActorMaterializationClaimPhase::Aborting
                                    && state.rollback_registration_available
                            }
                    })
                };
                if !still_owns_rollback {
                    return Ok(false);
                }
                (gate_guard, Some(live_lifecycle_lease))
            };
            if turn_finalization_boundary_already_held
                && let Some(attachment_id) = provisional_cleanup_attachment_id
            {
                // B is already held and this exact M guard still fences the
                // prepared registration. Complete actor cleanup in B -> M -> R
                // order before canonical unregister can expose its ordinary
                // cleanup path.
                self.complete_post_stop_cleanup_if_needed(session_id, attachment_id, true)
                    .await?;
            }
            drop(gate_guard);
            #[cfg(feature = "live")]
            drop(live_lifecycle_lease);
            // This rollback compensates a registration its own materialization
            // created, and callers act on that registration being gone: a
            // typed build failure is reported only once cleanup is proven.
            // Join the owned saga until terminal. The ordinary caller grace
            // would answer a saga still running under load with
            // `UnregisterInProgress`, which callers must treat as unproven
            // cleanup. With B held, the claim's provisional post-stop cleanup
            // completed above under B, and its completion bit makes the
            // saga's ordinary cleanup skip the callback and B. That completed
            // path still awaits the retained handle's
            // `await_removed_actor_exit`, transitively under this caller's B.
            // No current caller makes that wait depend on B: every persistent
            // facade rollback passes `false` here, the boundary-held Mob and
            // ephemeral rollbacks keep handles whose exit wait is the empty
            // default, and committed Mob retirement drops B before joining. A
            // handle that gains a real exit wait must not be paired with a
            // boundary-held rollback on this path.
            self.join_or_start_unregister_teardown_with_queued_inputs(
                session_id,
                Some(registration.epoch_id()),
                UnregisterTeardownCaller::ObservedRegistration(&registration),
                UnregisterTeardownAdmission::AnyCurrentRegistration,
                None,
                UnregisterTeardownWait::UntilTerminal,
                queued_inputs,
            )
            .await?
            .require_completed()?;
            return Ok(true);
        }

        // A materialization against a pre-existing registration owns only its
        // exact actor/sidecar attempt. A boundary-owned caller keeps M while
        // invoking the non-reentrant cleanup seam, preserving B -> M -> R and
        // preventing an ordinary unregister from taking cleanup_gate -> B.
        // The ordinary path releases M around the callback, then revalidates.
        let _gate_guard = if turn_finalization_boundary_already_held {
            if let Some(attachment_id) = provisional_cleanup_attachment_id {
                self.complete_post_stop_cleanup_if_needed(session_id, attachment_id, true)
                    .await?;
            }
            gate_guard
        } else {
            drop(gate_guard);
            if let Some(attachment_id) = provisional_cleanup_attachment_id {
                self.complete_post_stop_cleanup_if_needed(session_id, attachment_id, false)
                    .await?;
            }
            let Some(gate_guard) = self
                .lock_current_settled_session_mutation_gate(session_id, SettledGateWait::PreInstall)
                .await
            else {
                return Ok(false);
            };
            gate_guard
        };
        let changed = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(session_id) else {
                return Ok(false);
            };
            if expected_epoch.is_some_and(|epoch| &entry.epoch_id != epoch)
                || expected_claim_state
                    .is_some_and(|state| !Arc::ptr_eq(&entry.materialization_claim_state, state))
                || entry
                    .provisional_materialization_claim_id
                    .is_some_and(|id| id != claim_id)
            {
                return Ok(false);
            }
            let changed = {
                let mut state = entry
                    .materialization_claim_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !state.exact_claim_is(
                    claim_id,
                    &[crate::RuntimeActorMaterializationClaimPhase::Aborting],
                ) {
                    return Ok(false);
                }
                state.current = None;
                state.phase = crate::RuntimeActorMaterializationClaimPhase::Vacant;
                Arc::clone(&state.changed)
            };
            entry.provisional_interrupt_handle = None;
            entry.provisional_materialization_claim_id = None;
            entry.post_stop_cleanup_handle = None;
            entry.post_stop_cleanup_attachment_id = None;
            entry.post_stop_cleanup_complete = false;
            entry.post_stop_cleanup_gate = Arc::new(Mutex::new(()));
            changed
        };
        changed.notify_waiters();
        Ok(false)
    }

    /// Normalize the one ownerless executor shape admitted by Mob
    /// missing-live revival while the caller retains the exact session
    /// mutation gate acquired by materialization preparation.
    ///
    /// This deliberately does not replace a live/dead attachment or join a
    /// teardown. It only re-drives machine authority after physical absence
    /// has already been proven by an empty exact attachment slot. The driver,
    /// runtime epoch, input ledger/queue, and completion registry remain the
    /// same objects; only the stale executor-binding tuple is cleared.
    pub(super) async fn normalize_missing_live_session_materialization(
        &self,
        session_id: &SessionId,
        expected_epoch: &meerkat_core::RuntimeEpochId,
        materialization_claim_id: uuid::Uuid,
        expected_claim_state: &Arc<std::sync::Mutex<crate::RuntimeActorMaterializationClaimState>>,
        _mutation_guard: &crate::tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), RuntimeDriverError> {
        let (driver, dsl_authority, quiescence, pending_lifecycle_persist) = {
            let mut sessions = self.sessions.write().await;
            let entry = sessions
                .get_mut(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            if &entry.epoch_id != expected_epoch
                || !Arc::ptr_eq(&entry.materialization_claim_state, expected_claim_state)
            {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "missing-live materialization for session {session_id} lost its exact runtime epoch or claim slot"
                    ),
                });
            }
            {
                let claim = entry
                    .materialization_claim_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !claim.exact_claim_is(
                    materialization_claim_id,
                    &[crate::RuntimeActorMaterializationClaimPhase::Prepared],
                ) {
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "missing-live materialization for session {session_id} no longer owns its exact prepared claim"
                        ),
                    });
                }
            }
            if let Some(error) = entry.dsl_mutation_blocked_by_unregister(session_id) {
                return Err(error);
            }
            {
                let authority = entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let state = authority.state();
                let expected_session_id = dsl::SessionId::from_domain(session_id);
                if state.session_id.as_ref() != Some(&expected_session_id)
                    || !matches!(
                        state.lifecycle_phase,
                        dsl::MeerkatPhase::Idle | dsl::MeerkatPhase::Attached
                    )
                    || !matches!(
                        state.registration_phase,
                        dsl::RegistrationPhase::Queuing | dsl::RegistrationPhase::Active
                    )
                    || state.current_run_id.is_some()
                    || state.runtime_stop_deferred
                {
                    return Err(RuntimeDriverError::NotReady {
                        state: dsl_authority::runtime_phase_from_authority(&authority),
                    });
                }
            }
            if entry.runtime_stop_cleanup_coordinator.is_some() {
                // A completed exact stop receipt has no live owner and may be
                // retired. Pending, failed, stale, or attachment-owned cleanup
                // remains fail-closed inside this exact helper.
                entry.retire_completed_runtime_stop_after_revival(session_id)?;
            }
            if !matches!(entry.attachment_slot, RuntimeLoopAttachmentSlot::Empty)
                || entry.runtime_loop_teardown.is_some()
                || entry.runtime_stop_cleanup_coordinator.is_some()
                || entry.unregister_coordinator.is_some()
                || entry.pending_unregister_finalization.is_some()
                || entry.provisional_materialization_claim_id.is_some()
                || entry.post_stop_cleanup_handle.is_some()
                    != entry.post_stop_cleanup_attachment_id.is_some()
                || entry
                    .post_stop_cleanup_attachment_id
                    .is_some_and(|_| !entry.post_stop_cleanup_complete)
            {
                return Err(RuntimeDriverError::RuntimeStopInProgress {
                    runtime_id: entry.runtime_id.clone(),
                });
            }
            (
                Arc::clone(&entry.driver),
                Arc::clone(&entry.dsl_authority),
                entry.quiescence.clone(),
                Arc::clone(&entry.pending_revival_lifecycle_persist),
            )
        };

        // M is retained by the caller. Take the driver projection lock before
        // the synchronous DSL authority lock, matching the established
        // projection-realization ordering. There are no await points after
        // authority changes, so cancellation cannot expose a half-normalized
        // binding tuple.
        let mut driver_guard = driver.lock().await;
        let mut authority = dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let previous_snapshot = authority.snapshot();
        let normalize_result = (|| -> Result<(), RuntimeDriverError> {
            let state = authority.state();
            let expected_session_id = dsl::SessionId::from_domain(session_id);
            let admissible_shape = state.session_id.as_ref() == Some(&expected_session_id)
                && matches!(
                    state.lifecycle_phase,
                    dsl::MeerkatPhase::Idle | dsl::MeerkatPhase::Attached
                )
                && matches!(
                    state.registration_phase,
                    dsl::RegistrationPhase::Queuing | dsl::RegistrationPhase::Active
                )
                && state.current_run_id.is_none()
                && !state.runtime_stop_deferred;
            if !admissible_shape {
                return Err(RuntimeDriverError::NotReady {
                    state: dsl_authority::runtime_phase_from_authority(&authority),
                });
            }

            let exited = Self::stage_runtime_owner_dsl_transition_on_locked_authority(
                &mut authority,
                &quiescence,
                crate::meerkat_machine_types::MeerkatMachineFieldlessRuntimeInternalInput::RuntimeExecutorExited,
            )
            .map_err(RuntimeDriverError::Internal)?;
            if exited.has_routed_signal_effect() {
                return Err(RuntimeDriverError::Internal(
                    "missing-live executor-exit observation unexpectedly emitted a routed signal"
                        .into(),
                ));
            }
            let readmitted = Self::stage_dsl_transition_on_locked_authority(
                &mut authority,
                &quiescence,
                dsl::MeerkatMachineInput::RegisterSession {
                    session_id: expected_session_id,
                    // Re-admission is a registration, so it restates the
                    // entry's epoch. It is the same epoch by construction (the
                    // exact-epoch check above proved this call still owns this
                    // entry), which makes the machine's idempotent arm the
                    // verdict rather than its epoch-conflict arm.
                    runtime_epoch_id: Some(dsl::RuntimeEpochId::from_domain(expected_epoch)),
                    initial_run_start_holds: self.registration_run_start_holds(session_id),
                },
                "MissingLiveMaterializationReadmit",
            )
            .map_err(RuntimeDriverError::Internal)?;
            if readmitted.has_routed_signal_effect() {
                return Err(RuntimeDriverError::Internal(
                    "missing-live same-session readmission unexpectedly emitted a routed signal"
                        .into(),
                ));
            }

            let repaired = authority.state();
            // The PLACEMENT triple must be cleared; the entry epoch must be
            // RETAINED and equal to this entry's epoch. Requiring an absent
            // epoch here (as this check did through 0.8.22) encoded the epoch as
            // a placement fact: normalization would then have to leave a live
            // registered entry epochless, which is precisely the state in which
            // durable compaction persistence can never be authorized again.
            if repaired.lifecycle_phase != dsl::MeerkatPhase::Idle
                || repaired.registration_phase != dsl::RegistrationPhase::Queuing
                || repaired.current_run_id.is_some()
                || repaired.runtime_stop_deferred
                || repaired.active_runtime_id.is_some()
                || repaired.active_fence_token.is_some()
                || repaired.active_runtime_generation.is_some()
                || repaired.active_runtime_epoch_id.as_ref()
                    != Some(&dsl::RuntimeEpochId::from_domain(expected_epoch))
            {
                return Err(RuntimeDriverError::Internal(
                    "missing-live normalization did not produce an unplaced Idle/Queuing authority \
                     retaining the entry runtime epoch"
                        .into(),
                ));
            }
            Ok(())
        })();
        if let Err(error) = normalize_result {
            crate::session_quiescence::doors::counted_restore_snapshot(
                &mut authority,
                &quiescence,
                previous_snapshot,
            );
            return Err(error);
        }

        // No driver ledger or queue mutation occurs: only mirror the repaired
        // coarse phase and bind the next exact attachment commit to durable
        // lifecycle publication.
        driver_guard.set_control_projection(RuntimeState::Idle, None, None);
        pending_lifecycle_persist.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    pub(super) async fn ensure_session_with_executor_inner(
        self: &Arc<Self>,
        session_id: SessionId,
        executor: Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    ) -> Result<(), RuntimeDriverError> {
        match self
            .ensure_session_with_executor_factory_inner(session_id, None, false, move |_| executor)
            .await?
        {
            EnsureRuntimeExecutorAttachment::Existing(_) => Ok(()),
            EnsureRuntimeExecutorAttachment::Pending(pending) => pending.commit().await.map(|_| ()),
        }
    }

    async fn ensure_session_with_executor_factory_inner<F>(
        self: &Arc<Self>,
        session_id: SessionId,
        expected_materialization_claim: Option<
            super::RuntimeExecutorAttachmentMaterializationClaim,
        >,
        turn_finalization_boundary_already_held: bool,
        executor_factory: F,
    ) -> Result<EnsureRuntimeExecutorAttachment, RuntimeDriverError>
    where
        F: FnOnce(
            RuntimeExecutorAttachmentWitness,
        ) -> Box<dyn meerkat_core::lifecycle::CoreExecutor>,
    {
        // Acquire the cancellation-safe dispatcher before this saga claims or
        // publishes any attachment authority. A transient runtime-build
        // failure therefore leaves the machine untouched and remains
        // retryable by the next caller.
        let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()?;

        enum ExistingExecutorClaim {
            AlreadyClaimed(RuntimeExecutorAttachmentWitness),
            Blocked(RuntimeDriverError),
            Rejected(String),
            JoinUnregister {
                registration: RuntimeSessionRegistrationWitness,
            },
            /// This exact registration lost durable authority and its runtime
            /// loop has already handed its executor back, so registration can
            /// mint the cold reload the degraded shell demands but cannot
            /// perform itself.
            ColdReloadDegradedRegistration {
                witness: RuntimeSessionRegistrationWitness,
            },
            Claimed {
                gate: SessionMutationGate,
                driver: SharedDriver,
                completions: SharedCompletionRegistry,
                ops_lifecycle: Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
                epoch_id: meerkat_core::RuntimeEpochId,
                dsl_authority: Arc<std::sync::Mutex<dsl::MeerkatMachineAuthority>>,
                // The claimed entry's quiescence counter (it belongs to
                // `dsl_authority`).
                quiescence: crate::session_quiescence::SessionQuiescenceCounter,
                staged: Box<StagedSessionDslInput>,
                repaired_dead_attachment: bool,
                _gate_guard: crate::tokio::sync::OwnedMutexGuard<()>,
            },
        }

        // One registration call mints at most one cold reload. A successor
        // that is itself already degraded is a fresh durable fault, not this
        // caller's to keep re-disposing, so the second observation reports the
        // degradation instead of looping.
        let mut minted_cold_reload = false;
        let (
            driver,
            completions,
            ops_lifecycle,
            epoch_id,
            dsl_authority,
            quiescence,
            staged_registration,
            repaired_dead_attachment,
            registration_gate,
            _gate_guard,
        ) = 'settle_unregister: loop {
            // The cold executor path bypasses register_session_inner, so it
            // must own the same stable absent-entry transaction slot through
            // durable recovery and session-map publication. If this exact
            // registration is already unregistering, release T + M and join
            // its canonical settlement before restarting this full claim
            // transaction with the still-unconsumed executor factory.
            let registration_transaction_guard = self
                .lock_session_registration_transaction(&session_id)
                .await;
            let existing = loop {
                if let Some(gate) = self.session_mutation_gate(&session_id).await {
                    let gate_guard = self
                        .lock_live_session_mutation_gate(&session_id, &gate)
                        .await
                        .map_err(degraded_gate_wait_refusal)?;
                    let mut sessions = self.sessions.write().await;
                    let Some(entry) = sessions.get_mut(&session_id) else {
                        continue;
                    };
                    if !entry.mutation_gate.same_gate(&gate) {
                        continue;
                    }
                    // A predecessor settlement's internal registration is
                    // never claimed for an executor, degraded or not: decided
                    // before any unregister join or degraded reload.
                    if entry.is_predecessor_settlement() {
                        break ExistingExecutorClaim::Blocked(
                            RuntimeDriverError::UnregisterInProgress {
                                runtime_id: entry.runtime_id.clone(),
                            },
                        );
                    }
                    let unregister_settlement_required = entry
                        .dsl_authority
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .state()
                        .registration_phase
                        == crate::meerkat_machine::dsl::RegistrationPhase::Draining
                        || entry.unregister_coordinator.is_some()
                        || entry.pending_unregister_finalization.is_some()
                        || entry.handle_teardown_gate.is_closed();
                    // An unregister owns the registration while its
                    // coordinator runs or its finalization is pending. A
                    // draining phase or a closed handle teardown gate alone
                    // names no owner: a reload that failed has closed the
                    // gate, and an unregister that was refused can leave the
                    // phase draining in memory. A degraded registration in
                    // that state is not sent to an unregister, which would be
                    // started here, refused, and asked for again by every
                    // later call. It takes the degraded arm below, as it did
                    // before the failed attempt. The reload that arm mints
                    // refuses on the same two owners (and on a stop cleanup
                    // still running), so registration joins an unregister
                    // exactly where the reload would not take the entry. The
                    // store still decides, since a reload that reads a
                    // draining registration from it refuses.
                    let unregister_owns_the_registration = entry.unregister_coordinator.is_some()
                        || entry.pending_unregister_finalization.is_some();
                    let degraded_without_an_unregister_owner = !unregister_owns_the_registration
                        && entry.require_durability_ready().is_err();
                    if unregister_settlement_required && !degraded_without_an_unregister_owner {
                        if expected_materialization_claim.is_some() {
                            break ExistingExecutorClaim::Blocked(
                                RuntimeDriverError::StaleAuthority {
                                    reason: format!(
                                        "session {session_id} began unregister settlement before its exact actor-materialization claim could attach an executor"
                                    ),
                                },
                            );
                        }
                        break ExistingExecutorClaim::JoinUnregister {
                            registration: self.registration_for_entry(&session_id, entry),
                        };
                    }
                    if let Err(required) = entry.require_durability_ready() {
                        // The degraded shell demands a registration-authorized
                        // cold reload that it has no capability to mint. This
                        // IS registration, and disposal already returns its
                        // outcome as the typed
                        // `ReloadRequiredRegistrationDisposition`, so route
                        // through that owned path rather than reporting the
                        // demand back to a caller who cannot satisfy it. Only
                        // the mob retire ladder used to do this, which made one
                        // durable fact mean "recoverable" or "permanently
                        // unusable" purely by who owned the caller.
                        //
                        // Two states are still refused rather than rerouted.
                        // A runtime loop that has not yet handed its
                        // executor back would make this caller wait for the
                        // loop's exit: the reload-required discard no longer
                        // parks on such a loop (it hands off the session's
                        // degraded settlement, which detaches the loop and
                        // hard-cancels its exact current run), but
                        // registration answers at once instead of waiting
                        // for that settlement. The typed refusal leaves the
                        // reload to the caller, and a registration retried
                        // once the loop handed its executor back reloads
                        // here. A handoff mid-claim by another cleanup owner
                        // is not this caller's to consume.
                        // A registration no runtime loop holds has no
                        // executor to hand back: its disposal takes the
                        // mutation fence itself.
                        let degraded_loop_released_its_executor = entry
                            .runtime_loop_teardown
                            .as_ref()
                            .is_some_and(|slot| slot.exit_handoff_is_settled())
                            || entry.no_runtime_loop_holds_mutation_fence();
                        // A claim-bound caller is not the registration owner
                        // here: it arrived holding an actor-materialization
                        // claim that disposal would clear underneath it. That
                        // caller keeps the unchanged refusal and retries
                        // through its own owner.
                        let caller_owns_the_whole_registration =
                            expected_materialization_claim.is_none();
                        // Registration can name no operation to retain, so it
                        // enters disposal with no preservation request. A
                        // non-terminal operation persists only on its terminal
                        // transition and may therefore exist solely in this
                        // process registry, where only an operation-aware
                        // owner (the mob retire ladder, which passes an
                        // OperationRetentionRequest) knows what to carry
                        // across. Recovering here would trade a recoverable
                        // brick for a silently dropped operation identity, so
                        // a registration holding live operations keeps the
                        // unchanged refusal and waits for that owner. An
                        // unreadable registry refuses for the same reason.
                        let discarding_this_shell_loses_no_operation = entry
                            .ops_lifecycle
                            .diagnostic_snapshot()
                            .is_ok_and(|snapshot| snapshot.active_count == 0);
                        if minted_cold_reload
                            || !degraded_loop_released_its_executor
                            || !caller_owns_the_whole_registration
                            || !discarding_this_shell_loses_no_operation
                        {
                            break ExistingExecutorClaim::Blocked(
                                RuntimeDriverError::RecoveryRepairBlocked {
                                    evidence_digest: None,
                                    reason: required.to_string(),
                                },
                            );
                        }
                        break ExistingExecutorClaim::ColdReloadDegradedRegistration {
                            witness: RuntimeSessionRegistrationWitness::new(
                                Arc::downgrade(&self.shared),
                                session_id.clone(),
                                entry.epoch_id.clone(),
                                entry.mutation_gate.downgrade(),
                            ),
                        };
                    }
                    if let Some(error) = entry.registration_blocked_by_unregister(&session_id) {
                        break ExistingExecutorClaim::Blocked(error);
                    }
                    let materialization_rejection = {
                        let state = entry
                            .materialization_claim_state
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        match expected_materialization_claim.as_ref() {
                        Some(expected)
                            if entry.epoch_id == expected.epoch_id
                                && Arc::ptr_eq(
                                    &entry.materialization_claim_state,
                                    &expected.claim_state,
                                )
                                && state.exact_claim_is(
                                    expected.claim_id,
                                    &[crate::RuntimeActorMaterializationClaimPhase::ActorMaterializedPendingCommit],
                                ) => None,
                        Some(_) => Some(RuntimeDriverError::StaleAuthority {
                            reason: format!(
                                "session {session_id} no longer owns the exact actor-materialization claim required for executor attachment"
                            ),
                        }),
                        None
                            if state.current.is_none()
                                && matches!(
                                    state.phase,
                                    crate::RuntimeActorMaterializationClaimPhase::Vacant
                                        | crate::RuntimeActorMaterializationClaimPhase::RetainedActor
                                ) => None,
                        None => Some(RuntimeDriverError::ValidationFailed {
                            reason: format!(
                                "session {session_id} has an outstanding actor-materialization claim; attach through PreparedSessionMaterialization"
                            ),
                        }),
                    }
                    };
                    if let Some(error) = materialization_rejection {
                        break ExistingExecutorClaim::Blocked(error);
                    }
                    let repaired_dead_attachment = entry.clear_dead_attachment();
                    let repaired_deferred_stop =
                        repaired_dead_attachment && entry.generated_stop_deferred();
                    if repaired_dead_attachment
                        && !repaired_deferred_stop
                        && let Err(reason) = entry.stage_generated_executor_exit_observation()
                    {
                        break ExistingExecutorClaim::Rejected(reason);
                    }
                    if entry.generated_executor_registration_active() && !repaired_deferred_stop {
                        match &entry.attachment_slot {
                            RuntimeLoopAttachmentSlot::Attached(attachment)
                                if entry.attachment_is_live() =>
                            {
                                // Reusing the committed attachment hands the
                                // registration to this caller.
                                entry.stamp_adoption(self.next_registration_use());
                                break ExistingExecutorClaim::AlreadyClaimed(
                                    RuntimeExecutorAttachmentWitness::new(
                                        Arc::downgrade(&self.shared),
                                        session_id.clone(),
                                        entry.epoch_id.clone(),
                                        attachment.id,
                                    ),
                                );
                            }
                            RuntimeLoopAttachmentSlot::Pending(_) => {
                                break ExistingExecutorClaim::Blocked(
                                    RuntimeDriverError::RuntimeStopInProgress {
                                        runtime_id: entry.runtime_id.clone(),
                                    },
                                );
                            }
                            RuntimeLoopAttachmentSlot::Attached(_) => {
                                break ExistingExecutorClaim::Rejected(format!(
                                    "session {session_id} retains a dead executor attachment after repair"
                                ));
                            }
                            RuntimeLoopAttachmentSlot::Empty => {
                                break ExistingExecutorClaim::Rejected(format!(
                                    "session {session_id} has an active executor registration without an exact attachment"
                                ));
                            }
                        }
                    }
                    if entry.has_live_attachment() {
                        match entry.stage_generated_executor_registration_claim(&session_id) {
                            Ok(_) => {
                                break ExistingExecutorClaim::Rejected(format!(
                                    "session {session_id} granted a second executor claim over a live attachment"
                                ));
                            }
                            Err(reason) => break ExistingExecutorClaim::Rejected(reason),
                        }
                    }
                    match entry.stage_generated_executor_registration_claim(&session_id) {
                        Ok(staged) => {
                            // An executor claim adopts the registration in
                            // place: same witness, a new user.
                            entry.stamp_adoption(self.next_registration_use());
                            break ExistingExecutorClaim::Claimed {
                                gate,
                                driver: entry.driver.clone(),
                                completions: entry.completions.clone(),
                                ops_lifecycle: entry.ops_lifecycle.clone(),
                                epoch_id: entry.epoch_id.clone(),
                                dsl_authority: Arc::clone(&entry.dsl_authority),
                                quiescence: entry.quiescence.clone(),
                                staged: Box::new(staged),
                                repaired_dead_attachment,
                                _gate_guard: gate_guard,
                            };
                        }
                        Err(reason) => break ExistingExecutorClaim::Rejected(reason),
                    }
                }

                if expected_materialization_claim.is_some() {
                    break ExistingExecutorClaim::Blocked(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "session {session_id} lost the registration owned by its actor-materialization claim"
                        ),
                    });
                }

                // #1813: no registration (and no durable recovery for one)
                // without this runtime owner's hosting claim.
                let hosting_claim = self.grant_registration_hosting(&session_id)?;
                let runtime_id = Self::logical_runtime_id(&session_id);
                // The registration is built from the store: the handle it
                // writes through is asked for first.
                let registration_store = match self
                    .open_registration_store(&session_id, &runtime_id)
                    .await
                {
                    Ok(registration_store) => registration_store,
                    Err(err) => {
                        tracing::error!(
                            %session_id,
                            error = %err,
                            "failed to open the store's writer generation during executor registration"
                        );
                        return Err(err);
                    }
                };
                // Recover ops state OUTSIDE the sessions lock, and BEFORE the
                // authority: the entry's runtime epoch is a registration fact,
                // so registration must already know it.
                let (recovered_ops, recovered_epoch, recovered_cursors) = match self
                    .ops_state_for_registration(&session_id, &runtime_id, &registration_store)
                    .await
                {
                    Ok(recovered) => recovered,
                    Err(err) => {
                        tracing::error!(
                            %session_id,
                            error = %err,
                            "failed to recover ops lifecycle during executor registration"
                        );
                        return Err(err);
                    }
                };
                let recovery = match self
                    .runtime_authority_for_registration(
                        &runtime_id,
                        &session_id,
                        &recovered_epoch,
                        None,
                        &registration_store,
                    )
                    .await
                {
                    Ok(recovery) => recovery,
                    Err(err) => {
                        tracing::error!(
                            %session_id,
                            error = %err,
                            "failed to load durable runtime state during executor registration"
                        );
                        return Err(err);
                    }
                };
                let recovered_teardown_observations = Arc::new(
                    UnregisterTeardownMechanicalObservations::from_durable_process_recovery(
                        recovery.unregister_progress.as_ref(),
                    ),
                );
                // Seed the driver's initial phase from the recovered DSL authority
                // uniformly. Durable unregister progress is replayed exactly once
                // by persistent input recovery after ordinary input reconstruction;
                // the authority is the owner and the driver projection mirrors it,
                // never the raw observation.
                let initial_runtime_state =
                    super::dsl_authority::runtime_phase_from_authority(&recovery.authority);
                let dsl_authority = Arc::new(std::sync::Mutex::new(recovery.authority));
                // The entry's quiescence counter is created with its authority
                // and handed to everything that authority is handed to.
                let quiescence = crate::session_quiescence::SessionQuiescenceCounter::new();
                recovered_ops.bind_session_quiescence_counter(quiescence.clone());
                let (durability_health, rehydration_authority) = if self.store.is_some() {
                    let (health, rehydration) =
                        super::durability_health::begin_registration_cold_install();
                    (Some(health), Some(rehydration))
                } else {
                    (None, None)
                };
                let mut recovered_entry = self.make_driver(
                    runtime_id.clone(),
                    Arc::clone(&dsl_authority),
                    quiescence.clone(),
                    initial_runtime_state,
                    durability_health.clone(),
                    &registration_store,
                )?;
                recovered_entry.set_consent_hosting(hosting_claim.clone());
                // As in the prepared registration: a run the durable session
                // left open keeps its inputs bound.
                let resumable_run = match &recovered_entry {
                    super::driver::DriverEntry::Persistent(_) => {
                        self.observe_resumable_run_for_registration(&session_id)
                            .await?
                    }
                    super::driver::DriverEntry::Ephemeral(_) => None,
                };
                let recover_result = match &mut recovered_entry {
                    super::driver::DriverEntry::Ephemeral(driver) => {
                        crate::traits::RuntimeDriver::recover(driver).await
                    }
                    super::driver::DriverEntry::Persistent(driver) => {
                        driver
                            .recover_inputs_after_runtime_authority(
                                recovery.unregister_progress.as_ref(),
                                resumable_run.as_ref(),
                            )
                            .await
                    }
                };
                if let Err(err) = recover_result {
                    tracing::error!(
                        %session_id,
                        error = %err,
                        "failed to recover runtime driver during registration"
                    );
                    return Err(err);
                }
                let owner_loss = self.reserve_consent_owner_loss(&hosting_claim)?;
                let mutation_gate = SessionMutationGate::new(durability_health.clone());
                let gate_guard = mutation_gate
                    .lock_settled(SettledGateWait::PreInstall)
                    .await;
                let mut sessions = self.sessions.write().await;
                if sessions.contains_key(&session_id) {
                    continue;
                }

                let control_projection = recovered_entry.control_projection_handle();
                let run_start_window = recovered_entry.run_start_window_handle();
                let driver = Arc::new(Mutex::new(recovered_entry));
                let completions = Arc::new(Mutex::new(
                    self.scoped_completion_registry(&session_id, Arc::clone(&dsl_authority)),
                ));
                let tool_visibility_owner = Arc::new(MachineToolVisibilityOwner::new());
                // Bind the DSL authority before the entry is inserted — any
                // subsequent staging trait call must see the bound authority.
                tool_visibility_owner.bind_dsl_authority(Arc::clone(&dsl_authority));
                tool_visibility_owner.bind_durability_health(durability_health.clone());
                if let Some(rehydration_authority) = rehydration_authority {
                    rehydration_authority.mark_ready().map_err(|required| {
                        RuntimeDriverError::RecoveryRepairBlocked {
                            evidence_digest: None,
                            reason: required.to_string(),
                        }
                    })?;
                }
                // The winning publication completes the lineage's owner-loss
                // settlement.
                let owner_loss_proof =
                    owner_loss.map(meerkat_core::session_hosting::OwnerLossReservation::complete);
                sessions.insert(
                    session_id.clone(),
                    RuntimeSessionEntry {
                        registration_use: std::sync::atomic::AtomicU64::new(
                            self.next_registration_use(),
                        ),
                        agent_binding: super::agent_mandate::SessionAgentBinding::default(),
                        tool_surface_gate: meerkat_core::ToolSurfaceGateSlot::default(),
                        resumed_run_admission: Default::default(),
                        mcp_observation: meerkat_core::McpObservationSlot::default(),
                        legacy_host_trust_noted: std::sync::atomic::AtomicBool::new(false),
                        runtime_id,
                        _hosting_claim: hosting_claim,
                        owner_loss_proof,
                        mechanical_registration: None,
                        mutation_gate: mutation_gate.clone(),
                        durability_health: durability_health.clone(),
                        #[cfg(feature = "live")]
                        live_lifecycle_gate: Arc::new(Mutex::new(())),
                        supervisor_rotation_task: Arc::new(SupervisorRotationTaskSlot::new()),
                        control_projection,
                        run_start_window,
                        driver: driver.clone(),
                        ops_lifecycle: recovered_ops.clone(),
                        registration_store,
                        ops_lifecycle_persistence_worker: None,
                        epoch_id: recovered_epoch,
                        handle_teardown_gate: crate::handles::HandleTeardownGate::open(),
                        materialization_claim_state: Arc::new(std::sync::Mutex::new(
                            crate::RuntimeActorMaterializationClaimState::new(false),
                        )),
                        cursor_state: recovered_cursors,
                        post_commit_hooks: Arc::new(meerkat_core::PostCommitHookDispatcher::new(
                            session_id.clone(),
                        )),
                        completions: completions.clone(),
                        tool_visibility_owner,
                        canonical_runtime_bindings: None,
                        attachment_slot: RuntimeLoopAttachmentSlot::Empty,
                        runtime_loop_teardown: None,
                        unregister_coordinator: None,
                        runtime_stop_cleanup_coordinator: None,
                        reload_required_discard_coordinator: None,
                        pending_revival_lifecycle_persist: Arc::new(
                            std::sync::atomic::AtomicBool::new(false),
                        ),
                        interrupted_tool_notices: Arc::default(),
                        pending_unregister_finalization: None,
                        unregister_teardown_observations: recovered_teardown_observations,
                        publication_handle: None,
                        post_stop_cleanup_handle: None,
                        post_stop_cleanup_attachment_id: None,
                        post_stop_cleanup_complete: false,
                        post_stop_cleanup_gate: Arc::new(Mutex::new(())),
                        provisional_interrupt_handle: None,
                        pending_user_interrupt_dispatch: None,
                        provisional_materialization_claim_id: None,
                        dsl_authority: Arc::clone(&dsl_authority),
                        drain_in_flight: crate::session_quiescence::SessionDrainInFlightMarker::new(
                            quiescence.clone(),
                        ),
                        live_opens_admitted:
                            crate::session_quiescence::SessionLiveOpensAdmitted::new(),
                        quiescence: quiescence.clone(),
                        dsl_commits: Arc::new(crate::tokio::sync::watch::Sender::new(0)),
                        drain_slot: CommsDrainSlot::new(),
                        composition_signal_dispatcher: None,
                        composition_materialization_claim_id: None,
                    },
                );
                let Some(entry) = sessions.get_mut(&session_id) else {
                    return Err(RuntimeDriverError::Internal(format!(
                        "session {session_id} missing after executor recovery insert"
                    )));
                };
                let cold_recovered_unregister_settlement_required = entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .state()
                    .registration_phase
                    == crate::meerkat_machine::dsl::RegistrationPhase::Draining
                    || entry.pending_unregister_finalization.is_some()
                    || entry.handle_teardown_gate.is_closed();
                if cold_recovered_unregister_settlement_required {
                    break ExistingExecutorClaim::JoinUnregister {
                        registration: self.registration_for_entry(&session_id, entry),
                    };
                }
                match entry.stage_generated_executor_registration_claim(&session_id) {
                    Ok(staged) => {
                        // The entry was inserted above with a fresh use under
                        // this same write guard, so no reader can tell this
                        // stamp from that one; it keeps every claim stamping
                        // if the insert and the claim are ever split.
                        entry.stamp_adoption(self.next_registration_use());
                        break ExistingExecutorClaim::Claimed {
                            gate: mutation_gate,
                            driver,
                            completions,
                            ops_lifecycle: recovered_ops,
                            epoch_id: entry.epoch_id.clone(),
                            dsl_authority,
                            quiescence,
                            staged: Box::new(staged),
                            repaired_dead_attachment: false,
                            _gate_guard: gate_guard,
                        };
                    }
                    Err(reason) => {
                        if let Some(removed) = sessions.remove(&session_id) {
                            removed.notify_registration_removed();
                            // The session is no longer served here.
                            self.tool_grant_deadlines.disarm(&session_id);
                        }
                        break ExistingExecutorClaim::Rejected(reason);
                    }
                }
            };
            // Consent owner loss: still under the registration transaction
            // and outside the session table lock, an accepted reuse of the
            // registration (its live attachment, or a new executor claim on
            // it) first finishes the settlement its claim lineage still owes.
            // A fresh publication above already settled before it published.
            if matches!(
                existing,
                ExistingExecutorClaim::AlreadyClaimed(_) | ExistingExecutorClaim::Claimed { .. }
            ) && let Err(error) = self
                .finish_consent_owner_loss_under_transaction(&session_id)
                .await
            {
                drop(existing);
                drop(registration_transaction_guard);
                return Err(error);
            }
            drop(registration_transaction_guard);

            match existing {
                ExistingExecutorClaim::AlreadyClaimed(witness) => {
                    return Ok(EnsureRuntimeExecutorAttachment::Existing(witness));
                }
                ExistingExecutorClaim::Blocked(error) => return Err(error),
                ExistingExecutorClaim::Rejected(reason) => {
                    tracing::warn!(
                        %session_id,
                        error = %reason,
                        "generated MeerkatMachine rejected executor registration"
                    );
                    // Stage-first classification: a claim rejected on a
                    // Destroyed binding surfaces as terminal `Destroyed`
                    // truth.
                    return Err(self
                        .classify_session_dsl_rejection(&session_id, reason)
                        .await);
                }
                ExistingExecutorClaim::ColdReloadDegradedRegistration { witness } => {
                    // T and M are both released above, exactly as the
                    // JoinUnregister arm requires, before entering a saga that
                    // takes the stable registration transaction itself. The
                    // executor factory is still unconsumed, so the reclaim
                    // below re-runs this full transaction against whatever
                    // registration disposal published. A stale witness is an
                    // idempotent `NotCurrent` and can never remove a
                    // same-SessionId successor.
                    minted_cold_reload = true;
                    let disposition = self
                        .recover_or_discard_reload_required_registration_if_current(&witness)
                        .await?;
                    tracing::info!(
                        %session_id,
                        ?disposition,
                        "executor registration minted the cold reload a durability-degraded \
                         registration required"
                    );
                    continue 'settle_unregister;
                }
                ExistingExecutorClaim::JoinUnregister { registration } => {
                    self.join_or_start_unregister_teardown_with_admission(
                        &session_id,
                        Some(registration.epoch_id()),
                        UnregisterTeardownCaller::ObservedRegistration(&registration),
                        UnregisterTeardownAdmission::AnyCurrentRegistration,
                        None,
                        UnregisterTeardownWait::UntilTerminal,
                    )
                    .await?;
                    continue 'settle_unregister;
                }
                ExistingExecutorClaim::Claimed {
                    gate,
                    driver,
                    completions,
                    ops_lifecycle,
                    epoch_id,
                    dsl_authority,
                    quiescence,
                    staged,
                    repaired_dead_attachment,
                    _gate_guard,
                } => {
                    break 'settle_unregister (
                        driver,
                        completions,
                        ops_lifecycle,
                        epoch_id,
                        dsl_authority,
                        quiescence,
                        staged,
                        repaired_dead_attachment,
                        gate,
                        _gate_guard,
                    );
                }
            }
        };

        let pending_revival_lifecycle_persist = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(&session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            if entry.epoch_id != epoch_id
                || !entry.mutation_gate.same_gate(&registration_gate)
                || !Arc::ptr_eq(&entry.dsl_authority, &dsl_authority)
                || !Arc::ptr_eq(&entry.driver, &driver)
            {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "session {session_id} changed before its exact executor attachment could inherit missing-live persistence"
                    ),
                });
            }
            entry
                .pending_revival_lifecycle_persist
                .load(std::sync::atomic::Ordering::Acquire)
        };
        let attachment_id = RuntimeLoopAttachmentId::new();
        let witness = RuntimeExecutorAttachmentWitness::new(
            Arc::downgrade(&self.shared),
            session_id.clone(),
            epoch_id,
            attachment_id,
        );
        let persist_lifecycle_on_commit =
            staged_registration.revived_stopped_session() || pending_revival_lifecycle_persist;
        let prepublish = async {
            // Panic boundary (see `crate::panic_boundary` for the 2026-07-29
            // incident WHY): this factory runs the surface's agent/session
            // build on the provisioning path — a swallowed payload here left
            // a re-provision loop burning at 99% CPU with nothing in any log.
            let executor = crate::panic_boundary::run_boundary_guarded(
                &self.boundary_panic_log_gate,
                "executor-factory",
                &session_id,
                |detail| {
                    format!(
                        "executor factory panicked while attaching session {session_id}: {detail}"
                    )
                },
                || executor_factory(witness.clone()),
            )?;
            let machine_managed_post_stop_unregister =
                executor.machine_managed_post_stop_unregister();
            let post_stop_cleanup_handle = if machine_managed_post_stop_unregister {
                let handle = executor.post_stop_cleanup_handle().ok_or_else(|| {
                    RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "machine-managed post-stop unregister for session {session_id} requires a cloneable cleanup handle"
                        ),
                    }
                })?;
                if self.store.is_some()
                    && handle.durability_reload_cleanup_capability()
                        != meerkat_core::lifecycle::core_executor::CoreDurabilityReloadCleanupCapability::ProcessLocalNonTerminal
                {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "persistent machine-managed executor for session {session_id} requires explicit non-terminal durability-reload cleanup capability"
                        ),
                    });
                }
                if self.store.is_some() {
                    handle
                        .prepare_durability_reload_cleanup()
                        .await
                        .map_err(|error| RuntimeDriverError::ValidationFailed {
                            reason: format!(
                                "persistent machine-managed executor for session {session_id} could not bind exact durability-reload cleanup authority: {error}"
                            ),
                        })?;
                }
                Some(handle)
            } else {
                None
            };

            // The commit outcome deadline is read here, once, before any
            // boundary commit of this loop can hold the driver lock: the
            // loop's deadline path takes neither the driver lock nor M.
            let (should_wake, commit_deadline) = {
                let mut driver_guard = driver.lock().await;
                driver_guard.sync_control_projection_from_dsl_authority();
                if repaired_dead_attachment {
                    tracing::warn!(
                        %session_id,
                        "runtime driver registration was repaired by generated executor authority; publishing attachment"
                    );
                }
                // A run marked resumable wakes the loop at commit too, so it
                // resumes without waiting for new input.
                (
                    !driver_guard.as_driver().active_input_ids().is_empty()
                        || driver_guard.resumable_run_id().is_some(),
                    driver_guard.runtime_loop_commit_deadline(),
                )
            };
            #[cfg(any(test, feature = "test-support"))]
            let commit_deadline = commit_deadline
                .map(|commit_deadline| self.runtime_commit_deadline_for_test(commit_deadline));

            // Wire persistence before startup recovery. Lifecycle revival is
            // deliberately persisted only by the later exact commit: a failed
            // pre-publish attempt must not leave durable Attached truth behind.
            if self.store.is_some() {
                let (persist_tx, persist_rx) = crate::tokio::sync::mpsc::unbounded_channel::<
                    crate::ops_lifecycle::OpsLifecyclePersistenceRequest,
                >();
                let (entry_epoch_id, entry_cursor, runtime_id, registration_store) = {
                    let sessions = self.sessions.read().await;
                    let entry = sessions.get(&session_id).ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "session {session_id} disappeared before ops persistence wiring"
                        ))
                    })?;
                    (
                        entry.epoch_id.clone(),
                        Arc::clone(&entry.cursor_state),
                        entry.runtime_id.clone(),
                        entry.registration_store.handle().cloned(),
                    )
                };
                // The worker is started on the handle the registration was
                // built on.
                let registration_store = registration_store.ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "session {session_id} has no store handle for its ops persistence worker"
                    ))
                })?;
                let persistence_worker = spawn_ops_lifecycle_persistence_worker(
                    registration_store,
                    runtime_id,
                    persist_rx,
                    Ok(self.execution_custody.clone()),
                )?;
                let previous_worker = {
                    let mut sessions = self.sessions.write().await;
                    let entry = sessions.get_mut(&session_id).ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "session {session_id} disappeared while installing ops persistence worker"
                        ))
                    })?;
                    entry
                        .ops_lifecycle_persistence_worker
                        .replace(persistence_worker)
                };
                ops_lifecycle.set_persistence_channel(persist_tx, entry_epoch_id, entry_cursor);
                if let Some(previous_worker) = previous_worker {
                    join_ops_lifecycle_persistence_worker(previous_worker).await?;
                }
            }

            let completion_feed = ops_lifecycle.completion_feed_handle();
            let executor: Box<dyn meerkat_core::lifecycle::CoreExecutor> =
                if machine_managed_post_stop_unregister {
                    Box::new(MachineManagedPostStopExecutor {
                        inner: executor,
                        machine: Arc::downgrade(self),
                        session_id: session_id.clone(),
                        attachment_id,
                        post_stop_fence: MachineManagedPostStopFence::AwaitingStop,
                    })
                } else {
                    executor
                };
            let boundary_handle = executor.boundary_handle();
            let interrupt_handle = executor.interrupt_handle();
            let publication_handle = executor.publication_handle();
            let (wake_tx, wake_rx) = mpsc::channel(16);
            let (effect_tx, effect_rx) = mpsc::channel(16);
            let entry_cursor_state = {
                let sessions = self.sessions.read().await;
                sessions
                    .get(&session_id)
                    .map(|entry| Arc::clone(&entry.cursor_state))
            };
            let runtime_loop_task_spawner =
                crate::runtime_loop::RuntimeLoopTaskSpawner::acquire_process_owned()?;
            let mut pending_loop = Some(
                crate::runtime_loop::spawn_runtime_loop_with_completions(
                    runtime_loop_task_spawner,
                    driver.clone(),
                    executor,
                    wake_rx,
                    effect_rx,
                    Some(completions.clone()),
                    Some(completion_feed),
                    Some(
                        Arc::clone(&ops_lifecycle)
                            as Arc<dyn meerkat_core::OpsLifecycleRegistry>,
                    ),
                    entry_cursor_state,
                    Arc::downgrade(self),
                    session_id.clone(),
                    turn_finalization_boundary_already_held,
                    commit_deadline,
                ),
            );
            // Take both startup capabilities before the next await. Dropping
            // either half closes the loop before it can serve work.
            let startup_authority_transfer = pending_loop
                .as_mut()
                .ok_or_else(|| {
                    RuntimeDriverError::Internal("runtime loop handle missing after spawn".into())
                })?
                .take_startup_authority_transfer()?;
            let serving_release = pending_loop
                .as_mut()
                .ok_or_else(|| {
                    RuntimeDriverError::Internal("runtime loop handle missing after spawn".into())
                })?
                .take_serving_release()?;
            let startup = pending_loop
                .as_ref()
                .map(crate::runtime_loop::SpawnedRuntimeLoop::startup_slot)
                .ok_or_else(|| {
                    RuntimeDriverError::Internal("runtime loop startup handle missing".into())
                })?;
            Ok::<_, RuntimeDriverError>((
                pending_loop,
                startup_authority_transfer,
                serving_release,
                startup,
                wake_tx,
                effect_tx,
                boundary_handle,
                interrupt_handle,
                publication_handle,
                post_stop_cleanup_handle,
                machine_managed_post_stop_unregister,
                should_wake,
            ))
        }
        .await;
        let (
            mut pending_loop,
            startup_authority_transfer,
            serving_release,
            startup,
            wake_tx,
            effect_tx,
            boundary_handle,
            interrupt_handle,
            publication_handle,
            post_stop_cleanup_handle,
            machine_managed_post_stop_unregister,
            should_wake,
        ) = match prepublish {
            Ok(prepublish) => prepublish,
            Err(error) => {
                Self::restore_dsl_authority_snapshot(
                    &dsl_authority,
                    &quiescence,
                    staged_registration.previous_snapshot.clone(),
                );
                driver
                    .lock()
                    .await
                    .sync_control_projection_from_dsl_authority();
                return Err(error);
            }
        };

        let published = {
            let mut sessions = self.sessions.write().await;
            match sessions.get_mut(&session_id) {
                None => false,
                Some(entry) => {
                    entry.clear_dead_attachment();
                    if entry.physical_attachment_is_live() {
                        false
                    } else if !entry.mutation_gate.same_gate(&registration_gate)
                        || !Arc::ptr_eq(&entry.dsl_authority, &dsl_authority)
                        || !Arc::ptr_eq(&entry.driver, &driver)
                        || !Arc::ptr_eq(&entry.completions, &completions)
                    {
                        tracing::warn!(
                            %session_id,
                            "runtime session entry changed while wiring executor; aborting stale loop attachment"
                        );
                        false
                    } else {
                        match pending_loop.take() {
                            Some(spawned_loop) => {
                                match entry.attach_runtime_loop(
                                    attachment_id,
                                    wake_tx.clone(),
                                    effect_tx,
                                    serving_release,
                                    boundary_handle,
                                    interrupt_handle,
                                    publication_handle,
                                    post_stop_cleanup_handle,
                                    machine_managed_post_stop_unregister,
                                    expected_materialization_claim.as_ref(),
                                    spawned_loop,
                                ) {
                                    Ok(()) => true,
                                    Err(spawned_loop) => {
                                        pending_loop = Some(spawned_loop);
                                        tracing::warn!(
                                            %session_id,
                                            "runtime materialization began aborting before executor attachment published"
                                        );
                                        false
                                    }
                                }
                            }
                            None => {
                                tracing::error!(
                                    %session_id,
                                    "runtime loop handle missing during attachment publish"
                                );
                                false
                            }
                        }
                    }
                }
            }
        };

        if !published {
            if let Some(spawned_loop) = pending_loop.take() {
                spawned_loop.loop_handle.abort();
            }
            Self::restore_dsl_authority_snapshot(
                &dsl_authority,
                &quiescence,
                staged_registration.previous_snapshot,
            );
            let mut driver_guard = driver.lock().await;
            driver_guard.sync_control_projection_from_dsl_authority();
            return Err(RuntimeDriverError::Internal(format!(
                "runtime session {session_id} refused its exact pending attachment"
            )));
        }

        // Publishing the attachment is not readiness. The exact executor must
        // first reconcile the durable compaction projection outbox, including
        // the authoritative empty observation used to abort pre-commit stages.
        // Transfer the already-owned registration guard only after attachment
        // publication. The loop first acquires its turn boundary, then receives
        // this exact M guard and owns both through startup recovery; the caller
        // no longer waits for a task that is itself blocked trying to reacquire
        // the same gate.
        let startup_result = match startup_authority_transfer.send(Some(_gate_guard)) {
            Ok(()) => startup.wait().await,
            Err(error) => Err(error),
        };
        if let Err(startup_error) = startup_result {
            return match self
                .cleanup_unserved_executor_attachment(
                    &witness,
                    turn_finalization_boundary_already_held,
                )
                .await
            {
                Ok(_) => Err(startup_error),
                Err(cleanup_error) => Err(RuntimeDriverError::Internal(format!(
                    "{startup_error}; additionally failed to unregister the failed runtime-loop startup: {cleanup_error}"
                ))),
            };
        }

        #[cfg(test)]
        {
            let test_gate = self
                .test_pending_attachment_before_regate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((reached, release)) = test_gate {
                let _ = reached.send(());
                let _ = release.await;
            }
        }
        let pending_guard = match self
            .lock_live_session_mutation_gate(&session_id, &registration_gate)
            .await
        {
            Ok(guard) => guard,
            Err(required) => {
                // Another holder keeps M, so the cleanup below, which takes
                // M, refuses as well. Release the parked loop first, without
                // M: otherwise it waits on its serving release until a
                // degraded settlement can take M and detach it, and the
                // reload-required discard waits for it as long.
                self.release_unserved_runtime_loop(&witness, &registration_gate)
                    .await;
                let mut refusal = degraded_gate_wait_refusal(required);
                if let Err(cleanup_error) = self
                    .cleanup_unserved_executor_attachment(
                        &witness,
                        turn_finalization_boundary_already_held,
                    )
                    .await
                    && let RuntimeDriverError::RecoveryRepairBlocked { reason, .. } = &mut refusal
                {
                    *reason = format!(
                        "{reason}; the unserved runtime-loop attachment's cleanup also refused: {cleanup_error}"
                    );
                }
                return Err(refusal);
            }
        };
        // `should_wake` was read before the runtime loop took the registration
        // gate for startup recovery. Input admitted after the loop released it
        // and before `pending_guard` reacquired it found the slot Pending, so
        // it had no wake sender. Re-read the queue now that the gate is held
        // through commit, or that input stays queued until something else
        // wakes the loop (#1482).
        let should_wake = should_wake || {
            let driver_guard = driver.lock().await;
            !driver_guard.as_driver().active_input_ids().is_empty()
                || driver_guard.resumable_run_id().is_some()
        };
        let exact_pending_is_current = {
            let sessions = self.sessions.read().await;
            sessions.get(&session_id).is_some_and(|entry| {
                entry.epoch_id == witness.epoch_id
                    && entry.mutation_gate.same_gate(&registration_gate)
                    && Arc::ptr_eq(&entry.dsl_authority, &dsl_authority)
                    && Arc::ptr_eq(&entry.driver, &driver)
                    && Arc::ptr_eq(&entry.completions, &completions)
                    && matches!(
                        &entry.attachment_slot,
                        RuntimeLoopAttachmentSlot::Pending(attachment)
                            if attachment.id == witness.attachment_id
                                && !attachment.wake_tx.is_closed()
                                && !attachment.effect_tx.is_closed()
                    )
            })
        };
        if !exact_pending_is_current {
            drop(pending_guard);
            let _ = self
                .cleanup_unserved_executor_attachment(
                    &witness,
                    turn_finalization_boundary_already_held,
                )
                .await;
            return Err(RuntimeDriverError::Internal(format!(
                "runtime session {session_id} lost its exact pending attachment after startup"
            )));
        }

        let mut pending = PendingRuntimeExecutorAttachment::new(
            Arc::clone(self),
            witness,
            pending_guard,
            cleanup_spawner,
            should_wake,
            persist_lifecycle_on_commit,
        );
        // Every pending attachment of a session settles the session's
        // interrupted-run evidence before it can serve, whichever surface
        // attaches (prepared materialization, RPC on-demand attach, schedule
        // hosts, detached owners): recovered inputs of a run whose tool
        // process host custody proved had started are settled, not replayed.
        // The evidence comes from the canonical session bindings (installed by
        // an agent build) or, before any build, from the host's evidence
        // source, which first proves the session's earlier-incarnation tool
        // processes stopped. A failure drops the pending attachment, which
        // rolls it back.
        //
        // First, the terminals a recovery wrote after this registration
        // recovered its inputs (a materialization's own durable-tail
        // recovery) are adopted, so nothing below or after ends or stages an
        // input the store already ended. The loop's startup drain adopted
        // them already, before it read the batches such a recovery stages;
        // this finds only what a recovery committed since.
        pending.adopt_recovered_input_terminals().await?;
        if let Some(evidence) = self.session_interrupted_tool_evidence(&session_id).await? {
            pending.settle_interrupted_tool_evidence(evidence).await?;
        }
        // Likewise, an input a graceful stop kept queued is checked against
        // its stop's max age before anything can serve it.
        pending
            .settle_expired_stop_requeued_inputs(chrono::Utc::now())
            .await?;
        // And kept governed work with no way back to its controller client
        // (its client did not survive the store, and only a fresh
        // authentication of its caller could supply it again) ends as a
        // refused resume before anything can serve it, with a kept run whose
        // first input it is. A kept resume of retained work is not ended
        // here: the runtime loop asks its host for the client again.
        pending
            .settle_kept_governed_inputs_without_controller()
            .await?;
        Ok(EnsureRuntimeExecutorAttachment::Pending(pending))
    }

    /// Release a started runtime loop that was never served, without M: drop
    /// its exact pending attachment's serving release, so the loop exits as
    /// unserved and publishes its teardown handoff. The dead pending slot
    /// stays for the reload-required discard to take. For a startup owner
    /// whose live wait for M ended typed: M is held elsewhere, so nothing
    /// that needs M can release the loop until a reload, and the reload
    /// waits for the loop.
    async fn release_unserved_runtime_loop(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
        registration_gate: &SessionMutationGate,
    ) {
        let serving_release = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(witness.session_id()) else {
                return;
            };
            if entry.epoch_id != witness.epoch_id
                || !entry.mutation_gate.same_gate(registration_gate)
            {
                return;
            }
            match &mut entry.attachment_slot {
                RuntimeLoopAttachmentSlot::Pending(attachment)
                    if attachment.id == witness.attachment_id =>
                {
                    attachment.serving_release.take()
                }
                _ => None,
            }
        };
        drop(serving_release);
    }

    /// Retire a candidate that exited before its serving gate opened.
    ///
    /// The runtime-loop watcher deliberately leaves `UnservedAttachment` to
    /// this exact startup owner. When B is already held, transfer the exact
    /// witness into the process-owned retirement coordinator and return. The
    /// coordinator may reacquire B only after the caller releases it, so an
    /// arbitrary or wedged surface cleanup callback cannot retain the caller's
    /// boundary or block startup failure reporting.
    ///
    /// The candidate never served, so its unregister asks to keep every input
    /// the registration recovered from the store, as a pending attachment's
    /// abort does; the machine grants that only while the registration served
    /// no live work, and stops every input otherwise. Either way, the inputs
    /// bound to a run the registration marked resumable whose stop was asked
    /// end as stopped.
    async fn cleanup_unserved_executor_attachment(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
        turn_finalization_boundary_already_held: bool,
    ) -> Result<bool, RuntimeDriverError> {
        if !turn_finalization_boundary_already_held {
            return self
                .unregister_executor_attachment_if_current_with_queued_inputs(
                    witness,
                    UnregisterDisposition::KEEP,
                )
                .await;
        }
        let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()?;
        let machine = Arc::clone(self);
        let witness = witness.clone();
        cleanup_spawner.spawn(async move {
            if let Err(error) = machine
                .unregister_executor_attachment_if_current_with_queued_inputs(
                    &witness,
                    UnregisterDisposition::KEEP,
                )
                .await
            {
                tracing::warn!(
                    session_id = %witness.session_id(),
                    %error,
                    "process-owned unserved attachment retirement failed"
                );
            }
        });
        Ok(true)
    }

    /// Return the exact committed attachment currently serving this session.
    ///
    /// A generated Active registration or a physically live pending loop is
    /// not sufficient: callers receive a witness only after the surface has
    /// committed the exact attachment transaction.
    pub async fn current_executor_attachment_witness(
        self: &Arc<Self>,
        session_id: &SessionId,
    ) -> Option<RuntimeExecutorAttachmentWitness> {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id)?;
        if !entry.generated_executor_registration_active() || !entry.attachment_is_live() {
            return None;
        }
        let RuntimeLoopAttachmentSlot::Attached(attachment) = &entry.attachment_slot else {
            return None;
        };
        Some(RuntimeExecutorAttachmentWitness::new(
            Arc::downgrade(&self.shared),
            session_id.clone(),
            entry.epoch_id.clone(),
            attachment.id,
        ))
    }

    /// The one typed serving fact for `session_id`, read from a single
    /// registration entry. See [`RuntimeSessionAttachmentState`].
    pub async fn session_attachment_state(
        self: &Arc<Self>,
        session_id: &SessionId,
    ) -> RuntimeSessionAttachmentState {
        let sessions = self.sessions.read().await;
        let Some(entry) = sessions.get(session_id) else {
            return RuntimeSessionAttachmentState::Unregistered;
        };
        let attachment = match &entry.attachment_slot {
            RuntimeLoopAttachmentSlot::Attached(attachment)
                if entry.generated_executor_registration_active() && entry.attachment_is_live() =>
            {
                Some(RuntimeExecutorAttachmentWitness::new(
                    Arc::downgrade(&self.shared),
                    session_id.clone(),
                    entry.epoch_id.clone(),
                    attachment.id,
                ))
            }
            _ => None,
        };
        let registration = RuntimeSessionRegistrationWitness::new(
            Arc::downgrade(&self.shared),
            session_id.clone(),
            entry.epoch_id.clone(),
            entry.mutation_gate.downgrade(),
        );
        if entry.require_durability_ready().is_err() {
            return RuntimeSessionAttachmentState::ReloadRequired {
                registration,
                attachment,
            };
        }
        if let Some(attachment) = attachment {
            return RuntimeSessionAttachmentState::Attached(attachment);
        }
        let unregister = if entry.unregister_coordinator.is_some() {
            RuntimeDetachedUnregister::InFlight
        } else if let Some(Err(error)) = entry
            .runtime_loop_teardown
            .as_ref()
            .and_then(|slot| slot.last_unregister_result())
        {
            RuntimeDetachedUnregister::Failed(error)
        } else {
            RuntimeDetachedUnregister::NotStarted
        };
        RuntimeSessionAttachmentState::Detached {
            registration,
            unregister,
        }
    }

    /// Snapshot the terminal-publication capability retained by one exact
    /// serving executor attachment.
    ///
    /// Mutable executors use this after actor-only recovery: the machine
    /// replaces its retained immutable A handle with B while holding the
    /// prepared attachment's M, and the still-serving executor can then sample
    /// B without resolving through logical SessionId. A stale attachment can
    /// never observe a successor's capability.
    pub async fn publication_handle_for_executor_attachment(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
    ) -> Result<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>, RuntimeDriverError>
    {
        if !witness.belongs_to(self) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "publication witness belongs to another machine".to_string(),
            });
        }
        let sessions = self.sessions.read().await;
        let entry = sessions
            .get(witness.session_id())
            .filter(|entry| {
                entry.epoch_id == witness.epoch_id
                    && entry.generated_executor_registration_active()
                    && entry.owns_runtime_loop_attachment(witness.attachment_id)
            })
            .ok_or_else(|| RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "executor attachment for session {} changed before terminal publication",
                    witness.session_id()
                ),
            })?;
        entry
            .publication_handle()
            .ok_or_else(|| RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "executor attachment for session {} has no exact actor publication capability",
                    witness.session_id()
                ),
            })
    }

    /// Return whether `witness` still names attachment-local cleanup authority
    /// owned by the exact `registration`.
    ///
    /// The serving-witness projection intentionally disappears once canonical
    /// unregister enters `Draining`, but a retry still needs to join that same
    /// attachment's retained post-stop cleanup.  This predicate exposes only
    /// exact compare authority: it validates the machine, registration entry,
    /// epoch, and opaque attachment id without minting a new serving witness.
    pub async fn executor_attachment_cleanup_is_current_for_registration(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> bool {
        if !witness.belongs_to(self)
            || !registration.belongs_to(self)
            || witness.session_id() != registration.session_id()
            || witness.epoch_id() != registration.epoch_id()
        {
            return false;
        }
        let sessions = self.sessions.read().await;
        sessions.get(witness.session_id()).is_some_and(|entry| {
            entry.epoch_id == witness.epoch_id
                && registration.matches_entry(entry)
                && (entry.owns_runtime_loop_attachment(witness.attachment_id)
                    || entry.post_stop_cleanup_attachment_id == Some(witness.attachment_id))
        })
    }

    /// Return the exact machine registration currently occupying
    /// `session_id`, independently of whether it has an executor attachment.
    ///
    /// The witness combines durable epoch identity with opaque in-process
    /// entry identity and is suitable only for APIs that revalidate both
    /// against this machine. It is not attachment authority and cannot be used
    /// to publish or clean attachment-local state.
    pub async fn current_session_registration_witness(
        &self,
        session_id: &SessionId,
    ) -> Option<RuntimeSessionRegistrationWitness> {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id)?;
        Some(self.registration_for_entry(session_id, entry))
    }

    pub(super) fn registration_for_entry(
        &self,
        session_id: &SessionId,
        entry: &RuntimeSessionEntry,
    ) -> RuntimeSessionRegistrationWitness {
        RuntimeSessionRegistrationWitness::new(
            Arc::downgrade(&self.shared),
            session_id.clone(),
            entry.epoch_id.clone(),
            entry.mutation_gate.downgrade(),
        )
    }

    /// Every current registration of this machine, each as its exact
    /// witness. A terminal owner shutdown tears these down so their hosting
    /// claims (#1813) are released before a same-process successor hosts the
    /// sessions; a registration replaced meanwhile is never torn down.
    pub async fn current_session_registration_witnesses(
        &self,
    ) -> Vec<RuntimeSessionRegistrationWitness> {
        let sessions = self.sessions.read().await;
        sessions
            .iter()
            .map(|(session_id, entry)| {
                RuntimeSessionRegistrationWitness::new(
                    Arc::downgrade(&self.shared),
                    session_id.clone(),
                    entry.epoch_id.clone(),
                    entry.mutation_gate.downgrade(),
                )
            })
            .collect()
    }

    /// Recover the exact current registration named by already issued
    /// bindings. A later same-session entry cannot inherit this witness.
    pub async fn session_registration_witness_for_bindings(
        &self,
        bindings: &meerkat_core::SessionRuntimeBindings,
    ) -> Option<RuntimeSessionRegistrationWitness> {
        let authority = crate::validated_session_runtime_bindings_authority(bindings).ok()?;
        let sessions = self.sessions.read().await;
        let entry = sessions.get(bindings.session_id())?;
        if entry.epoch_id != *bindings.epoch_id()
            || !Arc::ptr_eq(&entry.dsl_authority, &authority.dsl_authority)
            || !Arc::ptr_eq(&entry.handle_teardown_gate, &authority.teardown_gate)
            || !Arc::ptr_eq(
                &entry.materialization_claim_state,
                &authority.materialization_claim_state,
            )
        {
            return None;
        }
        Some(RuntimeSessionRegistrationWitness::new(
            Arc::downgrade(&self.shared),
            bindings.session_id().clone(),
            entry.epoch_id.clone(),
            entry.mutation_gate.downgrade(),
        ))
    }

    /// Return the operation registry owned by one exact current registration.
    /// A session-id-only lookup is insufficient during cold replacement
    /// because it could transfer an adapter binding to a later incarnation.
    pub async fn ops_lifecycle_registry_if_current_registration(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
    ) -> Option<Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>> {
        if !witness.belongs_to(self) {
            return None;
        }
        let sessions = self.sessions.read().await;
        let entry = sessions.get(witness.session_id())?;
        (&entry.epoch_id == witness.epoch_id() && witness.matches_entry(entry))
            .then(|| Arc::clone(&entry.ops_lifecycle))
    }

    /// Return whether `witness` still names the exact current registration and
    /// that registration retains no executor, attachment, cleanup, or actor
    /// materialization owner.
    ///
    /// This is stricter than observing closed attachment channels. A pending
    /// attachment or provisional actor claim is still process authority even
    /// when it has not published a live executor. All process-local ownership
    /// fields are therefore read from the same registration entry, and the
    /// materialization claim is inspected under its own synchronous lock.
    /// Complete once `session_id`'s registration no longer holds an actor
    /// materialization claim: the claim was released to vacant, or the
    /// registration left the registry. Resolves immediately when no claim is
    /// held.
    ///
    /// This is the typed claim-release event a caller refused with
    /// [`RuntimeBindingsError::RegistrationOwned`] awaits before re-attempting
    /// materialization. It waits on the claim's own change notification; it
    /// never polls or times out. A replacement registration is observed
    /// afresh.
    pub async fn materialization_claim_released(&self, session_id: &SessionId) {
        loop {
            let changed = {
                let sessions = self.sessions.read().await;
                let Some(entry) = sessions.get(session_id) else {
                    return;
                };
                let state = entry
                    .materialization_claim_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.current.is_none()
                    && state.phase == crate::RuntimeActorMaterializationClaimPhase::Vacant
                {
                    return;
                }
                Arc::clone(&state.changed)
            };
            let notified = changed.notified();
            let mut notified = std::pin::pin!(notified);
            notified.as_mut().enable();
            // Re-check after registering: a release between the observation
            // above and `enable` must not be missed.
            let released = {
                let sessions = self.sessions.read().await;
                sessions.get(session_id).is_none_or(|entry| {
                    let state = entry
                        .materialization_claim_state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    !Arc::ptr_eq(&state.changed, &changed)
                        || (state.current.is_none()
                            && state.phase == crate::RuntimeActorMaterializationClaimPhase::Vacant)
                })
            };
            if released {
                continue;
            }
            notified.await;
        }
    }

    /// Wait until `session_id`'s actor-materialization claim is no longer in
    /// flight and report how it settled.
    ///
    /// Unlike [`Self::materialization_claim_released`], a claim that settled
    /// as a retained actor without an executor attachment is reported as
    /// [`MaterializationClaimObservation::RetainedUnattached`] instead of
    /// awaited: no transition is obliged to clear it, so a caller entitled to
    /// replace the session's actor reclaims it through its own exact path.
    /// In-flight phases are awaited on the claim's own change notification;
    /// this never polls or times out.
    pub async fn observe_materialization_claim_settlement(
        &self,
        session_id: &SessionId,
    ) -> super::MaterializationClaimObservation {
        enum Observed {
            Released,
            RetainedUnattached(RuntimeSessionRegistrationWitness),
            InFlight(Arc<crate::tokio::sync::Notify>),
        }
        let observe = |sessions: &HashMap<SessionId, RuntimeSessionEntry>| -> Observed {
            let Some(entry) = sessions.get(session_id) else {
                return Observed::Released;
            };
            if entry.has_live_attachment() {
                return Observed::Released;
            }
            let state = entry
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match (state.current, state.phase) {
                (None, crate::RuntimeActorMaterializationClaimPhase::Vacant) => Observed::Released,
                (None, crate::RuntimeActorMaterializationClaimPhase::RetainedActor) => {
                    Observed::RetainedUnattached(RuntimeSessionRegistrationWitness::new(
                        Arc::downgrade(&self.shared),
                        session_id.clone(),
                        entry.epoch_id.clone(),
                        entry.mutation_gate.downgrade(),
                    ))
                }
                _ => Observed::InFlight(Arc::clone(&state.changed)),
            }
        };
        loop {
            let changed = match observe(&*self.sessions.read().await) {
                Observed::Released => return super::MaterializationClaimObservation::Released,
                Observed::RetainedUnattached(registration) => {
                    return super::MaterializationClaimObservation::RetainedUnattached {
                        registration,
                    };
                }
                Observed::InFlight(changed) => changed,
            };
            let notified = changed.notified();
            let mut notified = std::pin::pin!(notified);
            notified.as_mut().enable();
            // Re-observe after registering: a transition between the first
            // observation and `enable` must not be missed. A replaced claim
            // state is observed afresh.
            let settled = match observe(&*self.sessions.read().await) {
                Observed::InFlight(current) => !Arc::ptr_eq(&current, &changed),
                Observed::Released | Observed::RetainedUnattached(_) => true,
            };
            if settled {
                continue;
            }
            notified.await;
        }
    }

    pub async fn registration_is_current_without_runtime_owner(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
    ) -> bool {
        if !witness.belongs_to(self) {
            return false;
        }
        let sessions = self.sessions.read().await;
        let Some(entry) = sessions.get(witness.session_id()) else {
            return false;
        };
        let materialization_is_vacant = {
            let state = entry
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.current.is_none()
                && state.phase == crate::RuntimeActorMaterializationClaimPhase::Vacant
        };
        let registration_has_no_teardown_owner = {
            let authority = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            matches!(
                authority.state().registration_phase,
                dsl::RegistrationPhase::Queuing | dsl::RegistrationPhase::Active
            )
        };
        entry.epoch_id == witness.epoch_id
            && witness.matches_entry(entry)
            && registration_has_no_teardown_owner
            && matches!(entry.attachment_slot, RuntimeLoopAttachmentSlot::Empty)
            && entry.runtime_loop_teardown.is_none()
            && entry.unregister_coordinator.is_none()
            && entry.runtime_stop_cleanup_coordinator.is_none()
            && entry.reload_required_discard_coordinator.is_none()
            && entry.pending_unregister_finalization.is_none()
            && entry.provisional_materialization_claim_id.is_none()
            && entry.provisional_interrupt_handle.is_none()
            && entry.pending_user_interrupt_dispatch.is_none()
            && entry.publication_handle.is_none()
            && entry.post_stop_cleanup_handle.is_none()
            && entry.post_stop_cleanup_attachment_id.is_none()
            && materialization_is_vacant
            // A predecessor settlement's internal registration is owned by
            // its settlement: exact preparation and ownerless actor cleanup
            // never claim, adopt or tear it down.
            && !entry.is_predecessor_settlement()
    }

    /// Unregister `registration` through the canonical unregister saga,
    /// awaited to terminal completion, when, and only when, the composition
    /// that placed it ended without releasing it: the registration is still
    /// current and durability-ready, no executor is attached to it, and its
    /// composition endpoint's transport is closed. Nothing can deliver for
    /// such a registration or release it any more, so the composition that
    /// replaces the ended one in this process releases it.
    ///
    /// `Ok(false)`, with nothing changed, for a registration that is no
    /// longer current, has no composition endpoint, keeps an endpoint that is
    /// open or of unknown liveness (that composition keeps it, and a routed
    /// input from another one stays refused), still has an executor
    /// attached, needs a durability reload (its reload discards it), or is a
    /// predecessor settlement's internal registration.
    ///
    /// The check and the unregister are two steps: the exact witness keeps a
    /// same-`SessionId` replacement out of the unregister, and only a
    /// materialization claim can give the registration an endpoint again.
    /// Call it where no materialization of the session runs at the same
    /// time, such as a composition's start before it admits work.
    pub async fn unregister_registration_of_ended_composition_if_current(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Result<bool, RuntimeDriverError> {
        if !registration.belongs_to(self) {
            return Ok(false);
        }
        let left_by_an_ended_composition = {
            let sessions = self.sessions.read().await;
            sessions
                .get(registration.session_id())
                .is_some_and(|entry| {
                    entry.epoch_id == registration.epoch_id
                        && registration.matches_entry(entry)
                        && entry.require_durability_ready().is_ok()
                        && !entry.physical_attachment_is_live()
                        && !entry.is_predecessor_settlement()
                        && entry
                            .composition_signal_dispatcher
                            .as_ref()
                            .is_some_and(|endpoint| endpoint.transport_is_closed() == Some(true))
                })
        };
        if !left_by_an_ended_composition {
            return Ok(false);
        }
        self.unregister_session_registration_until_terminal_if_current(registration)
            .await
    }

    /// Fence exact service-actor cleanup after a reload has published an
    /// ownerless cold registration. This never joins runtime teardown; an
    /// attached, draining, or claimed registration returns `CurrentButOwned`;
    /// only an exact registration mismatch returns `NotCurrent`. Callers must
    /// not discard retained retry custody on `CurrentButOwned`.
    pub async fn lock_ownerless_registration_for_actor_cleanup(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
    ) -> Result<RuntimeOwnerlessRegistrationAdmission, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Ok(RuntimeOwnerlessRegistrationAdmission::NotCurrent);
        }
        let registration_guard = self
            .lock_session_registration_transaction(witness.session_id())
            .await;
        if self
            .current_session_registration_witness(witness.session_id())
            .await
            .as_ref()
            != Some(witness)
        {
            return Ok(RuntimeOwnerlessRegistrationAdmission::NotCurrent);
        }
        if !self
            .registration_is_current_without_runtime_owner(witness)
            .await
        {
            return Ok(RuntimeOwnerlessRegistrationAdmission::CurrentButOwned);
        }
        #[cfg(feature = "live")]
        let Some(live_lifecycle_lease) = self
            .acquire_unregister_live_lifecycle_lease(witness.session_id())
            .await?
        else {
            return Ok(RuntimeOwnerlessRegistrationAdmission::NotCurrent);
        };
        let Some(gate) = witness.registration_gate() else {
            return Ok(RuntimeOwnerlessRegistrationAdmission::NotCurrent);
        };
        let mutation_guard = self
            .lock_live_session_mutation_gate(witness.session_id(), &gate)
            .await
            .map_err(degraded_gate_wait_refusal)?;
        if self
            .current_session_registration_witness(witness.session_id())
            .await
            .as_ref()
            != Some(witness)
        {
            return Ok(RuntimeOwnerlessRegistrationAdmission::NotCurrent);
        }
        if !self
            .registration_is_current_without_runtime_owner(witness)
            .await
        {
            return Ok(RuntimeOwnerlessRegistrationAdmission::CurrentButOwned);
        }
        Ok(RuntimeOwnerlessRegistrationAdmission::Acquired(
            RuntimeOwnerlessRegistrationLease {
                _registration_guard: registration_guard,
                #[cfg(feature = "live")]
                _live_lifecycle_lease: live_lifecycle_lease,
                _mutation_guard: mutation_guard,
            },
        ))
    }

    /// Quiesce and discard only the exact process-local registration whose
    /// persistent shell has entered `ReloadRequired`.
    ///
    /// This is recovery disposal, not lifecycle retirement: it persists no
    /// stop, retirement, input abandonment or live lifecycle write, and the
    /// durable RuntimeStore remains the source for the next cold
    /// registration. One thing crosses from the discarded registration, and
    /// only when its owner asks for it: the operation a reload is asked to
    /// keep
    /// ([`Self::recover_or_discard_reload_required_registration_with_operation_if_current`]).
    /// While the discarded registration's store handle still writes, its
    /// sealed operations snapshot is stored through that handle and the next
    /// registration finds the operation in the store. Once the store refuses
    /// that handle (the runtime's writer generation advanced, or its scope is
    /// still refused), nothing of the discarded registration is stored: the
    /// kept operation's record is handed to the next registration in the
    /// process. A runtime loop that is still attached is detached
    /// through the session's degraded gate settlement, as a ready-gated
    /// caller that meets the degraded session detaches it: once the mutation
    /// gate is free, the settlement drops the attachment and hard-cancels the
    /// loop's exact current run, and the discard then claims the loop's
    /// teardown handoff. Admission takes the stable registration transaction
    /// before the witness's opaque mutation gate, so an old witness cannot
    /// remove a same-SessionId successor.
    pub async fn recover_or_discard_reload_required_registration_if_current(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
    ) -> Result<ReloadRequiredRegistrationDisposition, RuntimeDriverError> {
        self.recover_or_discard_reload_required_registration_with_operation_if_current(
            witness, None,
        )
        .await
    }

    /// Reload the registration and keep one exact typed operation in the
    /// cold successor. The opaque registration witness still fences every
    /// process-local owner; the operation identity only selects the one
    /// record to keep. The successor finds it in the store, where the
    /// discarded registration's sealed snapshot is written while that
    /// registration's store handle still writes, or is handed it in the
    /// process once the store refuses that handle (see
    /// [`Self::recover_or_discard_reload_required_registration_if_current`]).
    ///
    /// The operation must still be live and match the requested ID, owner
    /// session, kind and source. The stored row must have the same epoch.
    /// A mismatch in owner, kind, source or epoch, or an operation that
    /// ended, returns [`RuntimeDriverError::ReloadOperationNotKept`]. The
    /// refusal names the operation. No successor is published.
    pub async fn recover_or_discard_reload_required_registration_with_operation_if_current(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
        operation_preservation: Option<meerkat_core::OperationRetentionRequest>,
    ) -> Result<ReloadRequiredRegistrationDisposition, RuntimeDriverError> {
        self.join_or_start_reload_required_registration(witness, None, None, operation_preservation)
            .await?
            .into_ungated_settlement()
            .map(|settlement| settlement.disposition())
    }

    /// [`Self::recover_or_discard_reload_required_registration_with_operation_if_current`],
    /// answering with the reload's settlement: `Discarded` carries the exact
    /// successor this reload published and the use it starts at, both read
    /// under the registration transaction and the successor's mutation gate
    /// at publication. A caller that follows the successor must follow this
    /// one: the session's current registration, read after the reload
    /// returned, can already be a later registration of the session.
    ///
    /// A call that finds a reload of the same exact registration running
    /// joins it and gets the same successor, also when another caller (a
    /// later owner's executor registration, which reloads a degraded
    /// registration before it attaches) started it.
    ///
    /// With `expected_use`, the call starts or joins the reload only while
    /// the registration's [`RuntimeSessionRegistrationUse`] is still that
    /// one, and answers `Changed` without discarding otherwise: someone has
    /// taken the registration since the caller read its use. The check is
    /// made under the registration transaction and the session map, where
    /// the reload is decided and every adoption stamps its use; it cannot
    /// wait for the registration's mutation gate, which the exited runtime
    /// loop of a degraded registration can still retain. An adoption that
    /// comes after this decision races the reload the same way an adoption
    /// would race the former owner's own reload; the reload then publishes
    /// its successor as usual.
    pub async fn reload_required_registration_settlement_if_current(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
        expected_use: Option<RuntimeSessionRegistrationUse>,
        operation_preservation: Option<meerkat_core::OperationRetentionRequest>,
    ) -> Result<ReloadRequiredRegistrationUseSettlement, RuntimeDriverError> {
        self.join_or_start_reload_required_registration(
            witness,
            None,
            expected_use,
            operation_preservation,
        )
        .await
    }

    /// Await the owned reload's actual terminal result and the successor
    /// witness minted by its atomic publication. Dropping this observer does
    /// not cancel the coordinator or release its physical cleanup custody.
    pub async fn reload_required_registration_until_settled_if_current(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
        attachment: &RuntimeExecutorAttachmentWitness,
        operation_preservation: Option<meerkat_core::OperationRetentionRequest>,
    ) -> Result<ReloadRequiredRegistrationSettlement, RuntimeDriverError> {
        self.join_or_start_reload_required_registration(
            witness,
            Some(attachment),
            None,
            operation_preservation,
        )
        .await?
        .into_ungated_settlement()
    }

    async fn join_or_start_reload_required_registration(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
        attachment: Option<&RuntimeExecutorAttachmentWitness>,
        expected_use: Option<RuntimeSessionRegistrationUse>,
        operation_preservation: Option<meerkat_core::OperationRetentionRequest>,
    ) -> Result<ReloadRequiredRegistrationUseSettlement, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
        }
        let (mut result_rx, start) = {
            let registration_transaction_guard = self
                .lock_session_registration_transaction(witness.session_id())
                .await;
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(witness.session_id()) else {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            };
            if entry.epoch_id != *witness.epoch_id() || !witness.matches_entry(entry) {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            // A predecessor settlement's internal registration is removed by
            // the settlement alone, exactly, a degraded one included: no
            // reload discards or replaces it.
            if entry.is_predecessor_settlement() {
                return Err(RuntimeDriverError::UnregisterInProgress {
                    runtime_id: entry.runtime_id.clone(),
                });
            }
            if let Some(attachment) = attachment
                && (!attachment.belongs_to(self)
                    || attachment.session_id() != witness.session_id()
                    || attachment.epoch_id() != witness.epoch_id()
                    || !(entry.owns_runtime_loop_attachment(attachment.attachment_id)
                        || entry.post_stop_cleanup_attachment_id == Some(attachment.attachment_id)))
            {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            // Decided under T and the session map, where every adoption
            // stamps the registration's use: an adoption before this point
            // is seen here, before anything is started or joined.
            if expected_use.is_some_and(|expected| entry.registration_use() != expected) {
                return Ok(ReloadRequiredRegistrationUseSettlement::Changed);
            }
            if entry.require_durability_ready().is_ok() {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotDegraded);
            }
            // An input admission past its commit outcome deadline holds M
            // until its store answers; the discard would wait for it.
            if entry
                .durability_health
                .as_ref()
                .is_some_and(DurabilityHealthHandle::has_owned_write_past_deadline)
            {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "an input admission of session {} has not reported its durable outcome; retry the reload after it does",
                        witness.session_id()
                    ),
                });
            }
            if let Some(coordinator) = entry.reload_required_discard_coordinator.as_ref() {
                (coordinator.result_rx.clone(), None)
            } else {
                if entry
                    .pending_user_interrupt_dispatch
                    .as_ref()
                    .is_some_and(|pending| pending.result_rx.borrow().is_none())
                {
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "durability-degraded registration for session {} still has an active user-interrupt dispatch owner",
                            witness.session_id()
                        ),
                    });
                }
                // An executor stop keeps its cleanup coordinator on the entry
                // after it has ended, as the record of its result. That
                // result is published only once the stop's worker has ended,
                // so a coordinator with a published result is no teardown in
                // flight: what the stop left (after a failure, the executor
                // handoff it put back) is what this discard claims. A stop
                // whose record the store failed is what made the registration
                // require this reload; refusing the reload for it would leave
                // the session unusable in this process.
                let stop_cleanup_in_flight = entry
                    .runtime_stop_cleanup_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| coordinator.result_rx.borrow().is_none());
                if entry.unregister_coordinator.is_some()
                    || stop_cleanup_in_flight
                    || entry.pending_unregister_finalization.is_some()
                {
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "durability-degraded registration for session {} still has an owned teardown coordinator",
                            witness.session_id()
                        ),
                    });
                }
                // The discard needs the registration's mutation fence (M). A
                // runtime loop keeps M until it publishes its teardown
                // handoff, which the discard then claims. A registration no
                // runtime loop holds (no pending or committed attachment and
                // no runtime-loop teardown slot: none was ever attached, or
                // its teardown completed) has no handoff and nothing retains
                // its M, so its discard takes M itself. An attachment always
                // has its teardown slot (attaching sets both, and the slot is
                // cleared only with the attachment), so an attachment without
                // one does not occur: refusing it only guards that invariant.
                let teardown_slot = entry.runtime_loop_teardown.clone();
                if teardown_slot.is_none() && !entry.no_runtime_loop_holds_mutation_fence() {
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "durability-degraded registration for session {} has a runtime loop attached without a teardown handoff, which may still hold its mutation fence",
                            witness.session_id()
                        ),
                    });
                }
                // The discard waits for the runtime loop to publish that
                // handoff, and a loop that is still attached publishes it
                // only once the session's degraded settlement detaches it. A
                // ready-gated caller runs that settlement, but none may come:
                // a failed durable write that degraded the session can return
                // without it, and an unregister refuses at its first durable
                // write, before it detaches the loop. Hand the settlement off
                // here, so the discard never waits for a loop nobody
                // detaches. Its task takes M before it changes anything, so
                // this admission stays read-only apart from the coordinator
                // it publishes.
                if teardown_slot
                    .as_ref()
                    .is_some_and(|slot| !slot.exit_handoff_is_settled())
                    && !matches!(entry.attachment_slot, RuntimeLoopAttachmentSlot::Empty)
                {
                    self.hand_off_degraded_gate_settlement(
                        witness.session_id(),
                        entry.mutation_gate.clone(),
                    );
                }
                let coordinator_id = uuid::Uuid::new_v4();
                let (result_tx, result_rx) = crate::tokio::sync::watch::channel(None);
                entry.reload_required_discard_coordinator =
                    Some(ReloadRequiredDiscardCoordinator {
                        epoch_id: entry.epoch_id.clone(),
                        coordinator_id,
                        result_rx: result_rx.clone(),
                    });
                (
                    result_rx,
                    Some((
                        entry.epoch_id.clone(),
                        coordinator_id,
                        result_tx,
                        registration_transaction_guard,
                        teardown_slot,
                    )),
                )
            }
        };

        if let Some((epoch_id, coordinator_id, result_tx, registration_guard, teardown_slot)) =
            start
        {
            let worker_machine = self.clone();
            let worker_witness = witness.clone();
            let worker = crate::tokio::spawn(async move {
                drop(registration_guard);
                worker_machine
                    .run_reload_required_discard(
                        &worker_witness,
                        &epoch_id,
                        coordinator_id,
                        teardown_slot,
                        operation_preservation,
                    )
                    .await
            });
            let supervisor_machine = self.clone();
            let supervisor_session_id = witness.session_id().clone();
            crate::tokio::spawn(async move {
                let result = match worker.await {
                    Ok(result) => result,
                    Err(error) => Err(RuntimeDriverError::Internal(format!(
                        "owned durability-reload discard task failed: {error}"
                    ))),
                };
                if !matches!(
                    &result,
                    Ok(ReloadRequiredRegistrationUseSettlement::Discarded { .. })
                ) {
                    supervisor_machine
                        .clear_reload_required_discard_coordinator(
                            &supervisor_session_id,
                            coordinator_id,
                        )
                        .await;
                }
                let _ = result_tx.send(Some(result));
            });
        }

        loop {
            if let Some(result) = result_rx.borrow().clone() {
                return result;
            }
            result_rx.changed().await.map_err(|_| {
                RuntimeDriverError::Internal(format!(
                    "durability-reload discard coordinator closed without a result for session {}",
                    witness.session_id()
                ))
            })?;
        }
    }

    async fn clear_reload_required_discard_coordinator(
        &self,
        session_id: &SessionId,
        coordinator_id: uuid::Uuid,
    ) {
        let mut sessions = self.sessions.write().await;
        let Some(entry) = sessions.get_mut(session_id) else {
            return;
        };
        if entry
            .reload_required_discard_coordinator
            .as_ref()
            .is_some_and(|current| current.coordinator_id == coordinator_id)
        {
            entry.reload_required_discard_coordinator = None;
        }
    }

    async fn run_reload_required_discard(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
        epoch_id: &meerkat_core::RuntimeEpochId,
        coordinator_id: uuid::Uuid,
        teardown_slot: Option<Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>>,
        operation_preservation: Option<meerkat_core::OperationRetentionRequest>,
    ) -> Result<ReloadRequiredRegistrationUseSettlement, RuntimeDriverError> {
        // A machine-managed stop handoff may retain this registration's M in
        // its exact executor. Claiming and discarding the already-published
        // handoff is the only operation allowed before M: it releases that
        // retained fence without publishing stop, retire, or unregister
        // authority. T admission paired this exact slot with the coordinator.
        // A registration no runtime loop held at admission has no handoff:
        // nothing retains its M, which this worker takes below.
        if let Some(teardown_slot) = teardown_slot.as_ref() {
            teardown_slot.wait_until_published().await;
            teardown_slot.discard_after_reload_required().await?;
        }
        #[cfg(feature = "live")]
        let Some(live_lifecycle_lease) = self
            .acquire_unregister_live_lifecycle_lease(witness.session_id())
            .await?
        else {
            return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
        };
        let Some(registration_gate) = witness.registration_gate() else {
            return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
        };
        #[cfg(any(test, feature = "test-support"))]
        self.run_reload_required_discard_before_mutation_gate_test_hook(witness.session_id())
            .await;
        let mutation_guard = registration_gate
            .lock_settled(SettledGateWait::AfterSettle)
            .await;
        {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(witness.session_id()) else {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            };
            if entry.epoch_id != *epoch_id
                || !witness.matches_entry(entry)
                || entry.require_durability_ready().is_ok()
                || !entry
                    .reload_required_discard_coordinator
                    .as_ref()
                    .is_some_and(|current| {
                        current.epoch_id == *epoch_id && current.coordinator_id == coordinator_id
                    })
                || !entry.runtime_loop_teardown_is_as_admitted(teardown_slot.as_ref())
            {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            #[cfg(feature = "live")]
            if !live_lifecycle_lease.matches_gate(&entry.live_lifecycle_gate) {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            entry.close_handle_teardown_gate();
            entry.provisional_interrupt_handle = None;
            // Admission observed that any retained interrupt dispatch had
            // already completed. Clear that completed owner only after the
            // exact teardown handoff released M and this worker reacquired M;
            // the T-only coordinator admission must remain read-only apart
            // from publishing the coordinator itself.
            entry.pending_user_interrupt_dispatch = None;
            let mut claim = entry
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            claim.current = None;
            claim.phase = crate::RuntimeActorMaterializationClaimPhase::Vacant;
            claim.rollback_registration_available = false;
            Arc::clone(&claim.changed).notify_waiters();
        }
        drop(mutation_guard);

        #[cfg(feature = "live")]
        self.prove_member_live_absence_while_lease_held(
            witness.session_id(),
            &live_lifecycle_lease,
        )
        .await
        .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;

        // No non-clone process owner is consumed until physical live-channel
        // absence is proven. A retry after failure above therefore retains
        // every exact join obligation in the entry.
        let mutation_guard = registration_gate
            .lock_settled(SettledGateWait::AfterSettle)
            .await;
        let (
            runtime_loop,
            captured_teardown_slot,
            drain_task,
            rotation_slot,
            persistence_worker,
            post_stop_cleanup_attachment_id,
            sealed_ops_snapshot,
            replaced_registration_store,
        ) = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(witness.session_id()) else {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            };
            if entry.epoch_id != *epoch_id
                || !witness.matches_entry(entry)
                || entry.require_durability_ready().is_ok()
                || !entry
                    .reload_required_discard_coordinator
                    .as_ref()
                    .is_some_and(|current| {
                        current.epoch_id == *epoch_id && current.coordinator_id == coordinator_id
                    })
                || !entry.runtime_loop_teardown_is_as_admitted(teardown_slot.as_ref())
            {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            #[cfg(feature = "live")]
            if !live_lifecycle_lease.matches_gate(&entry.live_lifecycle_gate) {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            // Seal before taking the worker handle. A seal failure leaves the
            // join authority entry-owned for a later exact retry.
            entry
                .ops_lifecycle
                .seal_owner_for_reload_required_discard()
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "failed to seal degraded ops-lifecycle owner for session {}: {error}",
                        witness.session_id()
                    ))
                })?;
            // Non-terminal operations persist only on terminal transitions,
            // so the exact operation named by a retention request may exist
            // solely in the sealed process registry. Capture its final state
            // now. Below, after the persistence worker drains, it is written
            // to the durable store while this registration's handle still
            // writes, so that the typed preservation check in the cold
            // successor reads it there; once the store refuses that handle,
            // it is handed to the successor's build instead.
            let sealed_ops_snapshot = match operation_preservation.as_ref() {
                Some(_) => Some(
                    entry
                        .ops_lifecycle
                        .capture_persistence_snapshot(
                            entry.epoch_id.clone(),
                            &entry.cursor_state,
                        )
                        .map_err(|error| {
                            RuntimeDriverError::Internal(format!(
                                "failed to capture sealed ops-lifecycle snapshot for session {}: {error}",
                                witness.session_id()
                            ))
                        })?,
                ),
                None => None,
            };
            (
                entry.take_runtime_loop_attachment(),
                entry.runtime_loop_teardown.clone(),
                entry.drain_slot.abort_keeping_handle(),
                Arc::clone(&entry.supervisor_rotation_task),
                entry.ops_lifecycle_persistence_worker.take(),
                entry.post_stop_cleanup_attachment_id,
                sealed_ops_snapshot,
                entry.registration_store.clone(),
            )
        };
        drop(mutation_guard);
        #[cfg(feature = "live")]
        drop(live_lifecycle_lease);

        if let Some(attachment) = runtime_loop {
            let RuntimeLoopAttachment {
                wake_tx,
                effect_tx,
                serving_release,
                boundary_handle,
                interrupt_handle,
                loop_handle,
                ..
            } = attachment;
            drop(wake_tx);
            drop(effect_tx);
            drop(serving_release);
            drop(boundary_handle);
            drop(interrupt_handle);
            if let Err(error) = loop_handle.await {
                tracing::warn!(
                    session_id = %witness.session_id(),
                    %error,
                    "degraded runtime loop ended abnormally after publishing its retained teardown handoff"
                );
            }
        }
        if let Some(drain_task) = drain_task {
            match drain_task.await {
                Ok(()) => {}
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    tracing::warn!(
                        session_id = %witness.session_id(),
                        %error,
                        "degraded comms drain ended abnormally after cancellation"
                    );
                }
            }
        }
        if let Some(rotation_task) = rotation_slot.abort_keeping_handle().await {
            match rotation_task.await {
                Ok(()) => {}
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    tracing::warn!(
                        session_id = %witness.session_id(),
                        %error,
                        "degraded supervisor rotation ended abnormally after cancellation"
                    );
                }
            }
        }
        if let Some(persistence_worker) = persistence_worker {
            join_ops_lifecycle_persistence_worker(persistence_worker).await?;
        }
        // The sealed snapshot carries the operation the reload is asked to
        // keep to the registration it builds. It is the replaced
        // registration's memory, so it is written only through the handle
        // that registration was built on, and only while that handle still
        // writes: after the drained worker, so that this exact snapshot is
        // the durable state the retention-validating successor loads. A
        // failed write fails the discard closed; retry re-seals and
        // re-captures the same registry. A write the store comes to refuse
        // between the asking and the write fails this reload the same way,
        // and the next one hands the snapshot over.
        //
        // Once the store refuses that handle (the runtime's writer
        // generation advanced when its scope was recovered, or the scope is
        // still refused), nothing of the replaced registration is written,
        // through that handle or any other: what the store holds is what a
        // recovery took, or will take, from the store, and a snapshot read
        // before that recovery must not replace it. The snapshot is handed
        // to the successor's build instead, which takes the kept operation's
        // record from it, and nothing else, onto what it recovers from the
        // store through its own handle.
        let handed_ops_snapshot = match sealed_ops_snapshot {
            Some(sealed_ops_snapshot) => {
                let store = replaced_registration_store.handle().ok_or_else(|| {
                    RuntimeDriverError::Internal(
                        "ReloadRequired operation preservation requires a durable store"
                            .to_string(),
                    )
                })?;
                let runtime_id = Self::logical_runtime_id(witness.session_id());
                if store.refuses_runtime_until_reopen(&runtime_id) {
                    Some(sealed_ops_snapshot)
                } else {
                    store
                        .persist_ops_lifecycle(&runtime_id, &sealed_ops_snapshot)
                        .await
                        .map_err(|error| {
                            RuntimeDriverError::Internal(format!(
                                "failed to persist sealed ops-lifecycle snapshot for session {}: {error}",
                                witness.session_id()
                            ))
                        })?;
                    None
                }
            }
            None => None,
        };

        // From this point every non-clone process owner is settled. The exact
        // teardown slot and surface cleanup handle remain entry-owned, so a
        // failed fallible cleanup can safely clear the coordinator and retry.
        if let Some(current_teardown_slot) = captured_teardown_slot.as_ref()
            && !teardown_slot
                .as_ref()
                .is_some_and(|admitted| Arc::ptr_eq(current_teardown_slot, admitted))
        {
            return Err(RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: format!(
                    "durability-reload cleanup for session {} captured a different teardown handoff after coordinator admission",
                    witness.session_id()
                ),
            });
        }
        if let Some(attachment_id) = post_stop_cleanup_attachment_id {
            self.complete_post_stop_cleanup_after_reload_required_if_needed(
                witness.session_id(),
                attachment_id,
            )
            .await?;
        }

        // The rejected boundary may have advanced the physical session head
        // while its RuntimeStore boundary commit failed. Reconcile that exact
        // durable tail through the store-owned recovery protocol before
        // reconstructing the cold runtime registration. Merely replaying the
        // runtime rows can otherwise publish a successor whose archive
        // authority is behind the canonical physical transcript.
        if let Some(store) = self.store.as_ref()
            && store.session_persistence_profile()
                == crate::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1
        {
            match crate::recovery::recover_durable_tail(store.as_ref(), witness.session_id())
                .await
                .map_err(|error| RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "durability-reload tail recovery failed for session {}: {error}",
                        witness.session_id()
                    ),
                })? {
                crate::recovery::DurableTailRecoveryOutcome::Committed { .. }
                | crate::recovery::DurableTailRecoveryOutcome::AlreadyAligned { .. } => {}
                // The tail is a durable session's open run at a committed
                // round. Continuing writes nothing: the cold registration
                // below observes the same tail and keeps the run resumable.
                crate::recovery::DurableTailRecoveryOutcome::Continue { .. } => {}
                crate::recovery::DurableTailRecoveryOutcome::Held => {
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "durability-reload tail recovery held ambiguous evidence for session {}",
                            witness.session_id()
                        ),
                    });
                }
                crate::recovery::DurableTailRecoveryOutcome::Refused => {
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "durability-reload tail recovery refused the exact candidate for session {}",
                            witness.session_id()
                        ),
                    });
                }
            }
        }

        // Prove that the store can execute the complete supported cold
        // recovery path before removing the unreadable process shell. The
        // prepared candidate is typed, exact to this session's canonical
        // runtime id, and cannot publish itself. Retaining it until the final
        // T/L/M revalidation prevents a blind ReloadRequired discard while
        // still leaving a stale witness unable to replace a successor.
        let prepared_recovery = self
            .prepare_archive_session_registration(
                witness.session_id().clone(),
                false,
                operation_preservation.map(|request| ReloadOperationPreservation {
                    request,
                    handed: handed_ops_snapshot,
                }),
            )
            .await?;
        let super::PreparedArchiveSessionRegistration {
            session_id: recovered_session_id,
            runtime_id: recovered_runtime_id,
            entry: mut recovered_entry,
            cold_recovered_generated_draining,
            ops_lifecycle_persistence_receiver: recovered_ops_lifecycle_persistence_receiver,
        } = prepared_recovery;
        if recovered_session_id != *witness.session_id()
            || recovered_runtime_id != Self::logical_runtime_id(witness.session_id())
        {
            return Err(RuntimeDriverError::Internal(format!(
                "prepared durability-reload recovery candidate did not match session {}",
                witness.session_id()
            )));
        }
        if cold_recovered_generated_draining {
            return Err(RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: format!(
                    "durability-reload recovery for session {} reconstructed generated Draining authority that requires canonical unregister recovery",
                    witness.session_id()
                ),
            });
        }
        // This replacement is the ordinary recovered runtime registration,
        // not archive-only reconstruction. Archive ownership remains with the
        // caller's normal retire protocol after the exact degraded shell has
        // been replaced.
        recovered_entry.mechanical_registration = None;

        let registration_transaction_guard = self
            .lock_session_registration_transaction(witness.session_id())
            .await;
        #[cfg(feature = "live")]
        let Some(live_lifecycle_lease) = self
            .acquire_unregister_live_lifecycle_lease(witness.session_id())
            .await?
        else {
            return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
        };
        let mutation_guard = registration_gate
            .lock_settled(SettledGateWait::AfterSettle)
            .await;
        let (replaced, (successor, successor_use)) = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get(witness.session_id()) else {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            };
            if entry.epoch_id != *epoch_id
                || !witness.matches_entry(entry)
                || entry.require_durability_ready().is_ok()
                || !entry
                    .reload_required_discard_coordinator
                    .as_ref()
                    .is_some_and(|current| {
                        current.epoch_id == *epoch_id && current.coordinator_id == coordinator_id
                    })
                || !entry.runtime_loop_teardown_is_as_admitted(teardown_slot.as_ref())
            {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            #[cfg(feature = "live")]
            if !live_lifecycle_lease.matches_gate(&entry.live_lifecycle_gate) {
                return Ok(ReloadRequiredRegistrationUseSettlement::NotCurrent);
            }
            if !matches!(entry.attachment_slot, RuntimeLoopAttachmentSlot::Empty)
                || entry.ops_lifecycle_persistence_worker.is_some()
                || entry.pending_user_interrupt_dispatch.is_some()
            {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "durability-reload cleanup for session {} did not quiesce every process-owned producer",
                        witness.session_id()
                    ),
                });
            }
            if let Some(dispatcher) = entry.composition_signal_dispatcher.as_ref() {
                let recovered_authority = recovered_entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let recovered = recovered_authority.state();
                if recovered.session_id.as_ref()
                    != Some(&super::dsl::SessionId::from_domain(witness.session_id()))
                    || recovered.active_runtime_id.is_some()
                    || recovered.active_fence_token.is_some()
                    || recovered.active_runtime_generation.is_some()
                {
                    return Err(RuntimeDriverError::RecoveryRepairBlocked {
                        evidence_digest: None,
                        reason: format!(
                            "durability-reload composition custody for session {} requires an exact unbound cold successor",
                            witness.session_id()
                        ),
                    });
                }
                // Cold recovery deliberately removes placement authority. At
                // this exact predecessor-to-successor publication, preserve
                // only its delivery endpoint so the existing composition can
                // complete cleanup or prepare its next binding. Receipt-time
                // registration witnesses still fence pre-reload inputs.
                recovered_entry.composition_signal_dispatcher = Some(Arc::clone(dispatcher));
                recovered_entry.composition_materialization_claim_id = None;
            }
            // A holder can read the sealed registry without taking the session
            // map lock. Keep these records private until the replacement is in
            // the map. A failed worker start drops them before releasing readers.
            let prior_registry = Arc::clone(&entry.ops_lifecycle);
            let pending_records = prior_registry
                .prepare_operations_left_at_owner_reload(&recovered_entry.ops_lifecycle)
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "failed to record the operations left at the reload of session {}: {error}",
                        witness.session_id()
                    ))
                })?;
            // The prepared candidate owns only the unstarted receiver until
            // every T/L/M witness has been revalidated. Starting the worker
            // earlier lets a stale-return or cancelled waiter detach its
            // JoinHandle. Spawn at the exact publication point so every
            // started worker is owned by the inserted registration. It is
            // started on the handle the successor was built on.
            #[cfg(test)]
            if self
                .test_fail_next_reload_worker_start
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(RuntimeDriverError::Internal(
                    "injected reload persistence worker start failure".into(),
                ));
            }
            recovered_entry.ops_lifecycle_persistence_worker = match (
                recovered_entry.registration_store.handle().cloned(),
                recovered_ops_lifecycle_persistence_receiver,
            ) {
                (Some(store), Some(receiver)) => Some(spawn_ops_lifecycle_persistence_worker(
                    store,
                    recovered_runtime_id.clone(),
                    receiver,
                    Ok(self.execution_custody.clone()),
                )?),
                (None, None) => None,
                _ => {
                    return Err(RuntimeDriverError::Internal(format!(
                        "prepared durability-reload registration for {} had mismatched ops persistence authority",
                        witness.session_id()
                    )));
                }
            };
            let successor = RuntimeSessionRegistrationWitness::new(
                Arc::downgrade(&self.shared),
                recovered_session_id.clone(),
                recovered_entry.epoch_id.clone(),
                recovered_entry.mutation_gate.downgrade(),
            );
            // The successor's first use, read where it is published: no one
            // can have adopted it yet.
            let successor_use = recovered_entry.registration_use();
            let replaced = sessions.insert(recovered_session_id, recovered_entry);
            pending_records.commit();
            (replaced, (successor, successor_use))
        };
        // The degraded registration is replaced: its agent binding ends here,
        // while the replacement's mutation interval is still held.
        if let Some(replaced) = replaced.as_ref() {
            replaced.agent_binding.retire();
        }
        drop(mutation_guard);
        #[cfg(feature = "live")]
        drop(live_lifecycle_lease);
        drop(registration_transaction_guard);
        drop(replaced);
        tracing::debug!(
            session_id = %witness.session_id(),
            %recovered_runtime_id,
            "atomically replaced durability-degraded registration with recovered cold successor"
        );
        #[cfg(any(test, feature = "test-support"))]
        self.run_reload_required_discard_after_successor_publication_test_hook(
            witness.session_id(),
        )
        .await;
        Ok(ReloadRequiredRegistrationUseSettlement::Discarded {
            successor,
            successor_use,
        })
    }

    /// Unregister only when `witness` still names this machine's exact current
    /// terminal registration and that registration has no executor, active
    /// attachment cleanup, or actor-materialization owner. Completed cleanup
    /// and terminal-publication handles remain available to the canonical
    /// unregister worker; they are mechanical capabilities, not live actor or
    /// attachment authority.
    ///
    /// `Stopped` and `Retired` are the two quiescent lifecycle outcomes used
    /// by runtime disposal. Admission is checked atomically with installation
    /// of the existing machine-owned unregister coordinator while holding the
    /// stable registration transaction and the witness's exact mutation gate.
    /// A stale witness is an idempotent `Ok(false)` and can never remove a
    /// same-SessionId replacement.
    pub async fn unregister_terminal_session_registration_if_current(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
    ) -> Result<bool, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Ok(false);
        }
        self.join_or_start_unregister_teardown_with_admission(
            witness.session_id(),
            Some(witness.epoch_id()),
            UnregisterTeardownCaller::Explicit,
            UnregisterTeardownAdmission::ExactTerminalUnattachedRegistration,
            Some(witness),
            UnregisterTeardownWait::CallerGrace(self.unregister_caller_wait_deadline()),
        )
        .await?
        .require_completed()
    }

    /// [`Self::unregister_terminal_session_registration_if_current`] without
    /// the caller grace: await the exact registration's owned teardown saga to
    /// terminal completion.
    ///
    /// Lifecycle owners that dispose a terminal (`Stopped`/`Retired`)
    /// registration and then act on its absence, such as member retirement
    /// before archive, must observe terminal teardown rather than a grace
    /// return. The saga is coordinator-owned, so a caller dropping this future
    /// never cancels teardown; the admission rules are unchanged, and a stale
    /// witness is an idempotent `Ok(false)`.
    pub async fn unregister_terminal_session_registration_until_terminal_if_current(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
    ) -> Result<bool, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Ok(false);
        }
        self.join_or_start_unregister_teardown_with_admission(
            witness.session_id(),
            Some(witness.epoch_id()),
            UnregisterTeardownCaller::Explicit,
            UnregisterTeardownAdmission::ExactTerminalUnattachedRegistration,
            Some(witness),
            UnregisterTeardownWait::UntilTerminal,
        )
        .await?
        .require_completed()
    }

    /// Take over `witness`'s exact registration when, and only when, it is
    /// the completed residue of a stopped machine-managed attachment: the
    /// attachment stopped, its stop cleanup and post-stop callback completed,
    /// no executor, claim or provisional owner remains, and the registration
    /// is `Stopped` (not `Retired`) and durability-ready. Such a
    /// registration still holds that attachment's retained publication and
    /// cleanup handles, so no new materialization may claim it; this
    /// unregisters it through the canonical unregister saga, awaited to
    /// terminal completion, which consumes those handles as its inputs.
    ///
    /// A stop cleanup still in flight on this exact registration is joined
    /// first, for at most `stop_cleanup_join_bound`, and the decision is made
    /// on its result: the decision reads facts, never a deadline. A cleanup
    /// still running at the bound is answered
    /// [`StoppedRegistrationTakeover::StopCleanupPending`], with nothing
    /// decided or changed; the runtime keeps owning that cleanup. The
    /// decision and the coordinator installation are one atomic admission
    /// under the stable registration transaction and the witness's exact
    /// mutation gate. Anything else is answered typed and
    /// changes nothing: [`StoppedRegistrationTakeover::NotCurrent`] for a
    /// stale witness (a same-`SessionId` replacement is never touched), and
    /// [`StoppedRegistrationTakeover::NotStoppedResidue`] for a registration
    /// that is attached, still or unsuccessfully cleaning up, claimed, never
    /// attached, not Stopped (a Retired runtime included), or
    /// reload-required.
    pub async fn take_over_stopped_attachment_registration_if_current(
        &self,
        witness: &RuntimeSessionRegistrationWitness,
        stop_cleanup_join_bound: std::time::Duration,
    ) -> Result<StoppedRegistrationTakeover, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Ok(StoppedRegistrationTakeover::NotCurrent);
        }
        let in_flight_stop_cleanup = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(witness.session_id()) else {
                return Ok(StoppedRegistrationTakeover::NotCurrent);
            };
            if entry.epoch_id != witness.epoch_id || !witness.matches_entry(entry) {
                return Ok(StoppedRegistrationTakeover::NotCurrent);
            }
            entry
                .runtime_stop_cleanup_coordinator
                .as_ref()
                .filter(|coordinator| {
                    coordinator.epoch_id == entry.epoch_id
                        && coordinator.result_rx.borrow().is_none()
                })
                .map(|coordinator| coordinator.result_rx.clone())
        };
        if let Some(mut result_rx) = in_flight_stop_cleanup {
            // The admission below reads the coordinator's own result: a
            // failed cleanup is not completed residue and is refused there.
            match crate::tokio::time::timeout(
                stop_cleanup_join_bound,
                wait_for_runtime_stop_cleanup_result(&mut result_rx, witness.session_id()),
            )
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    tracing::debug!(
                        session_id = %witness.session_id(),
                        %error,
                        "the joined stop cleanup failed; the takeover admission refuses its residue"
                    );
                }
                Err(_) => return Ok(StoppedRegistrationTakeover::StopCleanupPending),
            }
        }
        match self
            .join_or_start_unregister_teardown_with_admission(
                witness.session_id(),
                Some(witness.epoch_id()),
                UnregisterTeardownCaller::Explicit,
                UnregisterTeardownAdmission::StoppedAttachmentResidue,
                Some(witness),
                UnregisterTeardownWait::UntilTerminal,
            )
            .await?
        {
            UnregisterTeardownWaitOutcome::Completed(true) => {
                Ok(StoppedRegistrationTakeover::Unregistered)
            }
            UnregisterTeardownWaitOutcome::Completed(false) => {
                Ok(StoppedRegistrationTakeover::NotCurrent)
            }
            UnregisterTeardownWaitOutcome::NotStoppedResidue => {
                Ok(StoppedRegistrationTakeover::NotStoppedResidue)
            }
            outcome @ (UnregisterTeardownWaitOutcome::Pending(_)
            | UnregisterTeardownWaitOutcome::UseChanged
            | UnregisterTeardownWaitOutcome::Joined(..)) => {
                outcome.require_completed()?;
                Err(RuntimeDriverError::Internal(format!(
                    "stopped-registration takeover for session {} escaped its terminal wait",
                    witness.session_id()
                )))
            }
        }
    }

    /// Check the issuer of an attachment witness. This says nothing about
    /// whether the attachment is still current or its retirement has finished.
    pub fn owns_executor_attachment_witness(
        &self,
        witness: &RuntimeExecutorAttachmentWitness,
    ) -> bool {
        witness.belongs_to(self)
    }

    /// Unregister only this machine's exact attachment, including joining its
    /// owned retirement. A stale witness is an idempotent `Ok(false)` and
    /// cannot retire a same-session replacement.
    pub async fn unregister_executor_attachment_if_current(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
    ) -> Result<bool, RuntimeDriverError> {
        self.unregister_executor_attachment_if_current_with_queued_inputs(
            witness,
            UnregisterDisposition::STOP,
        )
        .await
    }

    /// [`Self::unregister_executor_attachment_if_current`], beginning the
    /// unregister with `queued_inputs` when this call starts it.
    async fn unregister_executor_attachment_if_current_with_queued_inputs(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
        queued_inputs: UnregisterDisposition,
    ) -> Result<bool, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Ok(false);
        }
        let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()?;
        let Some(guard) = self
            .lock_current_live_session_mutation_gate(witness.session_id())
            .await
            .map_err(degraded_gate_wait_refusal)?
        else {
            return Ok(false);
        };
        self.spawn_executor_attachment_retirement_with_guard(
            witness.clone(),
            guard,
            cleanup_spawner,
            queued_inputs,
        )
        .wait()
        .await
    }

    /// Complete the exact attachment's service cleanup while the caller owns
    /// the stable runtime-turn finalization boundary.
    ///
    /// This is the non-reentrant half of a boundary-owned attachment abort.
    /// After it returns, ordinary exact unregister observes the cleanup as
    /// complete and never attempts to reacquire the caller's boundary.
    pub async fn complete_executor_attachment_cleanup_under_runtime_turn_boundary(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
    ) -> Result<(), RuntimeDriverError> {
        if !witness.belongs_to(self) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "attachment cleanup witness belongs to another machine".to_string(),
            });
        }
        let exact_current = {
            let sessions = self.sessions.read().await;
            sessions.get(witness.session_id()).is_some_and(|entry| {
                entry.epoch_id == witness.epoch_id
                    && (entry.owns_runtime_loop_attachment(witness.attachment_id)
                        || entry.post_stop_cleanup_attachment_id == Some(witness.attachment_id))
            })
        };
        if !exact_current {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: format!(
                    "attachment for session {} changed before boundary-owned cleanup",
                    witness.session_id()
                ),
            });
        }
        self.complete_post_stop_cleanup_if_needed(witness.session_id(), witness.attachment_id, true)
            .await
    }

    /// Acquire exact machine mutation authority for a surface-owned actor and
    /// executor retirement transaction.
    ///
    /// The caller must already hold the service turn-finalization boundary.
    /// Returning `Some` proves that `witness` still names the exact committed,
    /// serving attachment while the returned lease retains the machine gate.
    /// Stale, absent, pending, or already-draining attachments are a no-op.
    pub async fn prepare_executor_attachment_retirement_under_runtime_turn_boundary(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
    ) -> Result<Option<super::PreparedRuntimeExecutorAttachmentRetirement>, RuntimeDriverError>
    {
        if !witness.belongs_to(self) {
            return Ok(None);
        }
        let cleanup_spawner = super::MachineCleanupTaskSpawner::acquire()?;
        let Some(mutation_guard) = self
            .lock_current_live_session_mutation_gate(witness.session_id())
            .await
            .map_err(degraded_gate_wait_refusal)?
        else {
            return Ok(None);
        };
        let exact_serving_attachment = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(witness.session_id()) else {
                drop(mutation_guard);
                return Ok(None);
            };
            let registration_phase = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase;
            entry.epoch_id == witness.epoch_id
                && entry.generated_executor_registration_active()
                && registration_phase != dsl::RegistrationPhase::Draining
                && matches!(
                    &entry.attachment_slot,
                    RuntimeLoopAttachmentSlot::Attached(attachment)
                        if attachment.id == witness.attachment_id
                            && !attachment.wake_tx.is_closed()
                            && !attachment.effect_tx.is_closed()
                )
        };
        if !exact_serving_attachment {
            drop(mutation_guard);
            return Ok(None);
        }
        Ok(Some(
            super::PreparedRuntimeExecutorAttachmentRetirement::new(
                Arc::clone(self),
                witness.clone(),
                mutation_guard,
                cleanup_spawner,
            ),
        ))
    }

    pub(super) fn spawn_executor_attachment_retirement_with_guard(
        self: &Arc<Self>,
        witness: RuntimeExecutorAttachmentWitness,
        mutation_guard: crate::tokio::sync::OwnedMutexGuard<()>,
        cleanup_spawner: super::MachineCleanupTaskSpawner,
        queued_inputs: UnregisterDisposition,
    ) -> super::RuntimeExecutorAttachmentRetirementCompletion {
        let machine = Arc::clone(self);
        let task_witness = witness;
        let (result_tx, result_rx) = crate::tokio::sync::oneshot::channel();
        cleanup_spawner.spawn(async move {
            let result = machine
                .unregister_executor_attachment_if_current_with_guard(
                    task_witness.clone(),
                    super::RunlessTerminalAnnouncement::default(),
                    mutation_guard,
                    queued_inputs,
                )
                .await;
            if let Err(error) = &result {
                tracing::warn!(
                    session_id = %task_witness.session_id(),
                    %error,
                    "owned exact runtime attachment retirement failed"
                );
            }
            let _ = result_tx.send(result);
        });
        super::RuntimeExecutorAttachmentRetirementCompletion::new(result_rx)
    }

    pub(super) async fn commit_pending_executor_attachment<F>(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
        _mutation_guard: &crate::tokio::sync::OwnedMutexGuard<()>,
        should_wake: bool,
        persist_lifecycle_on_commit: bool,
        retain_for_publication: bool,
        on_committed: F,
    ) -> Result<RuntimeExecutorAttachmentWitness, RuntimeDriverError>
    where
        F: FnOnce(&RuntimeExecutorAttachmentWitness) -> Result<(), RuntimeDriverError>,
    {
        async {
            if !witness.belongs_to(self) {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: "pending executor attachment belongs to another machine".to_string(),
                });
            }
            if persist_lifecycle_on_commit && !retain_for_publication {
                let driver = {
                    let sessions = self.sessions.read().await;
                    let entry = sessions.get(witness.session_id()).ok_or(
                        RuntimeDriverError::NotReady {
                            state: RuntimeState::Destroyed,
                        },
                    )?;
                    let exact_pending = entry.epoch_id == witness.epoch_id
                        && matches!(
                            &entry.attachment_slot,
                            RuntimeLoopAttachmentSlot::Pending(attachment)
                                if attachment.id == witness.attachment_id
                                    && !attachment.wake_tx.is_closed()
                                    && !attachment.effect_tx.is_closed()
                        );
                    if !exact_pending {
                        return Err(RuntimeDriverError::StaleAuthority {
                            reason: format!(
                                "pending executor attachment for session {} changed before lifecycle commit",
                                witness.session_id()
                            ),
                        });
                    }
                    Arc::clone(&entry.driver)
                };
                // Persist revival only at the exact attachment commit boundary.
                // Until this succeeds the durable Stopped observation remains
                // truthful and abort can remove the provisional attachment.
                let mut driver_guard = driver.lock().await;
                driver_guard
                    .persist_current_machine_lifecycle("resume")
                    .await?;
            }
            let wake_tx = {
                let mut sessions = self.sessions.write().await;
                let entry = sessions.get_mut(witness.session_id()).ok_or(
                    RuntimeDriverError::NotReady {
                        state: RuntimeState::Destroyed,
                    },
                )?;
                if entry.epoch_id != witness.epoch_id {
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "pending executor attachment for session {} belongs to a stale runtime epoch",
                            witness.session_id()
                        ),
                    });
                }
                if !entry.generated_executor_registration_active() {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: format!(
                            "pending executor attachment for session {} lost its generated registration",
                            witness.session_id()
                        ),
                    });
                }
                let exact_pending = matches!(
                    &entry.attachment_slot,
                    RuntimeLoopAttachmentSlot::Pending(attachment)
                        if attachment.id == witness.attachment_id
                            && !attachment.wake_tx.is_closed()
                            && !attachment.effect_tx.is_closed()
                );
                if !exact_pending {
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "pending executor attachment for session {} is no longer current",
                            witness.session_id()
                        ),
                    });
                }
                if retain_for_publication {
                    // Keep both the mechanical slot and the runtime-loop
                    // serving release pending. The exact M guard remains in
                    // the returned publication lease, whose final commit
                    // publishes all surface-owned state before releasing M.
                    return Ok(witness.clone());
                }
                let mut attachment = match std::mem::replace(
                    &mut entry.attachment_slot,
                    RuntimeLoopAttachmentSlot::Empty,
                ) {
                    RuntimeLoopAttachmentSlot::Pending(attachment) => attachment,
                    other => {
                        entry.attachment_slot = other;
                        return Err(RuntimeDriverError::StaleAuthority {
                            reason: format!(
                                "pending executor attachment for session {} changed before commit",
                                witness.session_id()
                            ),
                        });
                    }
                };
                let wake_tx = attachment.wake_tx.clone();
                let Some(serving_release) = attachment.serving_release.take() else {
                    entry.attachment_slot = RuntimeLoopAttachmentSlot::Pending(attachment);
                    return Err(RuntimeDriverError::Internal(format!(
                        "pending executor attachment for session {} lost its serving release",
                        witness.session_id()
                    )));
                };
                // Panic boundary (see `crate::panic_boundary` for the
                // 2026-07-29 incident WHY): recover + log the payload once
                // per distinct payload and carry it in the typed error.
                let publication = crate::panic_boundary::run_boundary_guarded(
                    &self.boundary_panic_log_gate,
                    "surface-activation",
                    witness.session_id(),
                    |detail| {
                        format!(
                            "surface activation panicked while committing attachment for session {}: {detail}",
                            witness.session_id()
                        )
                    },
                    || on_committed(witness),
                )
                .and_then(std::convert::identity);
                if let Err(error) = publication {
                    attachment.serving_release = Some(serving_release);
                    entry.attachment_slot = RuntimeLoopAttachmentSlot::Pending(attachment);
                    return Err(error);
                }
                if let Err(error) = serving_release.release() {
                    // Callback publications are required to be reversible
                    // until this returns. The caller still owns M and unwinds
                    // those staged values before exact abort.
                    entry.attachment_slot = RuntimeLoopAttachmentSlot::Pending(attachment);
                    return Err(error);
                }
                entry.attachment_slot = RuntimeLoopAttachmentSlot::Attached(attachment);
                if persist_lifecycle_on_commit {
                    entry
                        .pending_revival_lifecycle_persist
                        .store(false, std::sync::atomic::Ordering::Release);
                }
                wake_tx
            };
            self.record_attachment_commit();
            if should_wake {
                let _ = wake_tx.try_send(());
            }
            Ok(witness.clone())
        }
        .await
    }

    /// Finish an exact retained attachment publication while the caller still
    /// owns the same session mutation gate used to prepare the attachment.
    ///
    /// The runtime-loop serving token is released only here. Because M remains
    /// held through the synchronous publication callback, the loop cannot
    /// mutate session state between serving release and publication of the
    /// attachment-bound sidecars.
    pub(super) async fn commit_retained_executor_attachment_publication<F>(
        self: &Arc<Self>,
        witness: &RuntimeExecutorAttachmentWitness,
        _mutation_guard: &crate::tokio::sync::OwnedMutexGuard<()>,
        should_wake: bool,
        persist_lifecycle_on_commit: bool,
        on_committed: F,
    ) -> Result<RuntimeExecutorAttachmentWitness, RuntimeDriverError>
    where
        F: FnOnce(
            &RuntimeExecutorAttachmentWitness,
            SessionMutationGate,
        ) -> Result<(), RuntimeDriverError>,
    {
        if !witness.belongs_to(self) {
            return Err(RuntimeDriverError::StaleAuthority {
                reason: "retained executor attachment belongs to another machine".to_string(),
            });
        }
        if persist_lifecycle_on_commit {
            let driver = {
                let sessions = self.sessions.read().await;
                let entry =
                    sessions
                        .get(witness.session_id())
                        .ok_or(RuntimeDriverError::NotReady {
                            state: RuntimeState::Destroyed,
                        })?;
                let exact_pending = entry.epoch_id == witness.epoch_id
                    && matches!(
                        &entry.attachment_slot,
                        RuntimeLoopAttachmentSlot::Pending(attachment)
                            if attachment.id == witness.attachment_id
                                && !attachment.wake_tx.is_closed()
                                && !attachment.effect_tx.is_closed()
                                && attachment.serving_release.is_some()
                    );
                if !exact_pending {
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "retained executor attachment for session {} changed before lifecycle publication",
                            witness.session_id()
                        ),
                    });
                }
                Arc::clone(&entry.driver)
            };
            let mut driver_guard = driver.lock().await;
            driver_guard
                .persist_current_machine_lifecycle("resume")
                .await?;
        }
        let wake_tx = {
            let mut sessions = self.sessions.write().await;
            let entry =
                sessions
                    .get_mut(witness.session_id())
                    .ok_or(RuntimeDriverError::NotReady {
                        state: RuntimeState::Destroyed,
                    })?;
            if entry.epoch_id != witness.epoch_id {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "retained executor attachment for session {} belongs to a stale runtime epoch",
                        witness.session_id()
                    ),
                });
            }
            if !entry.generated_executor_registration_active() {
                return Err(RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "retained executor attachment for session {} lost its generated registration",
                        witness.session_id()
                    ),
                });
            }
            let exact_pending = matches!(
                &entry.attachment_slot,
                RuntimeLoopAttachmentSlot::Pending(attachment)
                    if attachment.id == witness.attachment_id
                        && !attachment.wake_tx.is_closed()
                        && !attachment.effect_tx.is_closed()
                        && attachment.serving_release.is_some()
            );
            if !exact_pending {
                return Err(RuntimeDriverError::StaleAuthority {
                    reason: format!(
                        "retained executor attachment for session {} is no longer the exact non-serving candidate",
                        witness.session_id()
                    ),
                });
            }
            let session_mutation_gate = entry.mutation_gate.clone();
            let mut attachment = match std::mem::replace(
                &mut entry.attachment_slot,
                RuntimeLoopAttachmentSlot::Empty,
            ) {
                RuntimeLoopAttachmentSlot::Pending(attachment) => attachment,
                other => {
                    entry.attachment_slot = other;
                    return Err(RuntimeDriverError::StaleAuthority {
                        reason: format!(
                            "retained executor attachment for session {} changed before final publication",
                            witness.session_id()
                        ),
                    });
                }
            };
            let wake_tx = attachment.wake_tx.clone();
            let Some(serving_release) = attachment.serving_release.take() else {
                entry.attachment_slot = RuntimeLoopAttachmentSlot::Pending(attachment);
                return Err(RuntimeDriverError::Internal(format!(
                    "retained executor attachment for session {} lost its serving release",
                    witness.session_id()
                )));
            };
            // Panic boundary (see `crate::panic_boundary` for the 2026-07-29
            // incident WHY): recover + log the payload once per distinct
            // payload and carry it in the typed error.
            let publication = crate::panic_boundary::run_boundary_guarded(
                &self.boundary_panic_log_gate,
                "surface-publication",
                witness.session_id(),
                |detail| {
                    format!(
                        "surface publication panicked for retained attachment {}: {detail}",
                        witness.session_id()
                    )
                },
                || on_committed(witness, session_mutation_gate),
            )
            .and_then(std::convert::identity);
            if let Err(error) = publication {
                // Publication failed before the serving token was consumed.
                // Restore the token and exact pending slot so the caller's
                // retained M lease can abort or retry without ever exposing a
                // serving runtime.
                attachment.serving_release = Some(serving_release);
                entry.attachment_slot = RuntimeLoopAttachmentSlot::Pending(attachment);
                return Err(error);
            }
            if let Err(error) = serving_release.release() {
                // The receiver is already gone, so the candidate cannot ever
                // serve. Keep it Pending for exact abort. Reversible surface
                // and residency publications unwind synchronously while the
                // caller still owns M.
                entry.attachment_slot = RuntimeLoopAttachmentSlot::Pending(attachment);
                return Err(error);
            }
            entry.attachment_slot = RuntimeLoopAttachmentSlot::Attached(attachment);
            if persist_lifecycle_on_commit {
                entry
                    .pending_revival_lifecycle_persist
                    .store(false, std::sync::atomic::Ordering::Release);
            }
            wake_tx
        };
        self.record_attachment_commit();
        if should_wake {
            let _ = wake_tx.try_send(());
        }
        Ok(witness.clone())
    }

    /// Observe runtime attachments becoming serving.
    ///
    /// The generation advances once each time an executor attachment is
    /// committed as serving, after the session entry publishes it, so a
    /// session whose earlier delivery failed because it was not attached can
    /// be retried on a typed signal instead of a timer. In-process only.
    pub fn subscribe_attachment_commits(&self) -> crate::tokio::sync::watch::Receiver<u64> {
        self.attachment_commits.subscribe()
    }

    fn record_attachment_commit(&self) {
        self.attachment_commits
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// Abort the exact pending attachment `witness` names, under its M. The
    /// attachment never served, so its unregister asks to keep every input
    /// the registration recovered from the store; the machine grants that
    /// only while the registration served no live work, and stops every
    /// input otherwise. Either way, the inputs bound to a run the
    /// registration marked resumable whose stop was asked end as stopped.
    pub(super) async fn abort_pending_executor_attachment(
        self: &Arc<Self>,
        witness: RuntimeExecutorAttachmentWitness,
        runless_terminal: super::RunlessTerminalAnnouncement,
        mutation_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), RuntimeDriverError> {
        self.unregister_executor_attachment_if_current_with_guard(
            witness,
            runless_terminal,
            mutation_guard,
            UnregisterDisposition::KEEP,
        )
        .await
        .map(|_| ())
    }

    /// Unregister the exact attachment `witness` names, under its M.
    ///
    /// `runless_terminal` carries the runless terminals committed under that
    /// M. It is told once M and the session table are released, before the
    /// teardown is awaited: post-stop cleanup may take arbitrarily long, and
    /// a terminal that is already readable does not wait for it. It is
    /// declared before `mutation_guard` so that an early return drops M
    /// first. `queued_inputs` is the disposition the unregister begins with
    /// when this call starts it: an attachment that never served (a pending
    /// attachment's abort, a failed startup's cleanup) asks to keep what the
    /// registration recovered, every other caller stops.
    pub(super) async fn unregister_executor_attachment_if_current_with_guard(
        self: &Arc<Self>,
        witness: RuntimeExecutorAttachmentWitness,
        runless_terminal: super::RunlessTerminalAnnouncement,
        mutation_guard: crate::tokio::sync::OwnedMutexGuard<()>,
        queued_inputs: UnregisterDisposition,
    ) -> Result<bool, RuntimeDriverError> {
        if !witness.belongs_to(self) {
            drop(mutation_guard);
            return Ok(false);
        }
        let (registration_phase, registration) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(witness.session_id()) else {
                drop(mutation_guard);
                return Ok(false);
            };
            if entry.epoch_id != witness.epoch_id {
                drop(mutation_guard);
                return Ok(false);
            }
            let registration_phase = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase;
            let exact_attachment_is_current = entry
                .owns_runtime_loop_attachment(witness.attachment_id)
                || (registration_phase == dsl::RegistrationPhase::Draining
                    && entry.post_stop_cleanup_attachment_id == Some(witness.attachment_id));
            if !exact_attachment_is_current {
                drop(mutation_guard);
                return Ok(false);
            }
            (
                registration_phase,
                self.registration_for_entry(witness.session_id(), entry),
            )
        };

        if registration_phase != dsl::RegistrationPhase::Draining {
            let staged = self
                .stage_begin_unregister_session_authority(witness.session_id(), queued_inputs)
                .await
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
            self.commit_session_dsl_transition(
                witness.session_id(),
                staged,
                "BeginUnregisterSession(exact attachment abort)",
            )
            .await
            .map_err(RuntimeDriverError::Internal)?;
        }
        drop(mutation_guard);
        drop(runless_terminal);
        self.join_or_start_unregister_teardown_with_queued_inputs(
            witness.session_id(),
            Some(witness.epoch_id()),
            UnregisterTeardownCaller::ObservedRegistration(&registration),
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            None,
            UnregisterTeardownWait::UntilTerminal,
            queued_inputs,
        )
        .await?;
        Ok(true)
    }

    /// Unregister a session's runtime driver through the owned teardown saga.
    ///
    /// Durably opens `BeginUnregisterSession`, joins or performs the exact
    /// ordinary-stop cleanup, closes generated teardown obligations, commits
    /// `UnregisterSession`, and only then removes the registered entry.
    pub async fn unregister_session(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_unregister_teardown(session_id, None, UnregisterTeardownCaller::Explicit)
            .await
    }

    /// Unregister only while `registration` still names this machine's exact
    /// current session registration. Unlike terminal-registration cleanup,
    /// this admits the ordinary attached-runtime teardown path. A stale or
    /// absent registration is an idempotent `Ok(false)` and can never open or
    /// join teardown for a same-SessionId replacement.
    pub async fn unregister_session_registration_if_current(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Result<bool, RuntimeDriverError> {
        if !registration.belongs_to(self) {
            return Ok(false);
        }
        self.join_or_start_unregister_teardown_with_admission(
            registration.session_id(),
            Some(registration.epoch_id()),
            UnregisterTeardownCaller::Explicit,
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            Some(registration),
            UnregisterTeardownWait::CallerGrace(self.unregister_caller_wait_deadline()),
        )
        .await?
        .require_completed()
    }

    /// Unregister one exact current registration and await its owned teardown
    /// saga to terminal completion, past the ordinary caller grace that
    /// [`Self::unregister_session_registration_if_current`] applies.
    ///
    /// This serves every caller that must observe terminal teardown of one
    /// exact registration before acting on its absence: process-lifecycle
    /// owners that must not exit while cleanup remains in flight, and
    /// reoccupation callers (for example stale live-session discard ahead of
    /// `turn/start`) that must not rematerialize the same `SessionId` until
    /// the previous incarnation's teardown has reached terminal completion.
    /// The saga is coordinator-owned, so a caller dropping this future never
    /// cancels teardown. The exact witness keeps a later same-SessionId
    /// registration outside this teardown authority: a stale or absent
    /// registration is an idempotent `Ok(false)`.
    pub async fn unregister_session_registration_until_terminal_if_current(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Result<bool, RuntimeDriverError> {
        if !registration.belongs_to(self) {
            return Ok(false);
        }
        self.join_or_start_unregister_teardown_with_admission(
            registration.session_id(),
            Some(registration.epoch_id()),
            UnregisterTeardownCaller::Explicit,
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            Some(registration),
            UnregisterTeardownWait::UntilTerminal,
        )
        .await?
        .require_completed()
    }

    /// [`Self::unregister_session_registration_until_terminal_if_current`]
    /// with the unregister's disposition for the run in flight and the inputs
    /// queued behind it ([`UnregisterQueuedInputs`]), recorded as
    /// [`Self::observe_unregister_session_registration_with_queued_inputs_if_current`]
    /// records it: a call that joins an unregister already in progress keeps
    /// the disposition that unregister began with. A graceful process
    /// shutdown passes [`MeerkatMachine::graceful_shutdown_queued_inputs`].
    pub async fn unregister_session_registration_until_terminal_with_queued_inputs_if_current(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
        queued_inputs: UnregisterQueuedInputs,
    ) -> Result<bool, RuntimeDriverError> {
        let queued_inputs = queued_inputs
            .recorded()
            .map_err(RuntimeDriverError::QueuedInputsRefused)?;
        if !registration.belongs_to(self) {
            return Ok(false);
        }
        self.join_or_start_unregister_teardown_with_queued_inputs(
            registration.session_id(),
            Some(registration.epoch_id()),
            UnregisterTeardownCaller::Explicit,
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            Some(registration),
            UnregisterTeardownWait::UntilTerminal,
            queued_inputs,
        )
        .await?
        .require_completed()
    }

    /// [`Self::unregister_session_registration_until_terminal_with_queued_inputs_if_current`]
    /// that also answers, once the unregister reached terminal completion,
    /// the disposition the machine recorded for it
    /// ([`RuntimeSessionUnregisterObserver::queued_inputs`]): for the
    /// unregister this call started, or the one already in progress that it
    /// joined, whatever `queued_inputs` asked for. Nothing is polled: the
    /// unregister's owned worker publishes the recorded disposition to this
    /// call as soon as the machine began the unregister. `Ok(None)` where
    /// that method answers `Ok(false)` (the registration is stale or absent,
    /// and nothing was started or joined), and when the unregister found the
    /// registration already gone, so that the machine recorded nothing for
    /// it.
    pub async fn unregister_session_registration_until_terminal_reporting_queued_inputs_if_current(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
        queued_inputs: UnregisterQueuedInputs,
    ) -> Result<Option<UnregisterQueuedInputs>, RuntimeDriverError> {
        match self
            .observe_unregister_session_registration_with_queued_inputs_if_current(
                registration,
                queued_inputs,
            )
            .await?
        {
            RuntimeSessionUnregisterAdmission::NotCurrent => Ok(None),
            RuntimeSessionUnregisterAdmission::Pending(mut observer) => {
                observer.wait_for_result().await?;
                Ok(observer.queued_inputs())
            }
            // Only the runtime loop's own teardown watcher is answered from a
            // completed result; an explicit admission starts or joins.
            RuntimeSessionUnregisterAdmission::Completed => Err(RuntimeDriverError::Internal(
                "an explicit unregister admission answered a completed watcher result".to_string(),
            )),
        }
    }

    /// Close one exact current registration while it is quiescent, or finish
    /// its orphaned drain, then await its owned teardown to terminal completion.
    ///
    /// This is the close admission for a caller that must never interrupt
    /// the session's own work (an administrative close, for example). It
    /// takes the registration's own session mutation gate, which ingress
    /// admission and runtime-loop queue admission also take, and checks the
    /// machine-owned truth under it: a non-terminal input or a run in flight
    /// answers [`RuntimeSessionQuiescentClose::Busy`] and stages nothing, so
    /// the running owner keeps serving and every retained input stays queued
    /// work. Otherwise the canonical unregister coordinator is installed
    /// first and handed the held mutation gate: its owned worker commits
    /// `BeginUnregisterSession` before the gate is released, so no input can
    /// be admitted between the check and the drain window and no run exists
    /// for the saga to interrupt. A caller cancelled after that point leaves
    /// the close owned; nothing mutates before it. The registration
    /// transaction only covers the check and the coordinator installation:
    /// the installed coordinator is the replacement fence while the prefix
    /// persists, so a same-ID registration gets its typed refusal and a
    /// duplicate close its answer without waiting for that persistence. The
    /// close, join and cleanup saga, the exact registration identity and the
    /// durable history are then exactly those of
    /// [`Self::unregister_session_registration_until_terminal_if_current`].
    ///
    /// A drain window or finalization that lost its owner (a prefix whose
    /// persistence failed, for example) is finished through the same
    /// canonical saga rather than reported as closing, unless a run is still
    /// in flight. Like any unregister, that saga abandons every input the
    /// drain still holds (reason `Stopped`) and resolves its completion as
    /// runtime-terminated. Successful completion of this recovery answers
    /// [`RuntimeSessionQuiescentClose::ClosedOrphanedDrain`], even when the
    /// drain held no inputs; only a quiescent admission answers
    /// [`RuntimeSessionQuiescentClose::Closed`]. A registration whose
    /// coordinator is installed
    /// answers [`RuntimeSessionQuiescentClose::AlreadyClosing`] from a
    /// read-only check, made before the registration transaction and again
    /// before the mutation gate, so this close never waits behind another
    /// close's prefix persistence.
    ///
    /// A read of [`Self::session_has_active_inputs`] followed by an ordinary
    /// unregister is not equivalent: input admitted between the two would be
    /// interrupted by the unregister's hard cancel.
    pub async fn unregister_session_registration_until_terminal_if_quiescent(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Result<RuntimeSessionQuiescentClose, RuntimeDriverError> {
        if !registration.belongs_to(self) {
            return Ok(RuntimeSessionQuiescentClose::NotCurrent);
        }
        let session_id = registration.session_id();
        let Some(registration_gate) = registration.registration_gate() else {
            return Ok(RuntimeSessionQuiescentClose::NotCurrent);
        };
        // A close already owned by an installed coordinator holds the
        // mutation gate through its prefix persistence: answer from the exact
        // coordinator instead of queueing behind it. An absent or changed
        // state falls through to the gated decision below.
        if self
            .registration_has_installed_unregister_coordinator(registration)
            .await
        {
            return Ok(RuntimeSessionQuiescentClose::AlreadyClosing);
        }
        // T, then the witness's exact M: the order every coordinator
        // installer takes. Nothing below mutates before the coordinator owns
        // the close, so cancelling this caller before then changes nothing.
        let registration_transaction_guard =
            self.lock_session_registration_transaction(session_id).await;
        // A close that installed its coordinator while this one queued on T
        // holds M through its prefix persistence. Check again before waiting
        // on M, so this close never holds T through that persistence.
        if self
            .registration_has_installed_unregister_coordinator(registration)
            .await
        {
            return Ok(RuntimeSessionQuiescentClose::AlreadyClosing);
        }
        let mutation_guard = self
            .lock_live_session_mutation_gate(session_id, &registration_gate)
            .await
            .map_err(degraded_gate_wait_refusal)?;
        let (driver, finalization_pending) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(RuntimeSessionQuiescentClose::NotCurrent);
            };
            if &entry.epoch_id != registration.epoch_id() || !registration.matches_entry(entry) {
                return Ok(RuntimeSessionQuiescentClose::NotCurrent);
            }
            if entry.unregister_coordinator.is_some() {
                return Ok(RuntimeSessionQuiescentClose::AlreadyClosing);
            }
            // A predecessor settlement's internal registration leaves only
            // through the settlement's exact removal: no close starts on it.
            if entry.is_predecessor_settlement() {
                return Err(RuntimeDriverError::UnregisterInProgress {
                    runtime_id: entry.runtime_id.clone(),
                });
            }
            (
                Arc::clone(&entry.driver),
                entry.pending_unregister_finalization.is_some(),
            )
        };
        let state = self.session_dsl_state(session_id).await.map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "generated registration state unavailable for quiescent close of session {session_id}: {error}"
            ))
        })?;
        if finalization_pending
            || state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
        {
            // A drain window or finalization that lost its owner, for
            // example a prefix whose persistence failed. Ingress is already
            // closed, so the canonical teardown admits nothing new; it still
            // never interrupts a run that is in flight.
            if state.current_run_id.is_some()
                || state.lifecycle_phase == crate::meerkat_machine::dsl::MeerkatPhase::Running
            {
                return Ok(RuntimeSessionQuiescentClose::Busy);
            }
            drop(mutation_guard);
            drop(registration_transaction_guard);
            let closed = self
                .join_or_start_unregister_teardown_with_admission(
                    session_id,
                    Some(registration.epoch_id()),
                    UnregisterTeardownCaller::Explicit,
                    UnregisterTeardownAdmission::AnyCurrentRegistration,
                    Some(registration),
                    UnregisterTeardownWait::UntilTerminal,
                )
                .await?
                .require_completed()?;
            return Ok(if closed {
                RuntimeSessionQuiescentClose::ClosedOrphanedDrain
            } else {
                RuntimeSessionQuiescentClose::NotCurrent
            });
        }
        if self
            .registration_holds_active_work(session_id, &driver)
            .await?
        {
            return Ok(RuntimeSessionQuiescentClose::Busy);
        }
        // Quiescent under T and M. Install the canonical coordinator and hand
        // it M in one synchronous step: the owned worker, not this caller,
        // commits `BeginUnregisterSession` while M still excludes ingress,
        // persists it, and runs the ordinary saga. A caller cancelled from
        // here on leaves the close owned.
        let (epoch_id, coordinator_id, result_tx, mut result_rx, teardown_slot) = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(session_id) else {
                return Ok(RuntimeSessionQuiescentClose::NotCurrent);
            };
            if &entry.epoch_id != registration.epoch_id() || !registration.matches_entry(entry) {
                return Ok(RuntimeSessionQuiescentClose::NotCurrent);
            }
            if entry.unregister_coordinator.is_some() {
                return Ok(RuntimeSessionQuiescentClose::AlreadyClosing);
            }
            if entry.reload_required_discard_coordinator.is_some() {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "durability-reload disposal is already in progress for session {session_id}"
                    ),
                });
            }
            if let Some(active) = active_runtime_stop_coordinator()
                && entry
                    .runtime_stop_cleanup_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| coordinator.coordinator_id == active)
            {
                return Err(RuntimeDriverError::Internal(format!(
                    "unregister teardown for session {session_id} attempted to join its own coordinator task (runtime-stop cleanup)"
                )));
            }
            if let Some(teardown_slot) = entry.runtime_loop_teardown.as_ref() {
                // As for any deliberate caller-owned unregister: supersede a
                // retained loop teardown result while holding the map lock.
                teardown_slot.clear_last_unregister_result();
            }
            let epoch_id = entry.epoch_id.clone();
            let coordinator_id = uuid::Uuid::new_v4();
            let (result_tx, result_rx) = crate::tokio::sync::watch::channel(None);
            entry.unregister_coordinator = Some(UnregisterTeardownCoordinator {
                epoch_id: epoch_id.clone(),
                coordinator_id,
                result_rx: result_rx.clone(),
                queued_inputs: UnregisterDisposition::STOP,
                recorded: UnregisterRecordedDisposition::default(),
            });
            (
                epoch_id,
                coordinator_id,
                result_tx,
                result_rx,
                entry.runtime_loop_teardown.clone(),
            )
        };
        // T covers the check and the installation only. From here the
        // installed coordinator fences replacement, as in the ordinary saga
        // after its first section: a same-ID registration observes it and
        // refuses typed instead of waiting for the prefix persistence.
        drop(registration_transaction_guard);
        self.spawn_owned_unregister_coordinator(
            session_id,
            epoch_id,
            coordinator_id,
            result_tx,
            teardown_slot,
            OwnedUnregisterStart::QuiescentPrefix(QuiescentClosePrefix {
                mutation_guard,
                driver,
            }),
        );
        loop {
            if let Some(result) = result_rx.borrow().clone() {
                return result.map(|()| RuntimeSessionQuiescentClose::Closed);
            }
            result_rx.changed().await.map_err(|_| {
                RuntimeDriverError::Internal(format!(
                    "unregister coordinator result channel closed for session {session_id}"
                ))
            })?;
        }
    }

    /// Unregister `session_id`'s current registration and join its teardown
    /// until terminal: the exact current registration witness is captured and
    /// joined through
    /// [`Self::unregister_session_registration_until_terminal_if_current`].
    /// `Ok(false)` when no registration is current, or when the captured one
    /// was replaced before admission (a replacement is never torn down).
    ///
    /// Use this where the caller acts on the runtime being gone (post-archive
    /// surface cleanup, compensation of a registration the caller created)
    /// rather than [`Self::unregister_session`]. Its bounded caller grace
    /// answers a still-running saga with typed `UnregisterInProgress`, which
    /// such a caller would otherwise misreport as a failed cleanup. The saga
    /// is coordinator-owned, so dropping this future never cancels teardown.
    pub async fn unregister_current_session_registration_until_terminal(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        let Some(registration) = self.current_session_registration_witness(session_id).await else {
            return Ok(false);
        };
        self.unregister_session_registration_until_terminal_if_current(&registration)
            .await
    }

    /// Atomically start or join unregister for `registration` and return a
    /// read-only observer when its exact coordinator remains in progress.
    /// This never waits for teardown and never retries by SessionId after the
    /// captured registration has been replaced.
    pub async fn observe_unregister_session_registration_if_current(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Result<RuntimeSessionUnregisterAdmission, RuntimeDriverError> {
        self.observe_unregister_session_registration_with_queued_inputs_if_current(
            registration,
            UnregisterQueuedInputs::Stop,
        )
        .await
    }

    /// [`Self::observe_unregister_session_registration_if_current`] for a
    /// caller that handed `registration` back and read its use
    /// ([`Self::session_registration_use`]) when it did, such as a mob
    /// Shutdown that leaves a member's unregister pending.
    ///
    /// A later owner can take a registration over without replacing it (a
    /// `register_session` that reuses it, an executor attachment or an actor
    /// materialization that adopts it in place), and the exact witness alone
    /// cannot tell that apart. Every such adoption stamps the registration
    /// with a fresh use, so this call starts or joins the unregister only
    /// while the use is still `expected_use`, and answers `Changed`
    /// otherwise, without starting or joining anything. The check is made
    /// under the session map lock, where every adoption stamps the use, in
    /// the same decision that starts or joins the coordinator; a start also
    /// holds the registration transaction and the registration's mutation
    /// gate. Once the coordinator is installed, an adoption of the same
    /// registration joins its unregister instead.
    pub async fn observe_unregister_session_registration_if_use_unchanged(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
        expected_use: RuntimeSessionRegistrationUse,
    ) -> Result<RuntimeSessionUnregisterUseAdmission, RuntimeDriverError> {
        self.observe_unregister_session_registration_with_queued_inputs_if_use_unchanged(
            registration,
            expected_use,
            UnregisterQueuedInputs::Stop,
        )
        .await
    }

    /// [`Self::observe_unregister_session_registration_if_current`] with the
    /// unregister's disposition for inputs still queued behind the running
    /// turn ([`UnregisterQueuedInputs`]). The disposition is recorded with the
    /// unregister's durable progress when this call starts the unregister, so
    /// a convergence recovered after a crash applies the same one. A call
    /// that joins an unregister already in progress keeps the disposition
    /// that unregister began with, whatever this call passes.
    pub async fn observe_unregister_session_registration_with_queued_inputs_if_current(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
        queued_inputs: UnregisterQueuedInputs,
    ) -> Result<RuntimeSessionUnregisterAdmission, RuntimeDriverError> {
        let queued_inputs = queued_inputs
            .recorded()
            .map_err(RuntimeDriverError::QueuedInputsRefused)?;
        if !registration.belongs_to(self) {
            return Ok(RuntimeSessionUnregisterAdmission::NotCurrent);
        }
        match self
            .join_or_start_unregister_teardown_with_queued_inputs(
                registration.session_id(),
                Some(registration.epoch_id()),
                UnregisterTeardownCaller::Explicit,
                UnregisterTeardownAdmission::AnyCurrentRegistration,
                Some(registration),
                UnregisterTeardownWait::ReturnObserver,
                queued_inputs,
            )
            .await?
        {
            UnregisterTeardownWaitOutcome::Completed(true) => {
                Ok(RuntimeSessionUnregisterAdmission::Completed)
            }
            UnregisterTeardownWaitOutcome::Completed(false) => {
                Ok(RuntimeSessionUnregisterAdmission::NotCurrent)
            }
            UnregisterTeardownWaitOutcome::Pending(observer) => {
                Ok(RuntimeSessionUnregisterAdmission::Pending(observer))
            }
            UnregisterTeardownWaitOutcome::Joined(..) => Err(RuntimeDriverError::Internal(
                "unregister observer admission returned a caller-grace wait".to_string(),
            )),
            UnregisterTeardownWaitOutcome::UseChanged => Err(RuntimeDriverError::Internal(
                "an ungated unregister observer admission answered a use change".to_string(),
            )),
            UnregisterTeardownWaitOutcome::NotStoppedResidue => Err(RuntimeDriverError::Internal(
                "an unregister observer admission answered a stopped-residue refusal".to_string(),
            )),
        }
    }

    /// [`Self::observe_unregister_session_registration_if_use_unchanged`] with
    /// the unregister's disposition for queued inputs, as
    /// [`Self::observe_unregister_session_registration_with_queued_inputs_if_current`]
    /// records it. `Changed` starts and joins nothing, so it records nothing.
    pub async fn observe_unregister_session_registration_with_queued_inputs_if_use_unchanged(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
        expected_use: RuntimeSessionRegistrationUse,
        queued_inputs: UnregisterQueuedInputs,
    ) -> Result<RuntimeSessionUnregisterUseAdmission, RuntimeDriverError> {
        let queued_inputs = queued_inputs
            .recorded()
            .map_err(RuntimeDriverError::QueuedInputsRefused)?;
        if !registration.belongs_to(self) {
            return Ok(RuntimeSessionUnregisterUseAdmission::Admitted(
                RuntimeSessionUnregisterAdmission::NotCurrent,
            ));
        }
        let admission = match self
            .join_or_start_unregister_teardown_with_queued_inputs(
                registration.session_id(),
                Some(registration.epoch_id()),
                UnregisterTeardownCaller::Explicit,
                UnregisterTeardownAdmission::UnchangedRegistrationUse(expected_use),
                Some(registration),
                UnregisterTeardownWait::ReturnObserver,
                queued_inputs,
            )
            .await?
        {
            UnregisterTeardownWaitOutcome::UseChanged => {
                return Ok(RuntimeSessionUnregisterUseAdmission::Changed);
            }
            UnregisterTeardownWaitOutcome::Completed(true) => {
                RuntimeSessionUnregisterAdmission::Completed
            }
            UnregisterTeardownWaitOutcome::Completed(false) => {
                RuntimeSessionUnregisterAdmission::NotCurrent
            }
            UnregisterTeardownWaitOutcome::Pending(observer) => {
                RuntimeSessionUnregisterAdmission::Pending(observer)
            }
            UnregisterTeardownWaitOutcome::Joined(..) => {
                return Err(RuntimeDriverError::Internal(
                    "use-gated unregister observer admission returned a caller-grace wait"
                        .to_string(),
                ));
            }
            UnregisterTeardownWaitOutcome::NotStoppedResidue => {
                return Err(RuntimeDriverError::Internal(
                    "use-gated unregister observer admission answered a stopped-residue refusal"
                        .to_string(),
                ));
            }
        };
        Ok(RuntimeSessionUnregisterUseAdmission::Admitted(admission))
    }

    /// The use ([`RuntimeSessionRegistrationUse`]) `registration` has now,
    /// while it is this machine's exact current registration of its session;
    /// `None` otherwise. A caller that hands the registration back reads it,
    /// so a later use-gated call can tell whether anyone has taken the
    /// registration since.
    pub async fn session_registration_use(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> Option<RuntimeSessionRegistrationUse> {
        if !registration.belongs_to(self) {
            return None;
        }
        let sessions = self.sessions.read().await;
        let entry = sessions.get(registration.session_id())?;
        (entry.epoch_id == *registration.epoch_id() && registration.matches_entry(entry))
            .then(|| entry.registration_use())
    }

    /// Start or join the one owned ordinary-stop operation for this epoch.
    /// The coordinator owns both effect delivery and exact-executor cleanup;
    /// callers only join its typed result.
    pub(super) async fn request_runtime_stop(
        &self,
        session_id: &SessionId,
        reason: String,
    ) -> Result<(), RuntimeDriverError> {
        self.request_runtime_stop_with_wait(session_id, reason, RuntimeStopCallerWait::CallerGrace)
            .await
    }

    /// [`Self::request_runtime_stop`] with an explicit caller wait policy.
    ///
    /// Every exit that can surface `RuntimeStopInProgress` under
    /// [`RuntimeStopCallerWait::CallerGrace`] (the ordinary stop coordinator,
    /// and the canonical unregister owner joined when generated Draining is
    /// observed before or after the stop) instead awaits terminal completion
    /// under [`RuntimeStopCallerWait::UntilTerminal`].
    pub(super) async fn request_runtime_stop_with_wait(
        &self,
        session_id: &SessionId,
        reason: String,
        wait: RuntimeStopCallerWait,
    ) -> Result<(), RuntimeDriverError> {
        let generated_draining = self.session_dsl_state(session_id).await.is_ok_and(|state| {
            state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
        });
        if generated_draining {
            return match self
                .unregister_session_inner_with_wait(session_id, wait)
                .await
            {
                Err(RuntimeDriverError::UnregisterInProgress { .. }) => {
                    Err(RuntimeDriverError::RuntimeStopInProgress {
                        runtime_id: LogicalRuntimeId::for_session(session_id),
                    })
                }
                result => result,
            };
        }
        let observed_teardown = {
            let sessions = self.sessions.read().await;
            sessions.get(session_id).and_then(|entry| {
                entry
                    .runtime_loop_teardown
                    .as_ref()
                    .map(|slot| (entry.epoch_id.clone(), Arc::clone(slot)))
            })
        };
        let caller = match wait {
            RuntimeStopCallerWait::CallerGrace => RuntimeStopCleanupCaller::ExplicitStop,
            RuntimeStopCallerWait::UntilTerminal => {
                RuntimeStopCleanupCaller::ExplicitStopUntilTerminal
            }
        };
        let stop_result = self
            .join_or_start_runtime_stop_cleanup(session_id, caller, Some(reason), None)
            .await;
        if matches!(
            &stop_result,
            Err(RuntimeDriverError::RuntimeStopInProgress { .. })
        ) && self.session_dsl_state(session_id).await.is_ok_and(|state| {
            state.registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining
        }) {
            // The post-M phase check in coordinator installation may have
            // observed a newer Draining transition than our optimistic sample
            // above. Join its canonical unregister owner; a genuinely
            // mid-apply ordinary stop remains Queuing and keeps the typed
            // RuntimeStopInProgress result from the stop coordinator.
            return match self
                .unregister_session_inner_with_wait(session_id, wait)
                .await
            {
                Err(RuntimeDriverError::UnregisterInProgress { .. }) => {
                    Err(RuntimeDriverError::RuntimeStopInProgress {
                        runtime_id: LogicalRuntimeId::for_session(session_id),
                    })
                }
                result => result,
            };
        }
        stop_result?;
        // A failed machine-managed cleanup leaves the exact executor in its
        // teardown slot for an explicit retry. Re-check the exact epoch+slot
        // afterward in case a concurrent explicit unregister opened Draining
        // while cleanup was in flight; never touch a replacement attachment
        // that may have reused the SessionId.
        if let Some((observed_epoch, observed_teardown_slot)) = observed_teardown {
            return match self
                .join_unregister_if_observed_runtime_loop_became_draining_with_wait(
                    session_id,
                    &observed_epoch,
                    &observed_teardown_slot,
                    wait,
                )
                .await
            {
                Err(RuntimeDriverError::UnregisterInProgress { .. }) => {
                    Err(RuntimeDriverError::RuntimeStopInProgress {
                        runtime_id: LogicalRuntimeId::for_session(session_id),
                    })
                }
                result => result,
            };
        }
        Ok(())
    }

    /// Observe a runtime-loop handoff without turning a completed failed
    /// cleanup into an implicit retry. Generated Draining is the primary
    /// unregister authority; the typed handoff disposition is a fail-closed
    /// fallback for a durability failure before the loop exits.
    ///
    /// This is the watcher's kickoff only. It returns what is left to wait
    /// for, so the watcher waits after releasing the machine and the session
    /// driver it observed (see [`RuntimeLoopTeardownWait`]).
    ///
    /// An attachment that exited before it served (`UnservedAttachment`) is
    /// its exact startup or pending owner's to retire: the watcher joins an
    /// unregister or stop already begun, and never claims that attachment's
    /// cleanup itself.
    pub(crate) async fn observe_runtime_loop_teardown(
        &self,
        session_id: &SessionId,
        observed_teardown_slot: Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
        disposition: crate::runtime_loop::RuntimeLoopTeardownDisposition,
    ) -> Result<RuntimeLoopTeardownWait, RuntimeDriverError> {
        let (
            generated_draining,
            observed_epoch,
            preinstalled_stop_coordinator,
            reload_required,
            driver,
            completions,
        ) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(RuntimeLoopTeardownWait::Settled);
            };
            let current_slot_matches = entry
                .runtime_loop_teardown
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &observed_teardown_slot));
            if !current_slot_matches {
                return Ok(RuntimeLoopTeardownWait::Settled);
            }
            let generated_draining = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase
                == crate::meerkat_machine::dsl::RegistrationPhase::Draining;
            (
                generated_draining,
                entry.epoch_id.clone(),
                entry.runtime_stop_cleanup_coordinator.is_some(),
                entry.require_durability_ready().err(),
                Arc::clone(&entry.driver),
                Arc::clone(&entry.completions),
            )
        };
        if let Some(reload_required) = reload_required {
            // The registration must reload, so its exited loop is not torn
            // down here: the registration stays, detached, until a reload or
            // an explicit resume settles it, and nothing serves the inputs it
            // admitted before then. A caller still waiting on one of them is
            // answered now, typed, instead of waiting on a registration that
            // detached. The inputs stay durably admitted and run once the
            // session's runtime reloads.
            //
            // Checked before an unregister the loop's disposition asks for
            // (a run whose completed terminal was recorded before it failed):
            // that unregister would stage Draining over a registration whose
            // durable writes the gate refuses, and the reload would then join
            // the unregister instead of reloading.
            completions.lock().await.fail_all_waiters(
                crate::completion::CompletionWaitError::AuthorityUnavailable(format!(
                    "the runtime of session {session_id} stopped serving before this input completed and must reload ({reload_required}); the input stays durably admitted and runs once the runtime reloads, so do not resubmit it"
                )),
            );
            return Err(RuntimeDriverError::RecoveryRepairBlocked {
                evidence_digest: None,
                reason: reload_required.to_string(),
            });
        }
        if disposition.requires_unregister() {
            // A teardown slot is attachment-local while the runtime epoch is
            // registration-local.  A dead A can be repaired by B without
            // changing epochs, so an unlocked slot sample followed by an
            // epoch-only unregister would let A tear down B.  Acquire M first,
            // revalidate the exact slot under it, and retain M until Draining
            // is committed.  Once Draining is visible no replacement can enter
            // before the owned unregister saga takes over.
            let Some(observed_epoch) = self
                .begin_unregister_for_observed_runtime_loop_if_current(
                    session_id,
                    &observed_teardown_slot,
                )
                .await?
            else {
                return Ok(RuntimeLoopTeardownWait::Settled);
            };
            return self
                .join_or_start_unregister_teardown_for_watcher(
                    session_id,
                    &observed_epoch,
                    &observed_teardown_slot,
                    self.unregister_caller_wait_deadline(),
                )
                .await;
        }
        if generated_draining {
            return self
                .join_or_start_unregister_teardown_for_watcher(
                    session_id,
                    &observed_epoch,
                    &observed_teardown_slot,
                    self.unregister_caller_wait_deadline(),
                )
                .await;
        }
        if preinstalled_stop_coordinator {
            // An explicit stop already owns the typed result channel. Join it
            // rather than creating a second result owner; its result and the
            // Draining recheck after it are awaited without the machine.
            match self
                .start_or_join_runtime_stop_cleanup(
                    session_id,
                    RuntimeStopCleanupCaller::RuntimeLoopWatcher,
                    None,
                    Some(Arc::clone(&observed_teardown_slot)),
                )
                .await?
            {
                RuntimeStopCleanupJoin::Completed(result) => result?,
                RuntimeStopCleanupJoin::Joined(result_rx) => {
                    return Ok(RuntimeLoopTeardownWait::RuntimeStop {
                        observed_epoch,
                        result_rx,
                    });
                }
            }
        } else if disposition
            == crate::runtime_loop::RuntimeLoopTeardownDisposition::UnservedAttachment
        {
            // An attachment that never served is retired by its exact startup
            // or pending owner, whose unregister keeps every input the
            // registration recovered from the store, unless the registration
            // served live work (the inputs bound to a run it marked resumable
            // whose stop was asked end as stopped either way). A cleanup
            // claimed here first would run the stop before that unregister
            // began, and so end those inputs as stopped.
            return Ok(RuntimeLoopTeardownWait::Settled);
        } else {
            // A spontaneous loop exit can hand off a machine-managed executor
            // that still retains M from its stop hook. Installing a coordinator
            // first also takes M and therefore deadlocks before cleanup_once can
            // consume that exact fence. The teardown slot is already the
            // single mechanical executor owner: claim its idempotent cleanup
            // directly, publish the same acknowledgement, then re-check the
            // generated Draining verdict below. A racing explicit coordinator
            // can only join this slot and observes the same Cleaned result.
            let cleanup_result = observed_teardown_slot.cleanup_once(&driver).await;
            observed_teardown_slot.acknowledge_runtime_stop_result(cleanup_result.clone());
            cleanup_result?;
            if disposition
                == crate::runtime_loop::RuntimeLoopTeardownDisposition::PreserveRegistration
            {
                self.retire_exact_spontaneous_runtime_loop_shell_after_cleanup(
                    session_id,
                    &observed_epoch,
                    &observed_teardown_slot,
                )
                .await;
            }
        }
        self.join_unregister_if_observed_runtime_loop_became_draining(
            session_id,
            &observed_epoch,
            &observed_teardown_slot,
        )
        .await
    }

    /// Begin unregister only while `observed_teardown_slot` is still the exact
    /// current runtime-loop incarnation for this session.
    ///
    /// The mutation guard is deliberately retained across the slot check and
    /// the generated Draining commit.  Epoch identity alone is insufficient:
    /// repairing a dead attachment preserves the registration epoch.
    async fn begin_unregister_for_observed_runtime_loop_if_current(
        &self,
        session_id: &SessionId,
        observed_teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
    ) -> Result<Option<meerkat_core::RuntimeEpochId>, RuntimeDriverError> {
        let Some(mutation_guard) = self
            .lock_current_live_session_mutation_gate(session_id)
            .await
            .map_err(degraded_gate_wait_refusal)?
        else {
            return Ok(None);
        };
        let (observed_epoch, registration_phase) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                drop(mutation_guard);
                return Ok(None);
            };
            let exact_slot_is_current = entry
                .runtime_loop_teardown
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, observed_teardown_slot));
            if !exact_slot_is_current {
                drop(mutation_guard);
                return Ok(None);
            }
            let registration_phase = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase;
            (entry.epoch_id.clone(), registration_phase)
        };

        if registration_phase != dsl::RegistrationPhase::Draining {
            let staged = self
                .stage_begin_unregister_session_authority(session_id, UnregisterDisposition::STOP)
                .await
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
            self.commit_session_dsl_transition(
                session_id,
                staged,
                "BeginUnregisterSession(exact runtime-loop handoff)",
            )
            .await
            .map_err(RuntimeDriverError::Internal)?;
        }
        drop(mutation_guard);
        Ok(Some(observed_epoch))
    }

    /// A machine-managed executor can publish its loop handoff while generated
    /// registration is still Queuing, while a concurrent explicit unregister
    /// opens Draining against that same exact slot. Re-check after ordinary
    /// stop cleanup so the newer unregister owner cannot be stranded after the
    /// watcher made its first disposition sample.
    ///
    /// This is the watcher's recheck: the unregister it joins is returned as
    /// a wait, finished after the machine is released.
    pub(super) async fn join_unregister_if_observed_runtime_loop_became_draining(
        &self,
        session_id: &SessionId,
        observed_epoch: &meerkat_core::RuntimeEpochId,
        observed_teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
    ) -> Result<RuntimeLoopTeardownWait, RuntimeDriverError> {
        if !self
            .observed_runtime_loop_became_draining(
                session_id,
                observed_epoch,
                observed_teardown_slot,
            )
            .await
        {
            return Ok(RuntimeLoopTeardownWait::Settled);
        }
        self.join_or_start_unregister_teardown_for_watcher(
            session_id,
            observed_epoch,
            observed_teardown_slot,
            unregister_caller_wait_deadline(),
        )
        .await
    }

    async fn join_unregister_if_observed_runtime_loop_became_draining_with_wait(
        &self,
        session_id: &SessionId,
        observed_epoch: &meerkat_core::RuntimeEpochId,
        observed_teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
        wait: RuntimeStopCallerWait,
    ) -> Result<(), RuntimeDriverError> {
        if !self
            .observed_runtime_loop_became_draining(
                session_id,
                observed_epoch,
                observed_teardown_slot,
            )
            .await
        {
            return Ok(());
        }
        self.join_or_start_unregister_teardown_with_admission(
            session_id,
            Some(observed_epoch),
            UnregisterTeardownCaller::RuntimeLoopWatcher(observed_teardown_slot),
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            None,
            Self::unregister_wait_for_stop_caller(wait),
        )
        .await
        .and_then(UnregisterTeardownWaitOutcome::require_completed)
        .map(|_| ())
    }

    /// Whether `observed_teardown_slot` is still the exact current
    /// runtime-loop incarnation of `observed_epoch` and its registration
    /// became Draining.
    async fn observed_runtime_loop_became_draining(
        &self,
        session_id: &SessionId,
        observed_epoch: &meerkat_core::RuntimeEpochId,
        observed_teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
    ) -> bool {
        let sessions = self.sessions.read().await;
        sessions.get(session_id).is_some_and(|entry| {
            &entry.epoch_id == observed_epoch
                && entry
                    .runtime_loop_teardown
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, observed_teardown_slot))
                && entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .state()
                    .registration_phase
                    == crate::meerkat_machine::dsl::RegistrationPhase::Draining
        })
    }

    /// Join or start the exact unregister for the runtime-loop watcher, under
    /// the caller grace ending at `deadline`. The result is handed back
    /// rather than awaited here, so the watcher waits for it only after
    /// releasing the machine.
    async fn join_or_start_unregister_teardown_for_watcher(
        &self,
        session_id: &SessionId,
        observed_epoch: &meerkat_core::RuntimeEpochId,
        observed_teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<RuntimeLoopTeardownWait, RuntimeDriverError> {
        match self
            .join_or_start_unregister_teardown_with_admission(
                session_id,
                Some(observed_epoch),
                UnregisterTeardownCaller::RuntimeLoopWatcher(observed_teardown_slot),
                UnregisterTeardownAdmission::AnyCurrentRegistration,
                None,
                UnregisterTeardownWait::ReturnCallerGrace(deadline),
            )
            .await?
        {
            UnregisterTeardownWaitOutcome::Completed(_) => Ok(RuntimeLoopTeardownWait::Settled),
            UnregisterTeardownWaitOutcome::Joined(result, deadline) => {
                Ok(RuntimeLoopTeardownWait::Unregister { result, deadline })
            }
            UnregisterTeardownWaitOutcome::Pending(_) => Err(RuntimeDriverError::Internal(
                "unregister observer escaped the runtime-loop watcher's wait".to_string(),
            )),
            UnregisterTeardownWaitOutcome::UseChanged => Err(RuntimeDriverError::Internal(
                "the runtime-loop watcher's ungated unregister answered a use change".to_string(),
            )),
            UnregisterTeardownWaitOutcome::NotStoppedResidue => Err(RuntimeDriverError::Internal(
                "the runtime-loop watcher's unregister answered a stopped-residue refusal"
                    .to_string(),
            )),
        }
    }

    fn unregister_wait_for_stop_caller(wait: RuntimeStopCallerWait) -> UnregisterTeardownWait {
        match wait {
            RuntimeStopCallerWait::CallerGrace => {
                UnregisterTeardownWait::CallerGrace(unregister_caller_wait_deadline())
            }
            RuntimeStopCallerWait::UntilTerminal => UnregisterTeardownWait::UntilTerminal,
        }
    }

    async fn join_or_start_runtime_stop_cleanup(
        &self,
        session_id: &SessionId,
        caller: RuntimeStopCleanupCaller,
        initial_reason: Option<String>,
        expected_teardown_slot: Option<Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>>,
    ) -> Result<(), RuntimeDriverError> {
        let mut result_rx = match self
            .start_or_join_runtime_stop_cleanup(
                session_id,
                caller,
                initial_reason,
                expected_teardown_slot,
            )
            .await?
        {
            RuntimeStopCleanupJoin::Completed(result) => return result,
            RuntimeStopCleanupJoin::Joined(result_rx) => result_rx,
        };
        let wait_for_owned_result =
            wait_for_runtime_stop_cleanup_result(&mut result_rx, session_id);
        if caller == RuntimeStopCleanupCaller::ExplicitStop {
            return match crate::tokio::time::timeout(
                RUNTIME_STOP_CALLER_WAIT_GRACE,
                wait_for_owned_result,
            )
            .await
            {
                Ok(result) => result,
                Err(_elapsed) => Err(RuntimeDriverError::RuntimeStopInProgress {
                    runtime_id: LogicalRuntimeId::for_session(session_id),
                }),
            };
        }
        wait_for_owned_result.await
    }

    /// Install or join the one owned ordinary-stop coordinator for this
    /// epoch, returning its result channel unless the outcome is already
    /// known. Waiting is the caller's choice.
    async fn start_or_join_runtime_stop_cleanup(
        &self,
        session_id: &SessionId,
        caller: RuntimeStopCleanupCaller,
        initial_reason: Option<String>,
        expected_teardown_slot: Option<Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>>,
    ) -> Result<RuntimeStopCleanupJoin, RuntimeDriverError> {
        enum CoordinatorDecision {
            Join(crate::tokio::sync::watch::Receiver<Option<RuntimeStopCleanupResult>>),
            Start {
                epoch_id: meerkat_core::RuntimeEpochId,
                coordinator_id: uuid::Uuid,
                result_tx: crate::tokio::sync::watch::Sender<Option<RuntimeStopCleanupResult>>,
                result_rx: crate::tokio::sync::watch::Receiver<Option<RuntimeStopCleanupResult>>,
                teardown_slot: Option<Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>>,
                work: RuntimeStopCleanupWork,
            },
            Completed(RuntimeStopCleanupResult),
            GeneratedDraining,
        }

        // Coordinator installation shares the session mutation gate with
        // queue admission and stopped-session revival. This is the stop
        // linearization point: once the coordinator is visible, no ordinary
        // queued batch or revival can claim the old epoch first.
        let coordinator_gate = match self.session_mutation_gate(session_id).await {
            Some(gate) => Some(
                self.lock_live_session_mutation_gate(session_id, &gate)
                    .await
                    .map_err(degraded_gate_wait_refusal)?,
            ),
            None if caller == RuntimeStopCleanupCaller::RuntimeLoopWatcher => {
                return Ok(RuntimeStopCleanupJoin::Completed(Ok(())));
            }
            None => {
                return Err(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                });
            }
        };
        let decision = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(session_id) else {
                return if caller == RuntimeStopCleanupCaller::RuntimeLoopWatcher {
                    Ok(RuntimeStopCleanupJoin::Completed(Ok(())))
                } else {
                    Err(RuntimeDriverError::NotReady {
                        state: RuntimeState::Destroyed,
                    })
                };
            };
            // A predecessor settlement's internal registration has no
            // executor to stop and leaves only through the settlement's
            // exact removal: no stop cleanup starts on it or joins it.
            if entry.is_predecessor_settlement() {
                return Err(RuntimeDriverError::UnregisterInProgress {
                    runtime_id: entry.runtime_id.clone(),
                });
            }
            if entry.reload_required_discard_coordinator.is_some() {
                return Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "durability-reload disposal is already in progress for session {session_id}"
                    ),
                });
            }
            if let Some(expected) = expected_teardown_slot.as_ref() {
                let current_matches = entry
                    .runtime_loop_teardown
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, expected));
                if !current_matches {
                    return Ok(RuntimeStopCleanupJoin::Completed(Ok(())));
                }
            }
            let generated_draining = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase
                == crate::meerkat_machine::dsl::RegistrationPhase::Draining;
            if matches!(
                caller,
                RuntimeStopCleanupCaller::ExplicitStop
                    | RuntimeStopCleanupCaller::ExplicitStopUntilTerminal
            ) && generated_draining
            {
                // The optimistic sample in request_runtime_stop can become
                // stale while this caller waits for M behind a terminal loop
                // handoff. Draining is the newer generated authority: never
                // install or dispatch an ordinary StopRuntimeExecutor request
                // against it. Drop M below and join the canonical unregister
                // owner instead.
                CoordinatorDecision::GeneratedDraining
            } else {
                match entry.runtime_stop_cleanup_coordinator.as_ref() {
                    Some(coordinator) if coordinator.epoch_id != entry.epoch_id => {
                        return Err(RuntimeDriverError::Internal(format!(
                            "stale runtime-stop cleanup coordinator epoch for session {session_id}"
                        )));
                    }
                    Some(coordinator) => {
                        let coordinator_slot_is_current = match (
                            coordinator.teardown_slot.as_ref(),
                            entry.runtime_loop_teardown.as_ref(),
                        ) {
                            (Some(coordinator_slot), Some(current_slot)) => {
                                Arc::ptr_eq(coordinator_slot, current_slot)
                            }
                            (None, None) => true,
                            _ => false,
                        };
                        if !coordinator_slot_is_current {
                            return Err(RuntimeDriverError::Internal(format!(
                                "stale runtime-stop cleanup coordinator handoff for session {session_id}"
                            )));
                        }
                        if active_runtime_stop_coordinator()
                            .is_some_and(|active| active == coordinator.coordinator_id)
                        {
                            return Err(RuntimeDriverError::Internal(format!(
                                "runtime-stop cleanup for session {session_id} attempted to join its own coordinator task"
                            )));
                        }
                        let completed = coordinator.result_rx.borrow().clone();
                        match completed {
                            None => CoordinatorDecision::Join(coordinator.result_rx.clone()),
                            Some(result)
                                if result.is_err()
                                    && caller != RuntimeStopCleanupCaller::RuntimeLoopWatcher =>
                            {
                                let epoch_id = entry.epoch_id.clone();
                                let coordinator_id = uuid::Uuid::new_v4();
                                let (result_tx, result_rx) =
                                    crate::tokio::sync::watch::channel(None);
                                entry.runtime_stop_cleanup_coordinator =
                                    Some(RuntimeStopCleanupCoordinator {
                                        epoch_id: epoch_id.clone(),
                                        coordinator_id,
                                        teardown_slot: entry.runtime_loop_teardown.clone(),
                                        result_rx: result_rx.clone(),
                                    });
                                CoordinatorDecision::Start {
                                    epoch_id,
                                    coordinator_id,
                                    result_tx,
                                    result_rx,
                                    teardown_slot: entry.runtime_loop_teardown.clone(),
                                    work: RuntimeStopCleanupWork::CleanupOnly,
                                }
                            }
                            Some(result) => CoordinatorDecision::Completed(result),
                        }
                    }
                    None => {
                        let epoch_id = entry.epoch_id.clone();
                        let coordinator_id = uuid::Uuid::new_v4();
                        let (result_tx, result_rx) = crate::tokio::sync::watch::channel(None);
                        entry.runtime_stop_cleanup_coordinator =
                            Some(RuntimeStopCleanupCoordinator {
                                epoch_id: epoch_id.clone(),
                                coordinator_id,
                                teardown_slot: entry.runtime_loop_teardown.clone(),
                                result_rx: result_rx.clone(),
                            });
                        CoordinatorDecision::Start {
                            epoch_id,
                            coordinator_id,
                            result_tx,
                            result_rx,
                            teardown_slot: entry.runtime_loop_teardown.clone(),
                            work: match initial_reason {
                                Some(reason) => RuntimeStopCleanupWork::Request { reason },
                                None => RuntimeStopCleanupWork::CleanupOnly,
                            },
                        }
                    }
                }
            }
        };
        drop(coordinator_gate);

        let result_rx = match decision {
            CoordinatorDecision::GeneratedDraining => {
                return Err(RuntimeDriverError::RuntimeStopInProgress {
                    runtime_id: LogicalRuntimeId::for_session(session_id),
                });
            }
            CoordinatorDecision::Join(result_rx) => result_rx,
            CoordinatorDecision::Completed(result) => {
                return Ok(RuntimeStopCleanupJoin::Completed(result));
            }
            CoordinatorDecision::Start {
                epoch_id,
                coordinator_id,
                result_tx,
                result_rx,
                teardown_slot,
                work,
            } => {
                let worker_machine = self.clone();
                let worker_session_id = session_id.clone();
                let worker_epoch_id = epoch_id;
                let worker = crate::tokio::spawn(runtime_stop_coordinator_poll_scope(
                    coordinator_id,
                    async move {
                        let result = worker_machine
                            .run_owned_runtime_stop_cleanup(
                                &worker_session_id,
                                &worker_epoch_id,
                                teardown_slot,
                                work,
                            )
                            .await;
                        // The stop swept the runtime's inputs: that is the
                        // end of the session for the peer records the
                        // machine held marked, and no completion bridge is
                        // left for such an input. What the stop made owed
                        // is sent by its own cleanup, before any caller is
                        // answered, so a caller that left at its grace
                        // loses nothing. The pass runs whatever the cleanup
                        // answered: a cleanup that failed after its sweep's
                        // commit landed has ended those inputs in the
                        // store, and the claim of each answer is judged by
                        // the session's durability health, which refuses
                        // it where the commit did not land.
                        worker_machine
                            .send_owed_peer_end_answers_of_stopped_registration(
                                &worker_session_id,
                                &worker_epoch_id,
                            )
                            .await;
                        result
                    },
                ));
                crate::tokio::spawn(async move {
                    let result = match worker.await {
                        Ok(result) => result,
                        Err(join_error) => Err(RuntimeDriverError::Internal(format!(
                            "owned runtime-stop cleanup coordinator failed: {join_error}"
                        ))),
                    };
                    let _ = result_tx.send(Some(result));
                });
                result_rx
            }
        };
        Ok(RuntimeStopCleanupJoin::Joined(result_rx))
    }

    #[cfg(test)]
    pub(crate) async fn join_explicit_runtime_stop_after_phase_sample_for_test(
        &self,
        session_id: &SessionId,
        reason: String,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_runtime_stop_cleanup(
            session_id,
            RuntimeStopCleanupCaller::ExplicitStop,
            Some(reason),
            None,
        )
        .await
    }

    /// Retire only the runtime-loop attachment whose executor handoff was
    /// successfully cleaned by this stop operation.
    ///
    /// `RuntimeLoopTeardownSlot::publish` is the loop body's final action, but
    /// the task's channel receivers are dropped only when that task returns. A
    /// cleanup worker can therefore win scheduling after the handoff and before
    /// sender-side channel closure. Revalidate the entry epoch and exact handoff
    /// slot under the session mutation gate instead of inferring attachment
    /// identity from channel liveness. A replacement necessarily installs a
    /// different teardown slot and is left untouched.
    async fn retire_exact_runtime_loop_attachment_after_stop_cleanup(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
    ) {
        let Some(mutation_gate) = self.session_mutation_gate(session_id).await else {
            return;
        };
        // A session that degrades while another holder keeps the gate keeps
        // its shell for the reload-required discard.
        let Ok(_mutation_guard) = self
            .lock_live_session_mutation_gate(session_id, &mutation_gate)
            .await
        else {
            return;
        };
        let retired_attachment = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(session_id) else {
                return;
            };
            let exact_slot_is_current = entry
                .runtime_loop_teardown
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, teardown_slot));
            if entry.epoch_id != *epoch_id
                || !entry.mutation_gate.same_gate(&mutation_gate)
                || !exact_slot_is_current
            {
                return;
            }
            entry.take_runtime_loop_attachment()
        };
        // The loop has already published its executor as its final action. Drop
        // the remaining channel/join shell outside the session map lock; this
        // cannot cancel the task and cannot target a successor attachment.
        drop(retired_attachment);
    }

    /// Retire the dead attachment and teardown shell after a spontaneous loop
    /// exit has completed its exact surface cleanup without an ordinary-stop
    /// coordinator.
    ///
    /// The preserved terminal registration remains the durable recovery
    /// anchor. Clearing only this exact mechanical shell lets a later caller
    /// compare-and-remove that registration before rebuilding. If unregister
    /// has already committed `Draining`, or an explicit stop coordinator won
    /// the race, that owner retains the shell instead.
    async fn retire_exact_spontaneous_runtime_loop_shell_after_cleanup(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        teardown_slot: &Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>,
    ) {
        let Some(mutation_gate) = self.session_mutation_gate(session_id).await else {
            return;
        };
        // A session that degrades while another holder keeps the gate keeps
        // its shell for the reload-required discard.
        let Ok(_mutation_guard) = self
            .lock_live_session_mutation_gate(session_id, &mutation_gate)
            .await
        else {
            return;
        };
        let retired_shell = {
            let mut sessions = self.sessions.write().await;
            let Some(entry) = sessions.get_mut(session_id) else {
                return;
            };
            let exact_slot_is_current = entry
                .runtime_loop_teardown
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, teardown_slot));
            let registration_phase = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase;
            if entry.epoch_id != *epoch_id
                || !entry.mutation_gate.same_gate(&mutation_gate)
                || !exact_slot_is_current
                || registration_phase != crate::meerkat_machine::dsl::RegistrationPhase::Queuing
                || entry.runtime_stop_cleanup_coordinator.is_some()
                || !entry.post_stop_cleanup_complete
            {
                return;
            }
            // The registration is now only the durable recovery anchor: its
            // agent is gone, and recovery binds a successor registration anew.
            entry.agent_binding.retire();
            (
                entry.take_runtime_loop_attachment(),
                entry.runtime_loop_teardown.take(),
            )
        };
        // `cleanup_once` has already consumed the executor and completed the
        // exact surface callback. Drop only the closed channel/join shell and
        // its cleaned handoff outside the session map lock.
        drop(retired_shell);
    }

    async fn run_owned_runtime_stop_cleanup(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        teardown_slot: Option<Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>>,
        work: RuntimeStopCleanupWork,
    ) -> Result<(), RuntimeDriverError> {
        let stop_completion = match work {
            RuntimeStopCleanupWork::Request { reason } => {
                match self
                    .dispatch_owned_runtime_stop_request(session_id, epoch_id, reason)
                    .await?
                {
                    RuntimeStopRequestDispatch::Dispatched(stop_completion) => stop_completion,
                    RuntimeStopRequestDispatch::AlreadyTerminal => None,
                }
            }
            RuntimeStopCleanupWork::CleanupOnly => None,
        };

        let (driver, completions, publication_handle) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .filter(|entry| &entry.epoch_id == epoch_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            (
                Arc::clone(&entry.driver),
                Arc::clone(&entry.completions),
                entry.publication_handle(),
            )
        };

        let cleanup_result = match teardown_slot.as_ref() {
            Some(teardown_slot) => {
                teardown_slot.wait_until_published().await;
                teardown_slot.cleanup_once(&driver).await
            }
            // The detached stop transaction tells the inputs it terminalized
            // once it released the driver.
            None => crate::control_plane::terminalize_async_stop_announcing(
                &driver,
                Some(&completions),
                publication_handle,
                None,
                self.runless_terminal_announcement(),
            )
            .await
            .map(|_guard| ()),
        };
        let cleanup_result = match (cleanup_result, teardown_slot.as_ref()) {
            (Ok(()), Some(teardown_slot)) => {
                self.retire_exact_runtime_loop_attachment_after_stop_cleanup(
                    session_id,
                    epoch_id,
                    teardown_slot,
                )
                .await;
                Ok(())
            }
            (result, _) => result,
        };
        if let Some(teardown_slot) = teardown_slot.as_ref() {
            teardown_slot.acknowledge_runtime_stop_result(cleanup_result.clone());
        }

        let Some(stop_completion) = stop_completion else {
            return cleanup_result;
        };
        let acknowledged_result = stop_completion.await.map_err(|_| {
            RuntimeDriverError::Internal(
                "runtime loop exited without acknowledging required stop cleanup".into(),
            )
        })?;
        match (cleanup_result, acknowledged_result) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), _) => Err(error),
            (Ok(()), Err(error)) => Err(error),
        }
    }

    /// [`Self::dispatch_owned_runtime_stop_request`] for gate-wait tests,
    /// which see only whether it answered.
    #[cfg(test)]
    pub(super) async fn dispatch_owned_runtime_stop_request_for_test(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        reason: String,
    ) -> Result<(), RuntimeDriverError> {
        self.dispatch_owned_runtime_stop_request(session_id, epoch_id, reason)
            .await
            .map(|_| ())
    }

    async fn dispatch_owned_runtime_stop_request(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        reason: String,
    ) -> Result<RuntimeStopRequestDispatch, RuntimeDriverError> {
        let Some(gate) = self.session_mutation_gate(session_id).await else {
            return Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            });
        };
        let gate_guard = self
            .lock_live_session_mutation_gate(session_id, &gate)
            .await
            .map_err(degraded_gate_wait_refusal)?;
        let staged = match self
            .stage_session_dsl_transition_typed(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::StopRuntimeExecutor { reason },
                "StopRuntimeExecutor",
            )
            .await
        {
            Ok(staged) => staged,
            // The generated authority decided: it has no StopRuntimeExecutor
            // edge out of the Stopped terminal and refuses on that phase.
            // Classify exactly that typed refusal as the already-reached
            // terminal; every other refusal stays a failure.
            Err(super::dsl_effects::SessionDslStageError::Refused {
                error:
                    crate::meerkat_machine::dsl::MeerkatMachineTransitionError::GuardRejected {
                        phase: crate::meerkat_machine::dsl::MeerkatPhase::Stopped,
                        trigger:
                            crate::meerkat_machine::dsl::MeerkatMachineTransitionTrigger::Input(
                                crate::meerkat_machine::dsl::MeerkatMachineInputVariant::StopRuntimeExecutor,
                            ),
                    },
                ..
            }) => return Ok(RuntimeStopRequestDispatch::AlreadyTerminal),
            Err(error) => {
                return Err(self
                    .classify_session_dsl_rejection(session_id, error.into_reason())
                    .await);
            }
        };
        let projected_effect =
            crate::effect::runtime_effect_projection_from_dsl_effects(&staged.effects)
                .map_err(RuntimeDriverError::Internal)?;
        let effect_tx = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .filter(|entry| &entry.epoch_id == epoch_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            if !entry.mutation_gate.same_gate(&gate) {
                return Err(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                });
            }
            entry.effect_sender()
        };
        let (stop_completion_tx, stop_completion_rx) = crate::tokio::sync::oneshot::channel();
        let effect = projected_effect
            .into_effect()
            .with_stop_completion(stop_completion_tx)?;
        drop(gate_guard);
        let Some(effect_tx) = effect_tx else {
            return Ok(RuntimeStopRequestDispatch::Dispatched(None));
        };
        if effect_tx.send(effect).await.is_err() {
            return Ok(RuntimeStopRequestDispatch::Dispatched(None));
        }
        Ok(RuntimeStopRequestDispatch::Dispatched(Some(
            stop_completion_rx,
        )))
    }

    async fn join_or_start_unregister_teardown(
        &self,
        session_id: &SessionId,
        expected_epoch: Option<&meerkat_core::RuntimeEpochId>,
        caller: UnregisterTeardownCaller<'_>,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_unregister_teardown_with_admission(
            session_id,
            expected_epoch,
            caller,
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            None,
            UnregisterTeardownWait::CallerGrace(self.unregister_caller_wait_deadline()),
        )
        .await
        .and_then(UnregisterTeardownWaitOutcome::require_completed)
        .map(|_| ())
    }

    /// Whether `entry` is the completed residue of a stopped machine-managed
    /// attachment: Stopped and unattached (see
    /// [`Self::require_terminal_unattached_registration`]), with that
    /// attachment's post-stop callback recorded and completed, and
    /// durability-ready. A registration that was never attached, a Retired
    /// one, or one that needs a durability reload, is not.
    pub(super) fn is_stopped_attachment_residue(
        session_id: &SessionId,
        entry: &RuntimeSessionEntry,
    ) -> bool {
        // An ordinary stop keeps the registration Queuing; Draining belongs
        // to an unregister that owns it. A retired runtime is not served
        // again, so only a Stopped one is residue to take over.
        let (registration_queuing, stopped) = {
            let authority = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                authority.state().registration_phase
                    == crate::meerkat_machine::dsl::RegistrationPhase::Queuing,
                super::dsl_authority::runtime_phase_from_authority(&authority)
                    == RuntimeState::Stopped,
            )
        };
        registration_queuing
            && stopped
            && entry.post_stop_cleanup_attachment_id.is_some()
            && entry.post_stop_cleanup_complete
            && entry.pending_unregister_finalization.is_none()
            && entry.pending_user_interrupt_dispatch.is_none()
            && entry.require_durability_ready().is_ok()
            && Self::require_terminal_unattached_registration(session_id, entry).is_ok()
    }

    fn require_terminal_unattached_registration(
        session_id: &SessionId,
        entry: &RuntimeSessionEntry,
    ) -> Result<(), RuntimeDriverError> {
        // Generated lifecycle authority is the terminality owner. The coarse
        // control projection can legitimately remain Idle while recovery's
        // terminal-precedence arbitration publishes generated Stopped (the
        // exact ops-only cold-resume shape this cleanup serves).
        let runtime_state = {
            let authority = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            super::dsl_authority::runtime_phase_from_authority(&authority)
        };
        if !matches!(runtime_state, RuntimeState::Stopped | RuntimeState::Retired) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "exact registration cleanup for session {session_id} requires Stopped or Retired runtime authority, found {runtime_state:?}"
                ),
            });
        }
        let materialization_vacant = {
            let claim = entry
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            claim.current.is_none()
                && claim.phase == crate::RuntimeActorMaterializationClaimPhase::Vacant
                && !claim.rollback_registration_available
        };
        // An ordinary Stop retains its closed channel slot, cleaned teardown
        // handoff, and completed coordinator as one idempotent result cache.
        // That exact residue is terminal shell truth, not a serving executor:
        // canonical unregister consumes it idempotently. Require the entry and
        // coordinator to name the same teardown slot and successful epoch so a
        // pending, failed, or torn stop still rejects exact disposal.
        let runtime_stop_cleanup_quiescent = match &entry.runtime_stop_cleanup_coordinator {
            None => {
                matches!(entry.attachment_slot, RuntimeLoopAttachmentSlot::Empty)
                    && entry.runtime_loop_teardown.is_none()
            }
            Some(coordinator) => {
                let teardown_matches = match (
                    coordinator.teardown_slot.as_ref(),
                    entry.runtime_loop_teardown.as_ref(),
                ) {
                    (None, None) => true,
                    (Some(coordinator_slot), Some(entry_slot)) => {
                        Arc::ptr_eq(coordinator_slot, entry_slot)
                    }
                    _ => false,
                };
                coordinator.epoch_id == entry.epoch_id
                    && teardown_matches
                    && coordinator
                        .result_rx
                        .borrow()
                        .as_ref()
                        .is_some_and(Result::is_ok)
            }
        };
        // A machine-managed stop intentionally retains cloneable cleanup and
        // terminal-publication handles after the loop detaches. Once the exact
        // post-stop callback completed, those handles are inputs to canonical
        // unregister, not owners that can revive or replace an attachment.
        // A half-installed pair or an unfinished callback still fails closed.
        let post_stop_cleanup_quiescent = match (
            entry.post_stop_cleanup_handle.as_ref(),
            entry.post_stop_cleanup_attachment_id,
        ) {
            (None, None) => true,
            (Some(_), Some(_)) => entry.post_stop_cleanup_complete,
            _ => false,
        };
        let attachment_local_authority_absent = runtime_stop_cleanup_quiescent
            && post_stop_cleanup_quiescent
            && entry.provisional_interrupt_handle.is_none()
            && entry.provisional_materialization_claim_id.is_none()
            && materialization_vacant;
        if !attachment_local_authority_absent {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "exact terminal registration cleanup for session {session_id} requires an unattached registration with no active attachment or materialization authority"
                ),
            });
        }
        Ok(())
    }

    async fn join_or_start_unregister_teardown_with_admission(
        &self,
        session_id: &SessionId,
        expected_epoch: Option<&meerkat_core::RuntimeEpochId>,
        caller: UnregisterTeardownCaller<'_>,
        admission: UnregisterTeardownAdmission,
        expected_registration: Option<&RuntimeSessionRegistrationWitness>,
        wait: UnregisterTeardownWait,
    ) -> Result<UnregisterTeardownWaitOutcome, RuntimeDriverError> {
        self.join_or_start_unregister_teardown_with_queued_inputs(
            session_id,
            expected_epoch,
            caller,
            admission,
            expected_registration,
            wait,
            UnregisterDisposition::STOP,
        )
        .await
    }

    /// [`Self::join_or_start_unregister_teardown_with_admission`] with the
    /// disposition a coordinator this call starts carries into
    /// `BeginUnregisterSession`. A join keeps the disposition its unregister
    /// began with.
    #[allow(
        clippy::too_many_arguments,
        reason = "the unregister admission tuple plus the queued-input disposition"
    )]
    async fn join_or_start_unregister_teardown_with_queued_inputs(
        &self,
        session_id: &SessionId,
        expected_epoch: Option<&meerkat_core::RuntimeEpochId>,
        caller: UnregisterTeardownCaller<'_>,
        admission: UnregisterTeardownAdmission,
        expected_registration: Option<&RuntimeSessionRegistrationWitness>,
        wait: UnregisterTeardownWait,
        queued_inputs: UnregisterDisposition,
    ) -> Result<UnregisterTeardownWaitOutcome, RuntimeDriverError> {
        enum CoordinatorDecision {
            Join {
                coordinator_id: uuid::Uuid,
                result_rx: crate::tokio::sync::watch::Receiver<Option<UnregisterTeardownResult>>,
                /// The joined unregister's recorded disposition, once published.
                recorded: UnregisterRecordedDisposition,
            },
            Start {
                epoch_id: meerkat_core::RuntimeEpochId,
                coordinator_id: uuid::Uuid,
                result_tx: crate::tokio::sync::watch::Sender<Option<UnregisterTeardownResult>>,
                result_rx: crate::tokio::sync::watch::Receiver<Option<UnregisterTeardownResult>>,
                teardown_slot: Option<Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>>,
                /// The started unregister's recorded disposition, once published.
                recorded: UnregisterRecordedDisposition,
            },
            AlreadyAbsent,
            EpochChanged,
            RegistrationChanged,
            UseChanged,
            NotStoppedResidue,
            Completed(Result<(), RuntimeDriverError>),
            Retry,
        }

        // Joiners may observe an already-installed coordinator without taking
        // its registration transaction gate. Every other decision is made
        // while holding the stable gate, so an absent observation cannot race
        // a cold registrar that has selected an epoch but not published its
        // entry yet. The worker releases this first section after validating
        // its pending-finalization branch, then reacquires a second section
        // after surface cleanup through exact durable removal.
        let (decision, mut registration_transaction_guard, exact_mutation_guard) = loop {
            let installed_coordinator = {
                let sessions = self.sessions.read().await;
                admission.joins_without_transaction()
                    && sessions.get(session_id).is_some_and(|entry| {
                        caller.still_current(entry)
                            && !expected_epoch.is_some_and(|expected| expected != &entry.epoch_id)
                            && expected_registration
                                .is_none_or(|witness| witness.matches_entry(entry))
                            && entry.unregister_coordinator.is_some()
                    })
            };
            let registration_transaction_guard = if installed_coordinator {
                None
            } else {
                Some(self.lock_session_registration_transaction(session_id).await)
            };
            // An optimistic join is read-only and rechecks the exact witness
            // plus coordinator under the session-map write lock below. Every
            // path that may install a coordinator holds T first, then the
            // witness's exact M, before taking that map lock.
            let exact_mutation_guard = if registration_transaction_guard.is_some() {
                // Under the transaction a stale witness cannot become current.
                // Do not wait on a retained obsolete gate or read its old
                // durability failure before checking which gate is live.
                if let Some(witness) = expected_registration {
                    let sessions = self.sessions.read().await;
                    if !sessions
                        .get(session_id)
                        .is_some_and(|entry| witness.matches_entry(entry))
                    {
                        return Ok(UnregisterTeardownWaitOutcome::Completed(false));
                    }
                }
                match expected_registration
                    .and_then(RuntimeSessionRegistrationWitness::registration_gate)
                {
                    Some(gate) => Some(
                        self.lock_live_session_mutation_gate(session_id, &gate)
                            .await
                            .map_err(degraded_gate_wait_refusal)?,
                    ),
                    None => None,
                }
            } else {
                None
            };
            let decision = {
                let mut sessions = self.sessions.write().await;
                match sessions.get_mut(session_id) {
                    None => CoordinatorDecision::AlreadyAbsent,
                    Some(entry)
                        if expected_epoch.is_some_and(|expected| expected != &entry.epoch_id) =>
                    {
                        CoordinatorDecision::EpochChanged
                    }
                    Some(entry)
                        if !caller.still_current(entry)
                            || expected_registration
                                .is_some_and(|witness| !witness.matches_entry(entry)) =>
                    {
                        CoordinatorDecision::RegistrationChanged
                    }
                    // Under the session map lock, where every adoption
                    // stamps the registration's use: an adoption before this
                    // point is seen here, before a coordinator is started or
                    // joined.
                    Some(entry)
                        if matches!(
                            admission,
                            UnregisterTeardownAdmission::UnchangedRegistrationUse(expected)
                                if entry.registration_use() != expected
                        ) =>
                    {
                        CoordinatorDecision::UseChanged
                    }
                    // Decided under T, the witness's exact M and the session
                    // map lock, before any coordinator is joined or started:
                    // only the completed residue of a stopped attachment is
                    // taken over, and an unregister another owner already
                    // runs is that owner's, never joined here.
                    Some(entry)
                        if admission == UnregisterTeardownAdmission::StoppedAttachmentResidue
                            && (entry.unregister_coordinator.is_some()
                                || !Self::is_stopped_attachment_residue(session_id, entry)) =>
                    {
                        CoordinatorDecision::NotStoppedResidue
                    }
                    // A predecessor settlement's internal registration leaves
                    // only through the settlement's exact removal: no
                    // unregister starts on it or joins it.
                    Some(entry) if entry.is_predecessor_settlement() => {
                        return Err(RuntimeDriverError::UnregisterInProgress {
                            runtime_id: entry.runtime_id.clone(),
                        });
                    }
                    Some(entry) => {
                        if entry.reload_required_discard_coordinator.is_some() {
                            return Err(RuntimeDriverError::RecoveryRepairBlocked {
                                evidence_digest: None,
                                reason: format!(
                                    "durability-reload disposal is already in progress for session {session_id}"
                                ),
                            });
                        }
                        if let Some(active) = active_runtime_stop_coordinator()
                            && entry
                                .runtime_stop_cleanup_coordinator
                                .as_ref()
                                .is_some_and(|coordinator| coordinator.coordinator_id == active)
                        {
                            return Err(RuntimeDriverError::Internal(format!(
                                "unregister teardown for session {session_id} attempted to join its own coordinator task (runtime-stop cleanup)"
                            )));
                        }
                        if matches!(caller, UnregisterTeardownCaller::RuntimeLoopWatcher(_))
                            && let Some(result) = entry
                                .runtime_loop_teardown
                                .as_ref()
                                .and_then(|slot| slot.last_unregister_result())
                        {
                            CoordinatorDecision::Completed(result)
                        } else if let Some(coordinator) = entry.unregister_coordinator.as_ref() {
                            if coordinator.epoch_id == entry.epoch_id {
                                if active_unregister_coordinator()
                                    .is_some_and(|active| active == coordinator.coordinator_id)
                                {
                                    return Err(RuntimeDriverError::Internal(format!(
                                        "unregister teardown for session {session_id} attempted to join its own coordinator task"
                                    )));
                                }
                                CoordinatorDecision::Join {
                                    coordinator_id: coordinator.coordinator_id,
                                    result_rx: coordinator.result_rx.clone(),
                                    recorded: Arc::clone(&coordinator.recorded),
                                }
                            } else {
                                return Err(RuntimeDriverError::Internal(format!(
                                    "stale unregister coordinator epoch for session {session_id}"
                                )));
                            }
                        } else if registration_transaction_guard.is_none() {
                            // The optimistic read saw a coordinator, but it
                            // completed or the entry was replaced before this
                            // authoritative read. Without the stable registration
                            // transaction guard this pass is observation-only: it
                            // must not install a successor coordinator on the
                            // changed entry.
                            CoordinatorDecision::Retry
                        } else {
                            if admission
                                == UnregisterTeardownAdmission::ExactTerminalUnattachedRegistration
                            {
                                Self::require_terminal_unattached_registration(session_id, entry)?;
                            }
                            if !matches!(caller, UnregisterTeardownCaller::RuntimeLoopWatcher(_))
                                && let Some(teardown_slot) = entry.runtime_loop_teardown.as_ref()
                            {
                                // A deliberate caller-owned retry supersedes the
                                // prior terminal error. Clear it while holding the
                                // session map lock so the loop watcher either joins
                                // this coordinator or observes its new result.
                                teardown_slot.clear_last_unregister_result();
                            }
                            let epoch_id = entry.epoch_id.clone();
                            let coordinator_id = uuid::Uuid::new_v4();
                            let (result_tx, result_rx) = crate::tokio::sync::watch::channel(None);
                            let recorded = UnregisterRecordedDisposition::default();
                            entry.unregister_coordinator = Some(UnregisterTeardownCoordinator {
                                epoch_id: epoch_id.clone(),
                                coordinator_id,
                                result_rx: result_rx.clone(),
                                queued_inputs,
                                recorded: Arc::clone(&recorded),
                            });
                            CoordinatorDecision::Start {
                                epoch_id,
                                coordinator_id,
                                result_tx,
                                result_rx,
                                teardown_slot: entry.runtime_loop_teardown.clone(),
                                recorded,
                            }
                        }
                    }
                }
            };
            if registration_transaction_guard.is_none()
                && !matches!(
                    &decision,
                    CoordinatorDecision::Join { .. }
                        | CoordinatorDecision::Completed(_)
                        | CoordinatorDecision::UseChanged
                )
            {
                // The coordinator seen by the optimistic join check completed
                // or changed before the authoritative decision. Retry and take
                // the gate before observing absence or installing a successor.
                continue;
            }
            break (
                decision,
                registration_transaction_guard,
                exact_mutation_guard,
            );
        };

        // Exact admission retains T + the witness's exact M through pointer
        // comparison, quiescence validation, and coordinator installation.
        // The owned unregister worker reacquires M through its own exact entry
        // incarnation, so release this admission fence before joining/spawning.
        drop(exact_mutation_guard);

        // The started or joined unregister's recorded disposition, which its
        // owned worker publishes once the machine began it: a joiner gets
        // that unregister's, whatever this call passed.
        let (result_rx, coordinator_id, recorded) = match decision {
            CoordinatorDecision::Join {
                coordinator_id,
                result_rx,
                recorded,
            } => {
                drop(registration_transaction_guard.take());
                (result_rx, coordinator_id, recorded)
            }
            CoordinatorDecision::AlreadyAbsent
            | CoordinatorDecision::EpochChanged
            | CoordinatorDecision::RegistrationChanged => {
                drop(registration_transaction_guard.take());
                return Ok(UnregisterTeardownWaitOutcome::Completed(false));
            }
            CoordinatorDecision::UseChanged => {
                drop(registration_transaction_guard.take());
                return Ok(UnregisterTeardownWaitOutcome::UseChanged);
            }
            CoordinatorDecision::NotStoppedResidue => {
                drop(registration_transaction_guard.take());
                return Ok(UnregisterTeardownWaitOutcome::NotStoppedResidue);
            }
            CoordinatorDecision::Completed(result) => {
                drop(registration_transaction_guard.take());
                return result.map(|()| UnregisterTeardownWaitOutcome::Completed(true));
            }
            CoordinatorDecision::Retry => {
                drop(registration_transaction_guard.take());
                return Err(RuntimeDriverError::Internal(format!(
                    "unregister coordinator retry escaped its decision loop for session {session_id}"
                )));
            }
            CoordinatorDecision::Start {
                epoch_id,
                coordinator_id,
                result_tx,
                result_rx,
                teardown_slot,
                recorded,
            } => {
                let registration_transaction_guard = registration_transaction_guard
                    .take()
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "unregister coordinator for session {session_id} started without its registration transaction gate"
                        ))
                    })?;
                self.spawn_owned_unregister_coordinator(
                    session_id,
                    epoch_id,
                    coordinator_id,
                    result_tx,
                    teardown_slot,
                    OwnedUnregisterStart::Admitted(registration_transaction_guard),
                );
                (result_rx, coordinator_id, recorded)
            }
        };

        #[cfg(feature = "test-support")]
        self.report_unregister_wait_test_witness(&wait);

        if wait == UnregisterTeardownWait::ReturnObserver {
            let registration = expected_registration.cloned().ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "unregister observer for session {session_id} was requested without exact registration identity"
                ))
            })?;
            return Ok(UnregisterTeardownWaitOutcome::Pending(
                RuntimeSessionUnregisterObserver::new(
                    registration,
                    coordinator_id,
                    result_rx,
                    recorded,
                ),
            ));
        }

        let result = UnregisterTeardownResultWait {
            session_id: session_id.clone(),
            result_rx,
        };
        match wait {
            UnregisterTeardownWait::UntilTerminal => result
                .until_terminal()
                .await
                .map(|()| UnregisterTeardownWaitOutcome::Completed(true)),
            UnregisterTeardownWait::CallerGrace(deadline) => result
                .within(deadline)
                .await
                .map(|()| UnregisterTeardownWaitOutcome::Completed(true)),
            UnregisterTeardownWait::ReturnCallerGrace(deadline) => {
                Ok(UnregisterTeardownWaitOutcome::Joined(result, deadline))
            }
            UnregisterTeardownWait::ReturnObserver => {
                unreachable!("unregister observer return is handled before synchronous waiting")
            }
        }
    }

    /// Spawn the one owned worker of a freshly installed unregister
    /// coordinator, plus its supervisor that publishes the result.
    ///
    /// Synchronous on purpose: callers install the coordinator and call this
    /// with no await in between, so a caller cancelled at any later await
    /// leaves an owned worker behind, never an installed coordinator without
    /// one. A quiescent close hands over its still-held mutation gate
    /// instead of the registration transaction; the worker commits that
    /// close's `BeginUnregisterSession` prefix under the gate, releases it,
    /// and takes the transaction before the ordinary saga runs.
    fn spawn_owned_unregister_coordinator(
        &self,
        session_id: &SessionId,
        epoch_id: meerkat_core::RuntimeEpochId,
        coordinator_id: uuid::Uuid,
        result_tx: crate::tokio::sync::watch::Sender<Option<UnregisterTeardownResult>>,
        teardown_slot: Option<Arc<crate::runtime_loop::RuntimeLoopTeardownSlot>>,
        start: OwnedUnregisterStart,
    ) {
        let saga_machine = self.clone();
        let saga_session_id = session_id.clone();
        let saga_epoch_id = epoch_id.clone();
        let worker = crate::tokio::spawn(unregister_coordinator_poll_scope(
            coordinator_id,
            async move {
                let registration_transaction_guard = match start {
                    OwnedUnregisterStart::Admitted(registration_transaction_guard) => {
                        registration_transaction_guard
                    }
                    OwnedUnregisterStart::QuiescentPrefix(prefix) => {
                        saga_machine
                            .commit_quiescent_close_prefix(&saga_session_id, prefix)
                            .await?;
                        // M is released: take T afresh, in T-before-M order.
                        saga_machine
                            .lock_session_registration_transaction(&saga_session_id)
                            .await
                    }
                };
                #[cfg(feature = "test-support")]
                saga_machine.run_unregister_saga_test_hold().await;
                saga_machine
                    .run_owned_unregister_teardown(
                        &saga_session_id,
                        &saga_epoch_id,
                        coordinator_id,
                        registration_transaction_guard,
                    )
                    .await
            },
        ));
        let supervisor_machine = self.clone();
        let supervisor_session_id = session_id.clone();
        crate::tokio::spawn(async move {
            let result = match worker.await {
                Ok(result) => result,
                Err(join_error) => Err(RuntimeDriverError::Internal(format!(
                    "owned unregister coordinator task failed: {join_error}"
                ))),
            };
            if let Some(teardown_slot) = teardown_slot.as_ref() {
                teardown_slot.acknowledge_unregister_result(result.clone());
            }
            // Existing joiners retain cloned watch receivers, so clear
            // the matching completed coordinator before publishing.
            // A caller that wakes on this result can therefore start a
            // deliberate retry immediately instead of accidentally
            // rejoining the completed error. The retained loop result
            // prevents its watcher from starting that retry itself.
            supervisor_machine
                .clear_unregister_coordinator(&supervisor_session_id, &epoch_id, coordinator_id)
                .await;
            // A caller woken by the result may drop its own last handle and
            // reopen the realm at once, which needs the machine's execution
            // custody to be free. Release this supervisor's machine, and let
            // a watcher kickoff already in flight on this slot drop the
            // machine and session driver it holds, before publishing. The
            // acknowledgement above keeps a later kickoff of a successful
            // unregister from taking the machine at all.
            drop(supervisor_machine);
            if let Some(teardown_slot) = teardown_slot {
                teardown_slot.watcher_kickoffs_released().await;
            }
            let _ = result_tx.send(Some(result));
        });
    }

    /// The owned worker's first step for a quiescent close: commit and
    /// persist `BeginUnregisterSession` under the mutation gate the admission
    /// took and never released, then release it for the ordinary saga. The
    /// registration transaction is not held here.
    async fn commit_quiescent_close_prefix(
        &self,
        session_id: &SessionId,
        prefix: QuiescentClosePrefix,
    ) -> Result<(), RuntimeDriverError> {
        let QuiescentClosePrefix {
            mutation_guard,
            driver,
        } = prefix;
        self.begin_unregister_under_mutation_gate(
            &mutation_guard,
            session_id,
            &driver,
            BeginUnregisterYield::Nothing,
            UnregisterDisposition::STOP,
            "QuiescentCloseBeginUnregisterSession",
            "quiescent close unregister prefix",
        )
        .await
        .map(|_| ())
    }

    async fn clear_unregister_coordinator(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        coordinator_id: uuid::Uuid,
    ) {
        let mut sessions = self.sessions.write().await;
        let Some(entry) = sessions.get_mut(session_id) else {
            return;
        };
        let should_clear = entry
            .unregister_coordinator
            .as_ref()
            .is_some_and(|coordinator| {
                coordinator.epoch_id == *epoch_id && coordinator.coordinator_id == coordinator_id
            });
        if should_clear {
            entry.unregister_coordinator = None;
        }
    }

    /// Publish to every observer of the exact coordinator `coordinator_id`
    /// the disposition the machine recorded for its unregister, read from
    /// the generated state once the machine began that unregister
    /// ([`RuntimeSessionUnregisterObserver::queued_inputs`]). Only a read of
    /// the machine's record: whatever `BeginUnregisterSession` (or the
    /// unserved attachment's begin) recorded, never a caller's request.
    async fn publish_recorded_unregister_disposition(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        coordinator_id: uuid::Uuid,
    ) {
        let sessions = self.sessions.read().await;
        let Some(entry) = sessions.get(session_id) else {
            return;
        };
        let Some(coordinator) = entry.unregister_coordinator.as_ref().filter(|coordinator| {
            entry.epoch_id == *epoch_id
                && coordinator.epoch_id == *epoch_id
                && coordinator.coordinator_id == coordinator_id
        }) else {
            return;
        };
        let recorded = {
            let authority = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state();
            UnregisterDisposition {
                queued_inputs: state.unregister_queued_inputs,
                requeue_max_age_ms: state.unregister_requeue_max_age_ms,
            }
        };
        // Set once: the machine records one disposition per unregister.
        let _ = coordinator.recorded.set(recorded);
    }

    async fn run_owned_unregister_teardown(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        coordinator_id: uuid::Uuid,
        registration_transaction_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), RuntimeDriverError> {
        let result = self
            .run_owned_unregister_teardown_inner(
                session_id,
                epoch_id,
                coordinator_id,
                registration_transaction_guard,
            )
            .await;
        if let Err(error) = &result {
            let completions = {
                let sessions = self.sessions.read().await;
                sessions
                    .get(session_id)
                    .filter(|entry| &entry.epoch_id == epoch_id)
                    .map(|entry| Arc::clone(&entry.completions))
            };
            if let Some(completions) = completions {
                completions.lock().await.fail_all_waiters(
                    crate::completion::CompletionWaitError::AuthorityUnavailable(error.to_string()),
                );
            }
        }
        result
    }

    pub(super) async fn lock_post_stop_cleanup_attachment(
        &self,
        session_id: &SessionId,
        attachment_id: RuntimeLoopAttachmentId,
    ) -> Result<MachineManagedPostStopFence, RuntimeDriverError> {
        let gate_guard = self
            .lock_current_live_session_mutation_gate(session_id)
            .await
            .map_err(degraded_gate_wait_refusal)?
            .ok_or(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            })?;
        let (authorized, unregister_saga_owns_post_stop) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            let registration_phase = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase;
            (
                // The machine-minted cleanup id is the exact attachment
                // incarnation fence. A task-dead attachment can already have
                // released its channel slot while its retained cleanup/teardown
                // handoff is still current; requiring physical slot ownership
                // here would reject the only owner capable of cleaning it.
                // Replacement publishes a fresh id under this same mutation
                // gate, so stale A can never acquire authority over B.
                entry.post_stop_cleanup_attachment_id == Some(attachment_id),
                registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining,
            )
        };
        if !authorized {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "runtime loop no longer owns post-stop cleanup authority for session {session_id}"
                ),
            });
        }
        if unregister_saga_owns_post_stop {
            // Generated Draining means the independently-owned unregister saga
            // already owns final cleanup. Retaining M in the loop handoff would
            // deadlock that saga when it commits producer dispositions before
            // consuming this executor. The attachment check above is still the
            // exact fence; only its mechanical lock is released here.
            drop(gate_guard);
            Ok(MachineManagedPostStopFence::UnregisterSagaOwned)
        } else {
            Ok(MachineManagedPostStopFence::Retained(gate_guard))
        }
    }

    async fn complete_post_stop_cleanup_if_needed(
        &self,
        session_id: &SessionId,
        attachment_id: RuntimeLoopAttachmentId,
        turn_finalization_boundary_already_held: bool,
    ) -> Result<(), RuntimeDriverError> {
        // Cleanup intentionally runs without the session mutation gate. A
        // persistent surface takes its stable turn-finalization boundary before
        // its recovery gate here. Runtime/direct commits use the same outer
        // boundary and then machine mutation -> recovery, so cleanup never
        // introduces the old recovery -> machine inversion. Generated Draining
        // fences explicit unregister; for ordinary stop, the committed Stopped
        // lifecycle plus the exact cleanup id fence readmission/replacement.
        // This attachment-local mutex makes concurrent loop/external/retry
        // attempts exactly-once.
        let cleanup_gate = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(());
            };
            if entry.post_stop_cleanup_attachment_id != Some(attachment_id) {
                return Ok(());
            }
            if entry.post_stop_cleanup_complete {
                let completed_handle = entry.post_stop_cleanup_handle.clone();
                drop(sessions);
                Self::join_actor_after_completed_post_stop_cleanup(
                    completed_handle,
                    turn_finalization_boundary_already_held,
                )
                .await;
                return Ok(());
            }
            Arc::clone(&entry.post_stop_cleanup_gate)
        };
        let cleanup_guard = cleanup_gate.lock().await;

        let cleanup_handle = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(());
            };
            if entry.post_stop_cleanup_attachment_id != Some(attachment_id) {
                return Ok(());
            }
            if entry.post_stop_cleanup_complete {
                let completed_handle = entry.post_stop_cleanup_handle.clone();
                drop(sessions);
                drop(cleanup_guard);
                Self::join_actor_after_completed_post_stop_cleanup(
                    completed_handle,
                    turn_finalization_boundary_already_held,
                )
                .await;
                return Ok(());
            }
            entry.post_stop_cleanup_handle.clone()
        };

        if let Some(cleanup_handle) = cleanup_handle {
            let cleanup_result = if turn_finalization_boundary_already_held {
                cleanup_handle
                    .cleanup_after_runtime_stop_terminalized_under_turn_finalization_boundary()
                    .await
            } else {
                cleanup_handle
                    .cleanup_after_runtime_stop_terminalized()
                    .await
            };
            cleanup_result.map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "post-stop service cleanup failed for session {session_id}: {error}"
                ))
            })?;
        }

        let mut sessions = self.sessions.write().await;
        let Some(entry) = sessions.get_mut(session_id) else {
            return Ok(());
        };
        if entry.post_stop_cleanup_attachment_id != Some(attachment_id) {
            return Ok(());
        }
        entry.post_stop_cleanup_complete = true;
        drop(sessions);
        drop(cleanup_guard);
        Ok(())
    }

    /// Direct access to the shared cleanup entry for deterministic unit tests.
    /// Test callers read the attachment id minted by normal handle installation.
    #[cfg(test)]
    pub(super) async fn complete_post_stop_cleanup_for_test(
        &self,
        session_id: &SessionId,
        attachment_id: RuntimeLoopAttachmentId,
        turn_finalization_boundary_already_held: bool,
    ) -> Result<(), RuntimeDriverError> {
        self.complete_post_stop_cleanup_if_needed(
            session_id,
            attachment_id,
            turn_finalization_boundary_already_held,
        )
        .await
    }

    /// A boundary-owned cleanup callback discards the actor without waiting
    /// for it to exit (the actor may need that boundary to drain), so a
    /// completed cleanup is not actor exit. A later caller that holds no
    /// turn-finalization boundary still joins the exact removed actor, with no
    /// machine lock held, before it reports cleanup done.
    async fn join_actor_after_completed_post_stop_cleanup(
        cleanup_handle: Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPostStopCleanupHandle>>,
        turn_finalization_boundary_already_held: bool,
    ) {
        if turn_finalization_boundary_already_held {
            return;
        }
        if let Some(cleanup_handle) = cleanup_handle {
            cleanup_handle.await_removed_actor_exit().await;
        }
    }

    /// Release the exact surface-owned actor/sidecar incarnation after a
    /// durability fault has made the runtime registration unrecoverable in
    /// place. Unlike ordinary stop cleanup this is not a terminal lifecycle
    /// projection and must not route through a callback that can archive or
    /// unregister the runtime recursively.
    async fn complete_post_stop_cleanup_after_reload_required_if_needed(
        &self,
        session_id: &SessionId,
        attachment_id: RuntimeLoopAttachmentId,
    ) -> Result<(), RuntimeDriverError> {
        let cleanup_gate = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(());
            };
            if entry.post_stop_cleanup_attachment_id != Some(attachment_id)
                || entry.post_stop_cleanup_complete
            {
                return Ok(());
            }
            Arc::clone(&entry.post_stop_cleanup_gate)
        };
        let _cleanup_guard = cleanup_gate.lock().await;
        let cleanup_handle = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(());
            };
            if entry.post_stop_cleanup_attachment_id != Some(attachment_id)
                || entry.post_stop_cleanup_complete
            {
                return Ok(());
            }
            entry.post_stop_cleanup_handle.clone()
        };
        if let Some(cleanup_handle) = cleanup_handle {
            cleanup_handle
                .cleanup_after_durability_reload_required()
                .await
                .map_err(|error| {
                    RuntimeDriverError::Internal(format!(
                        "durability-reload surface cleanup failed for session {session_id}: {error}"
                    ))
                })?;
        }
        let mut sessions = self.sessions.write().await;
        let Some(entry) = sessions.get_mut(session_id) else {
            return Ok(());
        };
        if entry.post_stop_cleanup_attachment_id == Some(attachment_id) {
            entry.post_stop_cleanup_complete = true;
        }
        Ok(())
    }

    /// Complete service/surface cleanup for exactly the attachment whose
    /// runtime-owned decorator has committed an ordinary stop.
    ///
    /// The opaque attachment ID is minted and retained by this machine. The
    /// mutation gate, exact-ID check, and committed `Stopped` witness together
    /// prevent stale A from cleaning replacement B. Ordinary stop preserves the
    /// generated registered `Stopped` state; only an explicit unregister (or an
    /// abnormal loop-exit disposition) opens the machine-owned `Draining` saga.
    async fn complete_terminalized_runtime_loop_cleanup_if_current_with_guard(
        &self,
        session_id: &SessionId,
        attachment_id: RuntimeLoopAttachmentId,
        gate_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), RuntimeDriverError> {
        let (driver, registration_phase) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(());
            };
            if entry.post_stop_cleanup_attachment_id != Some(attachment_id) {
                // This loop is stale relative to the current service cleanup
                // authority; it must not touch a replacement actor.
                return Ok(());
            }
            let registration_phase = entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase;
            (Arc::clone(&entry.driver), registration_phase)
        };
        #[cfg(test)]
        {
            let mut fail_session = self
                .test_fail_post_stop_unregister_after_fence
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if fail_session.as_ref() == Some(session_id) {
                *fail_session = None;
                drop(fail_session);
                drop(gate_guard);
                return Err(RuntimeDriverError::Internal(
                    "injected post-stop cleanup failure after fence consumption".to_string(),
                ));
            }
        }
        if !matches!(
            driver.lock().await.runtime_state(),
            RuntimeState::Stopped | RuntimeState::Retired
        ) {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "post-stop cleanup for session {session_id} requires committed Stopped or Retired runtime authority"
                ),
            });
        }
        if registration_phase == crate::meerkat_machine::dsl::RegistrationPhase::Draining {
            // An external unregister already owns the generated drain and is
            // awaiting this loop. Release the mutation fence and return; that
            // owner invokes the retained cleanup handle outside the machine
            // gate after this loop has quiesced.
            drop(gate_guard);
            return Ok(());
        }
        if registration_phase != crate::meerkat_machine::dsl::RegistrationPhase::Queuing {
            drop(gate_guard);
            return Ok(());
        }
        // Service cleanup may acquire the stable turn-finalization boundary B.
        // Release M first, then let the compare-and-remove cleanup revalidate
        // this exact id before and after its callback. The committed Stopped
        // phase prevents readmission until the ordinary stop coordinator has
        // completed, and any later replacement necessarily publishes a new id.
        drop(gate_guard);
        self.complete_post_stop_cleanup_if_needed(session_id, attachment_id, false)
            .await
    }

    #[cfg(test)]
    pub(crate) fn fail_next_post_stop_unregister_after_fence_for_test(
        &self,
        session_id: &SessionId,
    ) {
        *self
            .test_fail_post_stop_unregister_after_fence
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(session_id.clone());
    }

    /// Unregister a session and report whether the machine-owned detach and
    /// durable Idle projection committed. Callers performing compensation
    /// must use this checked form; swallowing a persistence failure would
    /// falsely claim that a resumed durable session was preserved.
    pub async fn try_unregister_session(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_unregister_teardown(session_id, None, UnregisterTeardownCaller::Explicit)
            .await
    }

    /// Stage `BeginUnregisterSession`, which opens the machine-owned drain
    /// window. Carries the same binding facts as the final `UnregisterSession`
    /// so the machine can match them against the active runtime authority.
    async fn stage_begin_unregister_session_authority(
        &self,
        session_id: &SessionId,
        requested: UnregisterDisposition,
    ) -> Result<StagedSessionDslInput, String> {
        let sessions = self.sessions.read().await;
        let entry = sessions.get(session_id).ok_or_else(|| {
            RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            }
            .to_string()
        })?;
        if let Some(error) = entry.dsl_mutation_blocked_by_unregister(session_id) {
            return Err(error.to_string());
        }
        let mechanically_pending_attachment =
            matches!(entry.attachment_slot, RuntimeLoopAttachmentSlot::Pending(_));
        // The disposition of the coordinator that owns this unregister; a
        // prefix begun without one carries the caller's request (an
        // attachment that never served asks to keep, the runtime loop's own
        // teardown stops).
        let (queued_inputs, requeue_max_age_ms) = entry
            .unregister_coordinator
            .as_ref()
            .map_or(requested, |coordinator| coordinator.queued_inputs)
            .dsl_disposition();
        let mut authority = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let state = authority.state();
        // A pre-serving loop can close its serving receiver and commit Stopped
        // before the pending publication owner begins abort. The terminal
        // lifecycle fact then selects ordinary retained-snapshot unregister;
        // the Unserved arm applies only while the runtime remains live.
        // Select and stage under the same DSL mutex so watcher feedback cannot
        // move live -> Stopped between classification and transition.
        let unserved_attachment = mechanically_pending_attachment
            && matches!(
                state.lifecycle_phase,
                crate::meerkat_machine::dsl::MeerkatPhase::Idle
                    | crate::meerkat_machine::dsl::MeerkatPhase::Attached
                    | crate::meerkat_machine::dsl::MeerkatPhase::Running
            );
        let dsl_session_id = crate::meerkat_machine::dsl::SessionId::from_domain(session_id);
        let agent_runtime_id = state.active_runtime_id.clone();
        let fence_token = state.active_fence_token;
        let generation = state.active_runtime_generation;
        let runtime_epoch_id = state.active_runtime_epoch_id.clone();
        let (begin_input, context) = if unserved_attachment {
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::BeginUnregisterUnservedAttachment {
                    session_id: dsl_session_id,
                    agent_runtime_id,
                    fence_token,
                    generation,
                    runtime_epoch_id,
                    queued_inputs,
                },
                "BeginUnregisterUnservedAttachment",
            )
        } else {
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::BeginUnregisterSession {
                    session_id: dsl_session_id,
                    agent_runtime_id,
                    fence_token,
                    generation,
                    runtime_epoch_id,
                    queued_inputs,
                    requeue_max_age_ms,
                },
                "BeginUnregisterSession",
            )
        };
        Self::stage_dsl_transition_on_locked_authority(
            &mut authority,
            &entry.quiescence,
            begin_input,
            context,
        )
    }

    async fn stage_unregister_session_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<
        (
            StagedSessionDslInput,
            RuntimeOpsLifecycleDurabilityAuthority,
        ),
        RuntimeDriverError,
    > {
        let (durability_input, untold_end_durability_input, unregister_input) = {
            let authority = self.session_dsl_authority(session_id).await.map_err(|reason| {
                RuntimeDriverError::ValidationFailed {
                    reason: format!(
                        "generated unregister authority unavailable for session {session_id}: {reason}"
                    ),
                }
            })?;
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state();
            let dsl_session_id = crate::meerkat_machine::dsl::SessionId::from_domain(session_id);
            let agent_runtime_id = state.active_runtime_id.clone();
            let fence_token = state.active_fence_token;
            let generation = state.active_runtime_generation;
            let runtime_epoch_id = state.active_runtime_epoch_id.clone();
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveRuntimeOpsLifecycleDurability {
                    session_id: dsl_session_id.clone(),
                    agent_runtime_id: agent_runtime_id.clone(),
                    fence_token,
                    generation,
                    runtime_epoch_id: runtime_epoch_id.clone(),
                },
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveRuntimeOpsLifecycleDurabilityForUntoldEnd {
                    session_id: dsl_session_id.clone(),
                    agent_runtime_id: agent_runtime_id.clone(),
                    fence_token,
                    generation,
                    runtime_epoch_id: runtime_epoch_id.clone(),
                },
                crate::meerkat_machine::dsl::MeerkatMachineInput::UnregisterSession {
                    session_id: dsl_session_id,
                    agent_runtime_id,
                    fence_token,
                    generation,
                    runtime_epoch_id,
                },
            )
        };
        let authority = if self.store.is_some() {
            // Whether an end is still untold: the answer of the session's
            // operation registry, whose machine holds the feed, the cursors
            // and the rule. The shell only puts the answer to the session's
            // own machine as the input it stages: the ordinary verdict, or
            // the one that keeps the snapshot for the next registration. The
            // registry is retired by now, so no end can land after this
            // read. A session without a registry holds no end; a registry
            // that cannot answer keeps the snapshot (an end is not given up
            // on a failed read).
            let completion_notice_owed = {
                let registry = {
                    let sessions = self.sessions.read().await;
                    sessions
                        .get(session_id)
                        .map(|entry| Arc::clone(&entry.ops_lifecycle))
                };
                match registry.map(|registry| registry.completion_notice_owed()) {
                    None => false,
                    Some(Ok(owed)) => owed,
                    Some(Err(error)) => {
                        tracing::warn!(
                            %session_id,
                            %error,
                            "the operation registry could not answer whether an end is untold; keeping its snapshot"
                        );
                        true
                    }
                }
            };
            let (durability_input, context) = if completion_notice_owed {
                (
                    untold_end_durability_input,
                    "ResolveRuntimeOpsLifecycleDurabilityForUntoldEnd",
                )
            } else {
                (durability_input, "ResolveRuntimeOpsLifecycleDurability")
            };
            let durability_effects = self
                .preview_session_dsl_input(session_id, durability_input, context)
                .await
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
            runtime_ops_lifecycle_durability_authority_from_effects(
                session_id,
                &durability_effects,
            )?
        } else {
            RuntimeOpsLifecycleDurabilityAuthority {
                action:
                    crate::meerkat_machine::dsl::RuntimeOpsLifecycleDurabilityAction::RetainSnapshot,
            }
        };
        let mut sessions = self.sessions.write().await;
        let entry = sessions
            .get_mut(session_id)
            .ok_or(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            })?;
        // Once the final transition is staged, every detached session-owned
        // handle must fail closed on both persistent and storeless machines.
        // An ordinary persistence failure rolls back only to the completed-
        // drain retry anchor; it never reopens the retired runtime epoch.
        entry.close_handle_teardown_gate();
        let staged = Self::stage_dsl_transition_on_authority(
            &entry.dsl_authority,
            &entry.quiescence,
            unregister_input,
            "UnregisterSession",
        )
        .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        if self.store.is_some() {
            entry.pending_unregister_finalization = Some(PendingUnregisterFinalization {
                finalization_id: uuid::Uuid::new_v4(),
                durability_authority: authority.clone(),
                committed_snapshot: staged.committed_snapshot.clone(),
            });
        }
        drop(sessions);
        Ok((staged, authority))
    }

    async fn finalize_unregistered_session(
        &self,
        driver: SharedDriver,
        durability_authority: RuntimeOpsLifecycleDurabilityAuthority,
        retired_ops_epoch: &meerkat_core::RuntimeEpochId,
    ) -> Result<(), RuntimeDriverError> {
        let mut driver = driver.lock().await;
        driver.sync_control_projection_from_dsl_authority();

        match durability_authority.action {
            crate::meerkat_machine::dsl::RuntimeOpsLifecycleDurabilityAction::DeleteSnapshot => {
                let delete_authority = durability_authority
                    .delete_ops_finalization_authority()
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(
                            "generated DeleteSnapshot verdict lost its finalization witness"
                                .to_string(),
                        )
                    })?;
                driver
                    .commit_unregister_finalization(
                        "unregister",
                        retired_ops_epoch,
                        delete_authority,
                    )
                    .await
            }
            crate::meerkat_machine::dsl::RuntimeOpsLifecycleDurabilityAction::RetainSnapshot => {
                // Retaining the ops snapshot does not authorize retaining an
                // unfinished unregister prefix. Persist the generated final image so
                // Retired remains terminal with its bindings and drain obligations
                // cleared instead of leaving recovery anchored in Draining.
                let retain_authority = durability_authority
                    .retain_ops_finalization_authority()
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(
                            "generated RetainSnapshot verdict lost its finalization witness"
                                .to_string(),
                        )
                    })?;
                driver
                    .persist_completed_unregister_machine_lifecycle("unregister", retain_authority)
                    .await
            }
        }
    }

    /// Publish the generated terminal lifecycle and retire the matching ops
    /// snapshot through the store's single atomic unregister transaction. The
    /// live entry stays installed until that transaction succeeds; on failure
    /// the generated completed-drain snapshot remains the retry anchor.
    async fn finalize_unregister_durability_transaction(
        &self,
        driver: SharedDriver,
        durability_authority: RuntimeOpsLifecycleDurabilityAuthority,
        retired_ops_epoch: &meerkat_core::RuntimeEpochId,
    ) -> Result<(), RuntimeDriverError> {
        self.finalize_unregistered_session(driver, durability_authority, retired_ops_epoch)
            .await
    }

    async fn persist_unregister_progress(
        driver: &SharedDriver,
        context: &'static str,
    ) -> Result<(), RuntimeDriverError> {
        let mut driver = driver.lock().await;
        driver.sync_control_projection_from_dsl_authority();
        driver.persist_current_machine_lifecycle(context).await
    }

    /// Persist the generated unregister prefix before a teardown-required
    /// runtime apply releases its exact executor to the loop handoff. This
    /// method deliberately does not start or join the unregister saga: the
    /// external watcher owns that step after the loop has exited.
    pub(crate) async fn begin_unregister_from_runtime_loop_teardown(
        &self,
        session_id: &SessionId,
        driver: &SharedDriver,
    ) -> Result<(), RuntimeDriverError> {
        self.begin_unregister_from_runtime_loop_teardown_inner(
            session_id,
            driver,
            false,
            UnregisterDisposition::STOP,
        )
        .await
        .map(|_| ())
    }

    /// [`Self::begin_unregister_from_runtime_loop_teardown`] for a teardown
    /// that keeps the session's work for its next start: the unregister
    /// begins with the disposition a graceful shutdown uses when its host
    /// names none ([`Self::graceful_shutdown_queued_inputs`]), so a runtime
    /// with a persistence store requeues and one without stops, as before.
    /// An unregister already in progress keeps the disposition it began
    /// with.
    pub(crate) async fn begin_unregister_from_runtime_loop_teardown_keeping_work(
        &self,
        session_id: &SessionId,
        driver: &SharedDriver,
    ) -> Result<(), RuntimeDriverError> {
        let disposition = self
            .graceful_shutdown_queued_inputs()
            .recorded()
            .unwrap_or(UnregisterDisposition::STOP);
        self.begin_unregister_from_runtime_loop_teardown_inner(
            session_id,
            driver,
            false,
            disposition,
        )
        .await
        .map(|_| ())
    }

    /// Runtime-loop empty-resume teardown prefix: a resume batch ended with
    /// no pending boundary, and MeerkatMachine decides whether the
    /// registration retires (`ResolveEmptyResumeRetirement`).
    ///
    /// Under the session mutation gate the shell observes whether admitted
    /// input is queued in any lane and asks the verdict. `Retire` (nothing
    /// queued, a session-owned registration) stages `BeginUnregisterSession`
    /// as before. `KeepServing` (input queued, or a composition-owned
    /// registration: a mob member stays loaded until its mob releases it)
    /// stages nothing and returns
    /// [`RuntimeLoopTeardownUnregisterAdmission::KeepServing`]. The gate is
    /// what closes the race between the observation and this prefix:
    /// ingress admission takes the same gate, so input cannot be admitted
    /// between the verdict and `BeginUnregisterSession`.
    pub(crate) async fn begin_unregister_from_runtime_loop_empty_resume(
        &self,
        session_id: &SessionId,
        driver: &SharedDriver,
    ) -> Result<RuntimeLoopTeardownUnregisterAdmission, RuntimeDriverError> {
        self.begin_unregister_from_runtime_loop_teardown_inner(
            session_id,
            driver,
            true,
            UnregisterDisposition::STOP,
        )
        .await
    }

    async fn begin_unregister_from_runtime_loop_teardown_inner(
        &self,
        session_id: &SessionId,
        driver: &SharedDriver,
        empty_resume: bool,
        disposition: UnregisterDisposition,
    ) -> Result<RuntimeLoopTeardownUnregisterAdmission, RuntimeDriverError> {
        let gate_guard = self
            .lock_current_runtime_loop_driver_authority(session_id, driver)
            .await?;
        let yield_to = if empty_resume {
            BeginUnregisterYield::EmptyResumeVerdict
        } else {
            BeginUnregisterYield::Nothing
        };
        match self
            .begin_unregister_under_mutation_gate(
                &gate_guard,
                session_id,
                driver,
                yield_to,
                disposition,
                "TeardownRequiredBeginUnregisterSession",
                "teardown-required runtime-loop unregister prefix",
            )
            .await?
        {
            GatedBeginUnregister::Began => Ok(RuntimeLoopTeardownUnregisterAdmission::Began),
            GatedBeginUnregister::KeepServing => {
                Ok(RuntimeLoopTeardownUnregisterAdmission::KeepServing)
            }
        }
    }

    /// The gated unregister prefix shared by the runtime loop's teardown and
    /// the same-registration quiescent close. `disposition` is what the
    /// unregister does with the session's queued inputs when this call
    /// begins it.
    ///
    /// The caller holds the session's mutation gate (`_held_gate`) for the
    /// whole call. Ingress admission and runtime-loop queue admission take
    /// that same gate, so no input can be admitted between the yield check
    /// and `BeginUnregisterSession`; once the drain window is open, every
    /// later admission fails closed.
    #[allow(clippy::too_many_arguments)]
    async fn begin_unregister_under_mutation_gate(
        &self,
        _held_gate: &crate::tokio::sync::OwnedMutexGuard<()>,
        session_id: &SessionId,
        driver: &SharedDriver,
        yield_to: BeginUnregisterYield,
        disposition: UnregisterDisposition,
        transition_context: &str,
        persist_context: &'static str,
    ) -> Result<GatedBeginUnregister, RuntimeDriverError> {
        if yield_to == BeginUnregisterYield::EmptyResumeVerdict {
            let queued_input_present = driver.lock().await.has_queued_input_in_any_lane();
            // Whether a job the session's own agent started is still owed
            // its end's turn: the answer of the session's operation registry,
            // whose machine holds the rule. A session without a registry
            // holds no such job; a registry that cannot answer keeps the
            // registration (the turn is not given up on a failed read). The
            // answer stays true until this verdict is acted on: a starter job
            // is declared only by a tool call of a run, and no run can start
            // under the mutation gate this caller holds; an end that lands
            // meanwhile only keeps the job owed until the wake takes it.
            let registry = {
                let sessions = self.sessions.read().await;
                sessions
                    .get(session_id)
                    .map(|entry| Arc::clone(&entry.ops_lifecycle))
            };
            let starter_job_outstanding = match registry
                .as_ref()
                .map(|registry| registry.starter_job_outstanding())
            {
                None => false,
                Some(Ok(outstanding)) => outstanding,
                Some(Err(error)) => {
                    tracing::warn!(
                        %session_id,
                        %error,
                        "the operation registry could not answer whether a starter job is outstanding; keeping the registration"
                    );
                    true
                }
            };
            // Whether a job end that a run carried is still taken by no
            // completed run: the same registry's answer, read the same way.
            // Each fact has an input of its own on the machine, whose one
            // arm answers what the fact means for the registration; the
            // builder below only picks which one input is applied. The
            // answer is stable under the gate too: only a run's boundary
            // raises the carry and only a completed run's commit takes it.
            let carried_job_end_outstanding = match registry
                .as_ref()
                .map(|registry| registry.carried_completion_outstanding())
            {
                None => false,
                Some(Ok(outstanding)) => outstanding,
                Some(Err(error)) => {
                    tracing::warn!(
                        %session_id,
                        %error,
                        "the operation registry could not answer whether a carried job end is outstanding; keeping the registration"
                    );
                    true
                }
            };
            match self
                .resolve_empty_resume_retirement(
                    session_id,
                    queued_input_present,
                    starter_job_outstanding,
                    carried_job_end_outstanding,
                )
                .await?
            {
                crate::meerkat_machine::dsl::EmptyResumeRetirementVerdict::KeepServing => {
                    return Ok(GatedBeginUnregister::KeepServing);
                }
                crate::meerkat_machine::dsl::EmptyResumeRetirementVerdict::Retire => {}
            }
        }
        match self
            .stage_begin_unregister_session_authority(session_id, disposition)
            .await
        {
            Ok(staged) => {
                self.commit_session_dsl_transition(session_id, staged, transition_context)
                    .await
                    .map_err(RuntimeDriverError::Internal)?;
            }
            Err(reason) => {
                let already_draining =
                    self.session_dsl_state(session_id).await.is_ok_and(|state| {
                        state.registration_phase
                            == crate::meerkat_machine::dsl::RegistrationPhase::Draining
                    });
                if !already_draining {
                    return Err(self
                        .classify_session_dsl_rejection(session_id, reason)
                        .await);
                }
            }
        }
        Self::persist_unregister_progress(driver, persist_context).await?;
        Ok(GatedBeginUnregister::Began)
    }

    /// MeerkatMachine's verdict for an empty resume: `Retire` when nothing is
    /// queued, no job of the session's own agent is still owed its end's
    /// turn, no job end that a run carried is still taken by no completed
    /// run, and the registration is session-owned; `KeepServing` when input
    /// is queued, such a job or such an end is outstanding, or the
    /// composition owns the registration's residency. With such a job
    /// outstanding the question is put as `KeepEmptyResumeForStarterJob`;
    /// otherwise, with such an end outstanding, as
    /// `KeepEmptyResumeForCarriedJobEnd`; the one verdict of either is
    /// `KeepServing`. Otherwise it is put as `ResolveEmptyResumeRetirement`.
    /// Exactly one input is applied per verdict. A pure verdict:
    /// it changes no machine state. The caller holds the session mutation
    /// gate, so the queued-input observation it passes stays true until it
    /// acts on the verdict.
    async fn resolve_empty_resume_retirement(
        &self,
        session_id: &SessionId,
        queued_input_present: bool,
        starter_job_outstanding: bool,
        carried_job_end_outstanding: bool,
    ) -> Result<crate::meerkat_machine::dsl::EmptyResumeRetirementVerdict, RuntimeDriverError> {
        let (input, label) = if starter_job_outstanding {
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::KeepEmptyResumeForStarterJob,
                "KeepEmptyResumeForStarterJob",
            )
        } else if carried_job_end_outstanding {
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::KeepEmptyResumeForCarriedJobEnd,
                "KeepEmptyResumeForCarriedJobEnd",
            )
        } else {
            (
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveEmptyResumeRetirement {
                    queued_input_present,
                },
                "ResolveEmptyResumeRetirement",
            )
        };
        let (_, effects) = self
            .apply_session_dsl_input(session_id, input, label)
            .await
            .map_err(RuntimeDriverError::Internal)?;
        effects
            .as_slice()
            .iter()
            .find_map(|effect| {
                match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::EmptyResumeRetirementResolved {
                    verdict,
                } => Some(*verdict),
                _ => None,
            }
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "the empty-resume verdict of session {session_id} emitted no authority verdict"
                ))
            })
    }

    /// Whether the exact current registration's entry has an installed
    /// unregister coordinator for that registration's epoch. Read-only: it
    /// waits on neither the registration transaction nor the mutation gate.
    async fn registration_has_installed_unregister_coordinator(
        &self,
        registration: &RuntimeSessionRegistrationWitness,
    ) -> bool {
        let sessions = self.sessions.read().await;
        sessions
            .get(registration.session_id())
            .is_some_and(|entry| {
                &entry.epoch_id == registration.epoch_id()
                    && registration.matches_entry(entry)
                    && entry
                        .unregister_coordinator
                        .as_ref()
                        .is_some_and(|coordinator| &coordinator.epoch_id == registration.epoch_id())
            })
    }

    /// Whether the registration's machine-owned truth holds work an
    /// unregister would interrupt: a non-terminal input (accepted, queued,
    /// staged or applied but not consumed) or a run in flight. Callers hold
    /// the session mutation gate, so the answer stays true until they
    /// release it.
    async fn registration_holds_active_work(
        &self,
        session_id: &SessionId,
        driver: &SharedDriver,
    ) -> Result<bool, RuntimeDriverError> {
        if !driver
            .lock()
            .await
            .as_driver()
            .active_input_ids()
            .is_empty()
        {
            return Ok(true);
        }
        let state = self.session_dsl_state(session_id).await.map_err(|error| {
            RuntimeDriverError::Internal(format!(
                "generated run state unavailable for quiescent close of session {session_id}: {error}"
            ))
        })?;
        Ok(state.current_run_id.is_some()
            || state.lifecycle_phase == crate::meerkat_machine::dsl::MeerkatPhase::Running)
    }

    pub(super) async fn unregister_session_inner(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_unregister_teardown(session_id, None, UnregisterTeardownCaller::Explicit)
            .await
    }

    /// [`Self::unregister_session_inner`] with the stop caller's wait policy:
    /// the canonical unregister owner joined on behalf of an explicit stop is
    /// awaited to terminal completion when the stop caller asked for it.
    async fn unregister_session_inner_with_wait(
        &self,
        session_id: &SessionId,
        wait: RuntimeStopCallerWait,
    ) -> Result<(), RuntimeDriverError> {
        self.join_or_start_unregister_teardown_with_admission(
            session_id,
            None,
            UnregisterTeardownCaller::Explicit,
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            None,
            Self::unregister_wait_for_stop_caller(wait),
        )
        .await
        .and_then(UnregisterTeardownWaitOutcome::require_completed)
        .map(|_| ())
    }

    /// Two-phase unregister drain (campaign 0.7.2 D1).
    ///
    /// The shell must quiesce every in-process producer of session-scoped
    /// inputs before the machine commits teardown, so a run that commits
    /// terminally while unregister races it still resolves its completion
    /// waiters with the committed outcome (never an authority error).
    ///
    /// Sequence:
    /// 1. (gate held) `BeginUnregisterSession` opens the machine-owned drain
    ///    window (`registration_phase = Draining`, three obligation flags set)
    ///    and emits the three `Request*ForUnregister` owner-realized effects.
    /// 2. Discharge the runtime-loop-stop obligation by detaching the loop
    ///    channels (dropping `wake_tx`/`effect_tx`) while keeping its
    ///    `JoinHandle`; discharge the comms-drain obligation by aborting the
    ///    drain task while keeping its `JoinHandle`.
    /// 3. **Drop the mutation gate.** With `Draining` already visible, prove
    ///    physical live-channel absence while retaining the live/lifecycle
    ///    lease. Close callbacks may re-acquire the mutation gate, but no Open
    ///    or same-ID replacement can enter the window.
    /// 4. The in-flight run commits and the loop exits through
    ///    `lock_current_runtime_loop_driver_authority`, which re-acquires this
    ///    same mutation gate — awaiting the loop under the gate would deadlock.
    ///    The loop's own commits are exactly what we wait for.
    /// 5. The independently-owned saga awaits the exact runtime-loop
    ///    `JoinHandle` without aborting it. Caller-visible waiting and live
    ///    interrupt delivery are bounded separately; timeout returns typed
    ///    in-progress truth while this saga remains joinable. The comms drain
    ///    task's `JoinError::is_cancelled` is benign — it was just aborted.
    /// 6. Re-acquire the gate; resolve any completion waiters the in-flight run
    ///    did not already resolve with the runtime-terminated outcome.
    /// 7. Fire the three `*ForUnregister` feedback inputs to close the
    ///    obligations.
    /// 8. Stage + commit the final `UnregisterSession`; persist, remove the
    ///    entry, finalize.
    async fn run_owned_unregister_teardown_inner(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        coordinator_id: uuid::Uuid,
        registration_transaction_guard: crate::tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), RuntimeDriverError> {
        // #1446: each numbered phase of this saga runs in its own boxed async
        // block, so the phase's temporaries (staged transitions, generated
        // machine-state copies, feedback rows) occupy that block's poll frame
        // only while the phase runs. Debug builds give every temporary its own
        // stack slot, so the former single flat body reserved all phases'
        // temporaries at once (a ~788 KB poll frame). Phase bodies, ordering,
        // guard lifetimes and drop order are unchanged; inside a phase,
        // `ControlFlow::Break(())` is the former `return Ok(())`.
        #[cfg_attr(not(feature = "live"), allow(unused_variables))]
        let (
            entry_incarnation,
            live_lifecycle_lease,
            gate_guard,
            driver_handle,
            completions,
            publication_handle,
            post_stop_cleanup_attachment_id,
        ) = match crate::stack_relief::box_in_own_frame(|| async {
        let (pending_finalization, entry_incarnation) = {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(ControlFlow::Break(()));
            };
            if &entry.epoch_id != epoch_id
                || !entry
                    .unregister_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| {
                        coordinator.epoch_id == *epoch_id
                            && coordinator.coordinator_id == coordinator_id
                    })
            {
                return Ok(ControlFlow::Break(()));
            }
            (
                entry.pending_unregister_finalization.clone(),
                UnregisterEntryIncarnationWitness {
                    mutation_gate: entry.mutation_gate.clone(),
                    ops_lifecycle: Arc::clone(&entry.ops_lifecycle),
                    #[cfg(feature = "live")]
                    live_lifecycle_gate: Arc::clone(&entry.live_lifecycle_gate),
                },
            )
        };
        // The present exact coordinator plus generated Draining/pending truth
        // is now the process-local replacement fence. T protects coordinator
        // installation and the final compare-remove only; retaining it across
        // driver/store work would make same-ID registration wait indefinitely
        // instead of observing typed in-progress/finalization truth.
        drop(registration_transaction_guard);
        #[cfg(feature = "live")]
        let live_lifecycle_lease = match crate::stack_relief::box_in_own_frame(|| {
            self.acquire_unregister_live_lifecycle_lease(session_id)
        })
        .await?
        {
            Some(lease) => lease,
            None => return Ok(ControlFlow::Break(())),
        };
        #[cfg(all(feature = "live", feature = "test-support"))]
        self.report_unregister_saga_live_lease_test_signal();
        #[cfg(feature = "live")]
        let Some(gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(
                session_id,
                &entry_incarnation,
                &live_lifecycle_lease,
            )
        })
        .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        #[cfg(not(feature = "live"))]
        let Some(gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(session_id, &entry_incarnation)
        })
        .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized start");
        let (driver_handle, completions, publication_handle, post_stop_cleanup_attachment_id) = {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(ControlFlow::Break(()));
            };
            if &entry.epoch_id != epoch_id
                || !entry_incarnation.matches(entry)
                || !entry
                    .unregister_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| {
                        coordinator.epoch_id == *epoch_id
                            && coordinator.coordinator_id == coordinator_id
                    })
            {
                return Ok(ControlFlow::Break(()));
            }
            (
                Arc::clone(&entry.driver),
                Arc::clone(&entry.completions),
                entry.publication_handle(),
                entry.post_stop_cleanup_attachment_id,
            )
        };

        // Do not cross the generated Draining boundary unless every active
        // directed input already has an exact terminal publication
        // capability. Draining deliberately prevents attaching a new
        // executor, so a later missing-publisher error would otherwise be a
        // permanent teardown state rather than a recoverable precondition.
        if publication_handle.is_none()
            && crate::stack_relief::box_in_own_frame(|| driver_handle.lock())
                .await
                .active_inputs_require_terminal_publication()?
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "session {session_id} has active directed input but no terminal publication capability"
                ),
            });
        }

        if let Some(pending) = pending_finalization {
            let exact_retry_witness_is_current = {
                let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
                let Some(entry) = sessions.get(session_id) else {
                    return Ok(ControlFlow::Break(()));
                };
                Self::finalized_unregister_entry_is_exact(
                    entry,
                    session_id,
                    epoch_id,
                    &entry_incarnation,
                    &driver_handle,
                    coordinator_id,
                    &pending.committed_snapshot,
                    Some(&pending),
                )?
            };
            if !exact_retry_witness_is_current {
                return Err(RuntimeDriverError::UnregisterFinalizationOutcomeUnknown {
                    reason: format!(
                        "session {session_id} no longer matches the exact generated finalization witness"
                    ),
                });
            }
            // The machine recorded this unregister's disposition when an
            // earlier attempt began it, and the final transition keeps it:
            // publish it to every observer of this coordinator.
            crate::stack_relief::box_in_own_frame(|| {
                self.publish_recorded_unregister_disposition(session_id, epoch_id, coordinator_id)
            })
            .await;
            // Pending finalization has already closed handle issuance and
            // retired every operation producer. Release M before the
            // idempotent store transaction; coordinator + pending witness
            // continue to reject every ordinary mutation. Retain L as the
            // physical-absence witness until durable finalization finishes.
            drop(gate_guard);
            let result = crate::stack_relief::box_in_own_frame(|| {
                self.finalize_unregistered_session(
                    Arc::clone(&driver_handle),
                    pending.durability_authority.clone(),
                    epoch_id,
                )
            })
            .await;
            if let Err(error) = result {
                // A prior atomic finalization may already have committed. Keep
                // the terminal generated projection and its exact retry
                // witness across every acknowledgement/retry failure so no
                // ordinary lifecycle write can overwrite durable terminal
                // truth.
                return Err(error);
            }
            return crate::stack_relief::box_in_own_frame(|| {
                self.compare_remove_finalized_unregister_entry(
                    session_id,
                    epoch_id,
                    &entry_incarnation,
                    &driver_handle,
                    coordinator_id,
                    &pending.committed_snapshot,
                    Some(&pending),
                    #[cfg(feature = "live")]
                    live_lifecycle_lease,
                )
            })
            .await
            .map(ControlFlow::Break);
        }

        // Fence prepared/creating actors before generated Draining becomes
        // visible. The same synchronous claim lock makes this linear with a
        // competing materialization commit.
        {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            if let Some(entry) = sessions.get(session_id) {
                let mut state = entry
                    .materialization_claim_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if state.current.is_some()
                    && matches!(
                        state.phase,
                        crate::RuntimeActorMaterializationClaimPhase::Prepared
                            | crate::RuntimeActorMaterializationClaimPhase::Staged
                            | crate::RuntimeActorMaterializationClaimPhase::ActorCreating
                            | crate::RuntimeActorMaterializationClaimPhase::ActorMaterializedPendingCommit
                    )
                {
                    state.phase = crate::RuntimeActorMaterializationClaimPhase::Aborting;
                }
            }
        }

        #[cfg(feature = "live")]
        let live_lease_slot = live_lifecycle_lease;
        #[cfg(not(feature = "live"))]
        let live_lease_slot = ();
Ok::<_, RuntimeDriverError>(ControlFlow::Continue((entry_incarnation, live_lease_slot, gate_guard, driver_handle, completions, publication_handle, post_stop_cleanup_attachment_id)))
})
.await?
{
ControlFlow::Continue(prelude) => prelude,
ControlFlow::Break(()) => return Ok(()),
};
        match crate::stack_relief::box_in_own_frame(|| async {
        // Phase 1: open the drain window. A concurrent second unregister whose
        // BeginUnregisterSession is rejected because the window is already open
        // is a benign already-in-progress observation, not an error. The
        // machine records whether teardown intent should retain the durable
        // runtime snapshot before the drain can advance lifecycle state.
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized beginning drain window");
        match crate::stack_relief::box_in_own_frame(|| {
            self.stage_begin_unregister_session_authority(session_id, UnregisterDisposition::STOP)
        })
        .await
        {
            Ok(staged) => {
                crate::stack_relief::box_in_own_frame(|| {
                    self.commit_session_dsl_transition(session_id, staged, "BeginUnregisterSession")
                })
                .await
                .map_err(RuntimeDriverError::Internal)?;
            }
            Err(reason) => {
                let already_draining =
                    crate::stack_relief::box_in_own_frame(|| self.session_dsl_state(session_id))
                        .await
                        .is_ok_and(|state| {
                            state.registration_phase
                                == crate::meerkat_machine::dsl::RegistrationPhase::Draining
                        });
                if already_draining {
                    tracing::debug!(
                        %session_id,
                        "BeginUnregisterSession rejected: drain already in progress; attempting final unregister retry only"
                    );
                } else {
                    return Err(crate::stack_relief::box_in_own_frame(|| {
                        self.classify_session_dsl_rejection(session_id, reason)
                    })
                    .await);
                }
            }
        }
        // The machine began this unregister, here or before this saga:
        // publish the disposition it recorded to every observer of this
        // coordinator.
        crate::stack_relief::box_in_own_frame(|| {
            self.publish_recorded_unregister_disposition(session_id, epoch_id, coordinator_id)
        })
        .await;
        // Also re-persist on an already-Draining retry. A prior live feedback
        // transition may have succeeded while its store write failed; this
        // closes that durability gap before any cleanup is attempted again.
        Self::persist_unregister_progress(&driver_handle, "begin or resume unregister teardown")
            .await?;

Ok::<_, RuntimeDriverError>(ControlFlow::Continue(()))
})
.await?
{
ControlFlow::Continue(()) => {}
ControlFlow::Break(()) => return Ok(()),
}
        let (
            loop_handle,
            loop_interrupt_handle,
            loop_interrupt_run_id,
            teardown_slot,
            peer_ingress_runtime,
            drain_handle,
            rotation_handle,
            teardown_observations,
        ) = match crate::stack_relief::box_in_own_frame(|| async {
            // Phase 2: discharge the runtime-loop-stop and comms-drain-abort
            // obligations, retaining both JoinHandles to await below. The live
            // interrupt handle is captured before `take_loop_join_handle` empties
            // the attachment slot, so the drain can hard-cancel an in-flight run
            // (see Phase 4).
            let (
                loop_handle,
                loop_interrupt_handle,
                loop_interrupt_run_id,
                teardown_slot,
                peer_ingress_runtime,
                drain_handle,
                rotation_slot,
                teardown_observations,
            ) = {
                let mut sessions =
                    crate::stack_relief::box_in_own_frame(|| self.sessions.write()).await;
                match sessions.get_mut(session_id) {
                    Some(entry) => {
                        let attachment = entry.take_runtime_loop_attachment();
                        let interrupt_handle = attachment
                            .as_ref()
                            .and_then(|attachment| attachment.interrupt_handle.clone())
                            .or_else(|| entry.interrupt_handle());
                        let interrupt_run_id = entry
                            .dsl_authority
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .state()
                            .current_run_id
                            .as_ref()
                            .and_then(
                                crate::meerkat_machine::dsl_authority::current_run_id_from_dsl,
                            );
                        let loop_handle = attachment.map(|attachment| attachment.loop_handle);
                        (
                            loop_handle,
                            interrupt_handle,
                            interrupt_run_id,
                            entry.runtime_loop_teardown.clone(),
                            // The runtime the session's drain serves,
                            // read before the abort empties the slot:
                            // the answers this teardown comes to owe
                            // are sent through it (before Phase 7).
                            entry.drain_slot.task_runtime(),
                            entry.drain_slot.abort_keeping_handle(),
                            Some(Arc::clone(&entry.supervisor_rotation_task)),
                            Arc::clone(&entry.unregister_teardown_observations),
                        )
                    }
                    None => {
                        return Ok(ControlFlow::Break(()));
                    }
                }
            };
            let rotation_handle = if let Some(slot) = rotation_slot {
                crate::stack_relief::box_in_own_frame(|| slot.abort_keeping_handle()).await
            } else {
                None
            };

            Ok::<_, RuntimeDriverError>(ControlFlow::Continue((
                loop_handle,
                loop_interrupt_handle,
                loop_interrupt_run_id,
                teardown_slot,
                peer_ingress_runtime,
                drain_handle,
                rotation_handle,
                teardown_observations,
            )))
        })
        .await?
        {
            ControlFlow::Continue(handles) => handles,
            ControlFlow::Break(()) => return Ok(()),
        };
        // The pass that sends the answers this teardown comes to owe for
        // peer inputs is the teardown's own from here. It is bound while the
        // teardown holds M, to this registration's machine and to the
        // runtime its drain served, and it runs once: before Phase 7 where
        // the teardown gets there, and as this owner drops where the
        // teardown fails or leaves earlier, so an unregister that failed
        // after its drain's sweep still sends what that sweep made owed.
        // The claim of each answer is judged by the session's durability
        // health, which refuses it where the sweep's commit did not land.
        let mut peer_end_answers = crate::stack_relief::box_in_own_frame(|| {
            self.owed_peer_end_answer_pass_through(session_id, peer_ingress_runtime)
        })
        .await;
        peer_end_answers.owe();
        match crate::stack_relief::box_in_own_frame(|| async {
        // Phase 3: drop the mutation gate so the in-flight run and the runtime
        // loop can re-acquire it to commit and exit. Phase 4: await quiescence.
        drop(gate_guard);
        #[cfg(feature = "live")]
        crate::stack_relief::box_in_own_frame(|| {
            self.prove_member_live_absence_while_lease_held(session_id, &live_lifecycle_lease)
        })
        .await
        .map_err(|error| RuntimeDriverError::Internal(error.to_string()))?;
        #[cfg(feature = "test-support")]
        self.run_unregister_drain_window_test_hold().await;
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized awaiting runtime-loop and comms-drain quiescence");
        // Track whether each producer concluded cleanly or had to be
        // force-aborted after its drain grace window. The feedback inputs
        // below carry this disposition so the machine records a forced
        // teardown honestly instead of laundering it as clean quiescence.
        if let Some(loop_handle) = loop_handle {
            // Dropping `wake_tx`/`effect_tx` (above) drives the loop through its
            // canonical `StopRuntimeExecutor` exit *once it returns to its
            // `select!`* — but a loop blocked inside `CoreExecutor::apply`
            // (mid `start_turn`) never observes the closed channel. Hard-cancel
            // the in-flight run so a well-behaved executor unwinds `apply` and
            // the loop reaches its clean stop/terminal-handoff exit promptly.
            // `None` cannot race a later executor entry here. Queue admission
            // requires Active while holding this registration's mutation gate,
            // whereas an already-admitted run may retain the broader
            // Active-or-Draining authority needed to commit and terminalize.
            // Thus BeginUnregisterSession either follows a published run ID or
            // makes every later queue-admission attempt fail closed.
            //
            // A graceful unregister that requeues suspends a durable session's
            // in-flight run instead: the turn is dropped at its next await as
            // a hard cancel drops it, but with no terminal and no closing
            // write, and the runtime loop marks the run resumable before the
            // stop classifies any input. The run's inputs then stay bound to
            // it, and the next start resumes it from its last committed
            // round. The saga asks only when the machine would admit the
            // suspension now; a run it would not, a surface that cannot
            // suspend, or a run that is no longer current, falls back to the
            // hard cancel.
            if let (Some(interrupt_handle), Some(expected_run_id)) =
                (loop_interrupt_handle, loop_interrupt_run_id)
            {
                let suspend_eligible = {
                    let driver = crate::stack_relief::box_in_own_frame(|| driver_handle.lock())
                        .await;
                    driver.suspension_admissible(&expected_run_id)
                };
                let suspended = suspend_eligible
                    && match crate::stack_relief::box_in_own_frame(|| {
                        crate::tokio::time::timeout(
                            UNREGISTER_INTERRUPT_DELIVERY_GRACE,
                            interrupt_handle.suspend_run_if_current(
                                &expected_run_id,
                                "runtime session unregistered for a requeue".to_string(),
                            ),
                        )
                    })
                    .await
                    {
                        Ok(Ok(suspended)) => suspended,
                        Ok(Err(error)) => {
                            tracing::debug!(
                                %session_id,
                                %error,
                                "in-flight run suspension during a requeue unregister returned an error; cancelling it instead"
                            );
                            false
                        }
                        Err(_elapsed) => {
                            // The suspension may still land; a hard cancel now
                            // would race it. The saga waits for the loop.
                            tracing::warn!(
                                %session_id,
                                "in-flight run suspension delivery exceeded its grace window; exact executor remains owned by the runtime loop"
                            );
                            true
                        }
                    };
                match crate::stack_relief::box_in_own_frame(|| {
                    crate::tokio::time::timeout(
                        UNREGISTER_INTERRUPT_DELIVERY_GRACE,
                        async {
                            if suspended {
                                return Ok(true);
                            }
                            interrupt_handle
                                .hard_cancel_run_if_current(
                                    &expected_run_id,
                                    "runtime session unregistered".to_string(),
                                )
                                .await
                        },
                    )
                })
                .await
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => {
                        tracing::debug!(
                            %session_id,
                            %error,
                            "in-flight run hard-cancel during unregister drain returned an error (benign if no run was active)"
                        );
                    }
                    Err(_elapsed) => {
                        tracing::warn!(
                            %session_id,
                            "in-flight run hard-cancel delivery exceeded its grace window; exact executor remains owned by the runtime loop"
                        );
                    }
                }
            }

            // The owned saga may wait indefinitely for a genuinely blocked
            // executor, but no caller future owns this wait. Aborting the loop
            // would drop the exact executor and make required external cleanup
            // impossible to retry, so machine-owned Draining truth is retained
            // until the loop actually hands the executor off.
            // Waiting forever is the deliberate choice above; waiting SILENTLY
            // is not. A stalled handoff previously surfaced only as an
            // anonymous four-minute CI shard death. Re-arm a report every
            // interval so the stall is attributable while the wait stays
            // unbounded. `timeout` drops only the `&mut` borrow of the handle on
            // elapse, never the task, so this cannot abort the runtime loop.
            #[cfg(not(test))]
            const HANDOFF_REPORT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
            #[cfg(test)]
            const HANDOFF_REPORT_INTERVAL: std::time::Duration =
                std::time::Duration::from_millis(50);
            let handoff_wait_started = meerkat_core::time_compat::Instant::now();
            let mut loop_handle = loop_handle;
            let loop_join_result = loop {
                match crate::stack_relief::box_in_own_frame(|| {
                    crate::tokio::time::timeout(HANDOFF_REPORT_INTERVAL, &mut loop_handle)
                })
                .await
                {
                    Ok(join_result) => break join_result,
                    Err(_elapsed) => {
                        let reports = teardown_observations
                            .runtime_loop_handoff_wait_reports
                            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
                            + 1;
                        tracing::warn!(
                            %session_id,
                            reports,
                            waited_ms = handoff_wait_started.elapsed().as_millis(),
                            "unregister is still waiting for the runtime loop to hand off the exact executor"
                        );
                    }
                }
            };
            match loop_join_result {
                Ok(()) => {}
                Err(join_error) => {
                    teardown_observations
                        .runtime_loop_forced_abort
                        .store(true, std::sync::atomic::Ordering::Release);
                    tracing::warn!(
                        %session_id,
                        error = %join_error,
                        "runtime loop task ended abnormally during unregister drain"
                    );
                }
            }
        }
        if let Some(drain_handle) = drain_handle {
            // The comms drain task was already aborted via
            // `abort_keeping_handle()` above; await its quiescence, but BOUND
            // the wait exactly like the runtime-loop handle. An external member
            // (e.g. a TCP transport drain) whose task is parked in an operation
            // that does not observe the cooperative abort promptly would
            // otherwise wedge teardown forever on an unbounded `.await`
            // (regression: `external_tcp_production_drain` hung past 900s). The
            // grace is far above any realistic cancel latency; on elapse we
            // abort the handle and proceed — the task is already aborted and
            // will unwind, and teardown must not stall on it.
            const COMMS_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(2);
            let drain_abort = drain_handle.abort_handle();
            match crate::stack_relief::box_in_own_frame(|| {
                crate::tokio::time::timeout(COMMS_DRAIN_GRACE, drain_handle)
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(join_error)) if join_error.is_cancelled() => {}
                Ok(Err(join_error)) => {
                    teardown_observations
                        .comms_drain_forced_abort
                        .store(true, std::sync::atomic::Ordering::Release);
                    tracing::warn!(
                        %session_id,
                        error = %join_error,
                        "comms drain task ended abnormally during unregister drain"
                    );
                }
                Err(_elapsed) => {
                    drain_abort.abort();
                    teardown_observations
                        .comms_drain_forced_abort
                        .store(true, std::sync::atomic::Ordering::Release);
                    tracing::warn!(
                        %session_id,
                        "comms drain task did not quiesce within the unregister drain grace window; abandoning the already-aborted drain task so teardown cannot stall"
                    );
                }
            }
        }
        if let Some(rotation_handle) = rotation_handle {
            match crate::stack_relief::box_in_own_frame(|| rotation_handle).await {
                Ok(()) => {}
                Err(join_error) if join_error.is_cancelled() => {}
                Err(join_error) => {
                    tracing::warn!(
                        %session_id,
                        error = %join_error,
                        "supervisor rotation worker ended abnormally during unregister drain"
                    );
                }
            }
        }

        if let Some(teardown_slot) = teardown_slot.as_ref() {
            crate::stack_relief::box_in_own_frame(|| teardown_slot.wait_until_published()).await;
        }

        // Commit each producer disposition immediately after it becomes
        // known. These generated feedback fields are the durable resume
        // authority; later cleanup/store failures must not force a retry to
        // reconstruct outcomes from missing JoinHandles.
        #[cfg(feature = "live")]
        let Some(pre_cleanup_gate) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(
                session_id,
                &entry_incarnation,
                &live_lifecycle_lease,
            )
        })
        .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        #[cfg(not(feature = "live"))]
        let Some(pre_cleanup_gate) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(session_id, &entry_incarnation)
        })
        .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        let pre_cleanup_state = crate::stack_relief::box_in_own_frame(|| self.session_dsl_state(session_id)).await.map_err(|reason| {
            RuntimeDriverError::Internal(format!(
                "unregister producer-feedback authority unavailable for session {session_id}: {reason}"
            ))
        })?;
        let producer_feedback = [
            pre_cleanup_state
                .unregister_runtime_loop_drain_pending
                .then(|| {
                    (
                        crate::meerkat_machine::dsl::MeerkatMachineInput::RuntimeLoopStoppedForUnregister {
                            session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                            forced_abort: teardown_observations
                                .runtime_loop_forced_abort
                                .load(std::sync::atomic::Ordering::Acquire),
                        },
                        "RuntimeLoopStoppedForUnregister",
                        "unregister runtime-loop disposition",
                    )
                }),
            pre_cleanup_state
                .unregister_comms_drain_exit_pending
                .then(|| {
                    (
                        crate::meerkat_machine::dsl::MeerkatMachineInput::CommsDrainExitedForUnregister {
                            session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                            forced_abort: teardown_observations
                                .comms_drain_forced_abort
                                .load(std::sync::atomic::Ordering::Acquire),
                        },
                        "CommsDrainExitedForUnregister",
                        "unregister comms-drain disposition",
                    )
                }),
        ];
        for feedback in producer_feedback.into_iter().flatten() {
            let (input, context, persistence_context) = feedback;
            let staged = crate::stack_relief::box_in_own_frame(|| {
                self.stage_session_dsl_transition(session_id, input, context)
            })
            .await
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
            crate::stack_relief::box_in_own_frame(|| {
                self.commit_session_dsl_transition(session_id, staged, context)
            })
            .await
            .map_err(RuntimeDriverError::Internal)?;
            crate::stack_relief::box_in_own_frame(|| {
                Self::persist_unregister_progress(&driver_handle, persistence_context)
            })
            .await?;
        }
        Self::persist_unregister_progress(
            &driver_handle,
            "unregister producer dispositions reconciled",
        )
        .await?;
        drop(pre_cleanup_gate);

        // Canonical stop terminalization must succeed before any surface-owned
        // cleanup can discard live session material. The call is idempotent for
        // an already-Stopped driver and repairs a loop-local terminalization
        // failure before cleanup is retried.
        match teardown_slot {
            Some(_) => {
                crate::stack_relief::box_in_own_frame(|| {
                    self.join_or_start_runtime_stop_cleanup(
                        session_id,
                        RuntimeStopCleanupCaller::ExplicitUnregister,
                        None,
                        None,
                    )
                })
                .await?;
            }
            None => {
                // Storeless registrations and cold-recovered Draining epochs
                // have no live executor in this process. They still require
                // canonical runtime terminalization, but there is no external
                // cleanup object to fabricate or skip.
                // The detached stop transaction tells the inputs it
                // terminalized once it released the driver.
                let _guard = crate::stack_relief::box_in_own_frame(|| {
                    crate::control_plane::terminalize_async_stop_announcing(
                        &driver_handle,
                        Some(&completions),
                        publication_handle,
                        None,
                        self.runless_terminal_announcement(),
                    )
                })
                .await?;
            }
        }

Ok::<_, RuntimeDriverError>(ControlFlow::Continue(()))
})
.await?
{
ControlFlow::Continue(()) => {}
ControlFlow::Break(()) => return Ok(()),
}
        let (_gate_guard, unregister_state) = match crate::stack_relief::box_in_own_frame(|| async {
        // Phase 5: re-acquire the gate. If the session vanished while the gate
        // was released (e.g. a racing teardown), the drain already completed
        // elsewhere — nothing left to commit.
        #[cfg(feature = "live")]
        let Some(_gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(
                session_id,
                &entry_incarnation,
                &live_lifecycle_lease,
            )
        })
        .await?
        else {
            tracing::debug!(
                %session_id,
                "session removed by a concurrent teardown during unregister drain (benign)"
            );
            return Ok(ControlFlow::Break(()));
        };
        #[cfg(not(feature = "live"))]
        let Some(_gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(session_id, &entry_incarnation)
        })
        .await?
        else {
            tracing::debug!(
                %session_id,
                "session removed by a concurrent teardown during unregister drain (benign)"
            );
            return Ok(ControlFlow::Break(()));
        };
        {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(ControlFlow::Break(()));
            };
            if &entry.epoch_id != epoch_id {
                return Ok(ControlFlow::Break(()));
            }
        }
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized re-acquired mutation gate after drain");

        let unregister_state = crate::stack_relief::box_in_own_frame(|| {
            self.session_dsl_state(session_id)
        })
        .await
        .map_err(|reason| {
            RuntimeDriverError::Internal(format!(
                "unregister obligation authority unavailable for session {session_id}: {reason}"
            ))
        })?;

        // Canonical terminalization above durably publishes every semantic
        // runtime-termination recipient before resolving its waiter bundle.
        // Anything left in the registry is therefore orphaned plumbing, not a
        // second public terminal that unregister may fabricate.
        if unregister_state.unregister_completion_waiter_drain_pending {
            // An input the stop kept queued is not failed: the terminalization
            // answered its waiters, and one still found here gets the same
            // requeued answer, never the unregistered failure.
            let requeued = crate::stack_relief::box_in_own_frame(|| driver_handle.lock())
                .await
                .stop_requeued_inputs();
            let late = crate::stack_relief::box_in_own_frame(|| completions.lock())
                .await
                .drain_unregistered_waiters(requeued);
            debug_assert_eq!(
                late, 0,
                "the stop terminalization answers every requeued input's waiters"
            );
        }

Ok::<_, RuntimeDriverError>(ControlFlow::Continue((_gate_guard, unregister_state)))
})
.await?
{
ControlFlow::Continue(reacquired) => reacquired,
ControlFlow::Break(()) => return Ok(()),
};
        let ops_lifecycle = match crate::stack_relief::box_in_own_frame(|| async {
        // Phase 6: fire the three feedback inputs to close the obligations.
        // Each runtime-loop / comms-drain input carries whether that producer
        // quiesced cleanly or had to be force-aborted after its grace window,
        // so the machine records the real teardown disposition.
        let runtime_loop_forced_abort = teardown_observations
            .runtime_loop_forced_abort
            .load(std::sync::atomic::Ordering::Acquire);
        let comms_drain_forced_abort = teardown_observations
            .comms_drain_forced_abort
            .load(std::sync::atomic::Ordering::Acquire);
        let mut obligation_feedback = Vec::new();
        if unregister_state.unregister_runtime_loop_drain_pending {
            obligation_feedback.push((
                crate::meerkat_machine::dsl::MeerkatMachineInput::RuntimeLoopStoppedForUnregister {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                    forced_abort: runtime_loop_forced_abort,
                },
                "RuntimeLoopStoppedForUnregister",
            ));
        }
        if unregister_state.unregister_comms_drain_exit_pending {
            obligation_feedback.push((
                crate::meerkat_machine::dsl::MeerkatMachineInput::CommsDrainExitedForUnregister {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                    forced_abort: comms_drain_forced_abort,
                },
                "CommsDrainExitedForUnregister",
            ));
        }
        if unregister_state.unregister_completion_waiter_drain_pending {
            obligation_feedback.push((
                crate::meerkat_machine::dsl::MeerkatMachineInput::CompletionWaitersResolvedForUnregister {
                    session_id: crate::meerkat_machine::dsl::SessionId::from_domain(session_id),
                },
                "CompletionWaitersResolvedForUnregister",
            ));
        }
        for (input, context) in obligation_feedback {
            let staged = match crate::stack_relief::box_in_own_frame(|| {
                self.stage_session_dsl_transition(session_id, input, context)
            })
            .await
            {
                Ok(staged) => staged,
                Err(reason) => return Err(RuntimeDriverError::ValidationFailed { reason }),
            };
            crate::stack_relief::box_in_own_frame(|| {
                self.commit_session_dsl_transition(session_id, staged, context)
            })
            .await
            .map_err(RuntimeDriverError::Internal)?;
        }
        Self::persist_unregister_progress(
            &driver_handle,
            "unregister completion-waiter disposition reconciled",
        )
        .await?;

        // Surface cleanup acquires the persistent turn-finalization boundary
        // before its recovery gate. The absent-entry transaction was released
        // once Draining became durable; release mutation authority too before
        // crossing that seam. The retained live/lifecycle lease prevents live
        // rematerialization, while archive/retire reject this coordinator
        // under the registration transaction before attempting that lease.
        //
        // A non-machine-managed executor has no attachment-local cleanup ID:
        // its exact cleanup is owned solely by RuntimeLoopTeardownSlot above.
        // Machine-managed attachments retain a cloneable service handle here;
        // the teardown slot owns only their machine-unregister decorator, so
        // the attachment-local gate/complete bit makes this call exactly once.
        drop(_gate_guard);
        let post_stop_cleanup_result = match post_stop_cleanup_attachment_id {
            Some(attachment_id) => {
                crate::stack_relief::box_in_own_frame(|| {
                    self.complete_post_stop_cleanup_if_needed(session_id, attachment_id, false)
                })
                .await
            }
            None => Ok(()),
        };
        #[cfg(feature = "live")]
        let Some(finalization_gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(
                session_id,
                &entry_incarnation,
                &live_lifecycle_lease,
            )
        })
        .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        #[cfg(not(feature = "live"))]
        let Some(finalization_gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(session_id, &entry_incarnation)
        })
        .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(ControlFlow::Break(()));
            };
            if &entry.epoch_id != epoch_id
                || !Arc::ptr_eq(&entry.driver, &driver_handle)
                || !Arc::ptr_eq(&entry.ops_lifecycle, &entry_incarnation.ops_lifecycle)
                || !entry
                    .unregister_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| {
                        coordinator.epoch_id == *epoch_id
                            && coordinator.coordinator_id == coordinator_id
                    })
                || entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .state()
                    .registration_phase
                    != crate::meerkat_machine::dsl::RegistrationPhase::Draining
            {
                return Ok(ControlFlow::Break(()));
            }
        }
        // Keep the generated Draining retry anchor and the exact cloneable
        // cleanup authority on failure. The next owned unregister saga retries
        // this handle before it can retire ops or commit final Unregister.
        post_stop_cleanup_result?;

        // Quiesce the remaining session-scoped operation producers before
        // final lifecycle deletion. Runtime-loop and comms producers are
        // already stopped above; this generated terminalization closes every
        // live op under the registry's writers' turn, waits for each
        // transition's snapshot to be durable, then drops the registry's
        // persistence sender. Only after the owned worker joins can the
        // store tombstone this exact epoch without a late detached callback
        // resurrecting it.
        let ops_lifecycle = {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            let entry = sessions.get(session_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "session disappeared before ops lifecycle quiescence: {session_id}"
                ))
            })?;
            if &entry.epoch_id != epoch_id
                || !Arc::ptr_eq(&entry.driver, &driver_handle)
                || !Arc::ptr_eq(&entry.ops_lifecycle, &entry_incarnation.ops_lifecycle)
                || !entry
                    .unregister_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| {
                        coordinator.epoch_id == *epoch_id
                            && coordinator.coordinator_id == coordinator_id
                    })
                || entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .state()
                    .registration_phase
                    != crate::meerkat_machine::dsl::RegistrationPhase::Draining
            {
                return Ok(ControlFlow::Break(()));
            }
            Arc::clone(&entry_incarnation.ops_lifecycle)
        };
        // Registry retirement waits on its thread for persistence
        // acknowledgements, holding the registry's writers' turn (not its
        // state, which readers keep reading). M is only the capture fence:
        // release it before that work, while the exact coordinator, Draining
        // state, and retained live lease continue to reject replacement and
        // rematerialization.
        drop(finalization_gate_guard);
        crate::stack_relief::box_in_own_frame(|| {
            retire_ops_lifecycle_owner_for_unregister(
                Arc::clone(&ops_lifecycle),
                "runtime session unregistered".into(),
            )
        })
        .await?;

        #[cfg(feature = "live")]
        let Some((mut sessions, persistence_gate_guard)) =
            crate::stack_relief::box_in_own_frame(|| {
                self.lock_exact_unregister_sessions_for_write(
                    session_id,
                    &entry_incarnation,
                    &live_lifecycle_lease,
                )
            })
            .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        #[cfg(not(feature = "live"))]
        let Some((mut sessions, persistence_gate_guard)) =
            crate::stack_relief::box_in_own_frame(|| {
                self.lock_exact_unregister_sessions_for_write(session_id, &entry_incarnation)
            })
            .await?
        else {
            return Ok(ControlFlow::Break(()));
        };
        let Some(entry) = sessions.get_mut(session_id) else {
            return Ok(ControlFlow::Break(()));
        };
        if &entry.epoch_id != epoch_id
            || !Arc::ptr_eq(&entry.driver, &driver_handle)
            || !Arc::ptr_eq(&entry.ops_lifecycle, &ops_lifecycle)
            || !entry
                .unregister_coordinator
                .as_ref()
                .is_some_and(|coordinator| {
                    coordinator.epoch_id == *epoch_id
                        && coordinator.coordinator_id == coordinator_id
                })
            || entry
                .dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .state()
                .registration_phase
                != crate::meerkat_machine::dsl::RegistrationPhase::Draining
        {
            return Ok(ControlFlow::Break(()));
        }
        let persistence_worker = entry.ops_lifecycle_persistence_worker.take();
        drop(sessions);
        drop(persistence_gate_guard);
        // The retired registry has closed its persistence producer. Release M
        // before joining the backend worker. L remains held as the physical-
        // absence witness until durable finalization finishes.
        if let Some(persistence_worker) = persistence_worker {
            crate::stack_relief::box_in_own_frame(|| {
                join_ops_lifecycle_persistence_worker(persistence_worker)
            })
            .await?;
        }

Ok::<_, RuntimeDriverError>(ControlFlow::Continue(ops_lifecycle))
})
.await?
{
ControlFlow::Continue(ops_lifecycle) => ops_lifecycle,
ControlFlow::Break(()) => return Ok(()),
};
        // The drain abandoned what was still queued. Staging the final
        // transition closes the session's handles, so the answers the
        // machine owes for peer inputs this teardown ended unfinished
        // are sent now, bounded, while a claim can still be applied.
        crate::stack_relief::box_in_own_frame(|| peer_end_answers.release()).await;
        crate::stack_relief::box_in_own_frame(|| async {
        // Phase 7: stage + commit the final UnregisterSession.
        #[cfg(feature = "live")]
        let Some(final_stage_gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(
                session_id,
                &entry_incarnation,
                &live_lifecycle_lease,
            )
        })
        .await?
        else {
            return Ok(());
        };
        #[cfg(not(feature = "live"))]
        let Some(final_stage_gate_guard) = crate::stack_relief::box_in_own_frame(|| {
            self.lock_exact_unregister_mutation_gate(session_id, &entry_incarnation)
        })
        .await?
        else {
            return Ok(());
        };
        {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(());
            };
            if &entry.epoch_id != epoch_id
                || !Arc::ptr_eq(&entry.driver, &driver_handle)
                || !Arc::ptr_eq(&entry.ops_lifecycle, &ops_lifecycle)
                || entry.pending_unregister_finalization.is_some()
                || entry.ops_lifecycle_persistence_worker.is_some()
                || !entry
                    .unregister_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| {
                        coordinator.epoch_id == *epoch_id
                            && coordinator.coordinator_id == coordinator_id
                    })
                || entry
                    .dsl_authority
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .state()
                    .registration_phase
                    != crate::meerkat_machine::dsl::RegistrationPhase::Draining
            {
                return Ok(());
            }
        }
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized staging unregister");
        let (staged, durability_authority) = crate::stack_relief::box_in_own_frame(|| {
            self.stage_unregister_session_authority(session_id)
        })
        .await?;
        let expected_terminal_snapshot = staged.committed_snapshot.clone();
        // The final unregister publishes the released registration to the
        // owning mob (`RuntimeRegistrationReleased`). That is a post-commit
        // fact, never rolled back: it is held here, the staged commit below
        // dispatches nothing, and it is sent only after the exact entry was
        // removed, so a finalization that fails and restores Draining has told
        // the mob nothing.
        let registration_release_signals = staged.registration_release_signals();
        if staged.has_routed_signal_effect_besides_registration_release() {
            // Besides the release, the final unregister has no cross-machine
            // seam signal. Its dispatch-failure recovery may therefore restore
            // the local Draining retry anchor. If the generated contract ever
            // adds another routed effect, fail before dispatch and restore the
            // staged local state; that future contract needs a non-rollback
            // delivery saga, as the release has.
            let previous_snapshot = staged.previous_snapshot.clone();
            crate::stack_relief::box_in_own_frame(|| {
                self.restore_session_dsl_state(session_id, previous_snapshot)
            })
            .await;
            if let Some(entry) = crate::stack_relief::box_in_own_frame(|| self.sessions.write())
                .await
                .get_mut(session_id)
            {
                entry.pending_unregister_finalization = None;
            }
            return Err(RuntimeDriverError::Internal(format!(
                "final unregister for session {session_id} unexpectedly emitted a routed seam signal; refusing rollback-unsafe dispatch"
            )));
        }
        let unregister_rollback_snapshot = staged.previous_snapshot.clone();
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized committing unregister");
        if let Err(error) = crate::stack_relief::box_in_own_frame(|| {
            self.commit_session_dsl_transition(session_id, staged, "UnregisterSession")
        })
        .await
        {
            crate::stack_relief::box_in_own_frame(
                || // Safe only because every routed effect but the held release
            // was rejected above before dispatch, and the release is sent only
            // after the entry's removal. No cross-machine observer can have
            // seen this final transition while local authority is restored.
            self.restore_session_dsl_state(session_id, unregister_rollback_snapshot.clone()),
            )
            .await;
            let rollback_result = crate::stack_relief::box_in_own_frame(|| {
                Self::persist_unregister_progress(
                    &driver_handle,
                    "unregister effect-dispatch rollback",
                )
            })
            .await;
            if let Some(entry) = crate::stack_relief::box_in_own_frame(|| self.sessions.write())
                .await
                .get_mut(session_id)
            {
                entry.pending_unregister_finalization = None;
            }
            return match rollback_result {
                Ok(()) => Err(RuntimeDriverError::Internal(error)),
                Err(rollback_error) => Err(RuntimeDriverError::Internal(format!(
                    "{error}; additionally failed to persist unregister effect-dispatch rollback: {rollback_error}"
                ))),
            };
        }
        let (expected_pending_finalization, registration_release_dispatcher) = {
            let sessions = crate::stack_relief::box_in_own_frame(|| self.sessions.read()).await;
            let entry = sessions.get(session_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "session disappeared after final unregister commit: {session_id}"
                ))
            })?;
            if &entry.epoch_id != epoch_id
                || !Arc::ptr_eq(&entry.driver, &driver_handle)
                || !entry
                    .unregister_coordinator
                    .as_ref()
                    .is_some_and(|coordinator| {
                        coordinator.epoch_id == *epoch_id
                            && coordinator.coordinator_id == coordinator_id
                    })
            {
                return Ok(());
            }
            (
                entry.pending_unregister_finalization.clone(),
                entry.composition_signal_dispatcher.clone(),
            )
        };
        if self.store.is_some() && expected_pending_finalization.is_none() {
            return Err(RuntimeDriverError::Internal(format!(
                "persistent final unregister for session {session_id} lost its exact finalization witness"
            )));
        }
        // Pending/terminal generated truth now rejects every ordinary
        // mutation. Release M before the atomic store transaction; the final
        // exact-L -> sessions.write() -> try(T) -> try(M) section below is
        // only the compare-remove commit point. Retain L through the store
        // operation so physical absence remains stable.
        drop(final_stage_gate_guard);
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized committed unregister");
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized finalizing durable unregister");
        let finalization_result = crate::stack_relief::box_in_own_frame(|| {
            self.finalize_unregister_durability_transaction(
                Arc::clone(&driver_handle),
                durability_authority,
                epoch_id,
            )
        })
        .await;
        if let Err(error) = finalization_result {
            if !matches!(
                &error,
                RuntimeDriverError::UnregisterFinalizationOutcomeUnknown { .. }
            ) {
                let rollback_restored = {
                    // The final UnregisterSession is staged: the rollback
                    // waits for the gate until it is free (see
                    // `UnregisterGateWait::UntilFree`).
                    #[cfg(feature = "live")]
                    let locked = crate::stack_relief::box_in_own_frame(|| {
                        self.lock_staged_unregister_sessions_for_write(
                            session_id,
                            &entry_incarnation,
                            &live_lifecycle_lease,
                        )
                    })
                    .await;
                    #[cfg(not(feature = "live"))]
                    let locked = crate::stack_relief::box_in_own_frame(|| {
                        self.lock_staged_unregister_sessions_for_write(
                            session_id,
                            &entry_incarnation,
                        )
                    })
                    .await;
                    if let Ok(Some((mut sessions, clear_gate))) = locked {
                        if let Some(entry) = sessions.get_mut(session_id)
                            && &entry.epoch_id == epoch_id
                            && Arc::ptr_eq(&entry.driver, &driver_handle)
                            && entry
                                .unregister_coordinator
                                .as_ref()
                                .is_some_and(|coordinator| {
                                    coordinator.epoch_id == *epoch_id
                                        && coordinator.coordinator_id == coordinator_id
                                })
                            && pending_unregister_finalization_matches(
                                entry.pending_unregister_finalization.as_ref(),
                                expected_pending_finalization.as_ref(),
                            )
                            && entry
                                .dsl_authority
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .snapshot()
                                .state()
                                == expected_terminal_snapshot.state()
                        {
                            Self::restore_dsl_authority_snapshot(
                                &entry.dsl_authority,
                                &entry.quiescence,
                                unregister_rollback_snapshot.clone(),
                            );
                            entry.pending_unregister_finalization = None;
                            entry.sync_control_projection_from_dsl_authority();
                            drop(sessions);
                            drop(clear_gate);
                            true
                        } else {
                            drop(sessions);
                            drop(clear_gate);
                            false
                        }
                    } else {
                        false
                    }
                };
                if !rollback_restored {
                    return Err(RuntimeDriverError::UnregisterFinalizationOutcomeUnknown {
                        reason: format!(
                            "session {session_id} changed before a definite unregister finalization failure could restore its exact Draining witness: {error}"
                        ),
                    });
                }
                let rollback_result = {
                    let mut driver =
                        crate::stack_relief::box_in_own_frame(|| driver_handle.lock()).await;
                    crate::stack_relief::box_in_own_frame(|| {
                        driver.persist_recovery_machine_lifecycle("unregister rollback")
                    })
                    .await
                };
                return match rollback_result {
                    Ok(()) => Err(error),
                    Err(rollback_error) => Err(RuntimeDriverError::Internal(format!(
                        "{error}; additionally failed to persist unregister rollback: {rollback_error}"
                    ))),
                };
            }
            return Err(error);
        }
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized removing entry");
        #[cfg(test)]
        crate::stack_relief::box_in_own_frame(|| {
            self.run_before_finalized_unregister_removal_test_hook(session_id)
        })
        .await;
        crate::stack_relief::box_in_own_frame(|| {
            self.compare_remove_finalized_unregister_entry(
                session_id,
                epoch_id,
                &entry_incarnation,
                &driver_handle,
                coordinator_id,
                &expected_terminal_snapshot,
                expected_pending_finalization.as_ref(),
                #[cfg(feature = "live")]
                live_lifecycle_lease,
            )
        })
        .await?;
        // The registration is gone; tell the owning mob, once. A failed
        // send is not rolled back: the mob's member stays Live with nothing
        // materialized until its next delivery observes the loss (the
        // machine's counted drift arm), and a stale release is a no-op there.
        if let Some(dispatcher) = registration_release_dispatcher.as_ref() {
            for signal in registration_release_signals {
                if let Err(error) = crate::stack_relief::box_in_own_frame(|| {
                    composition::dispatch_routed_signal(dispatcher, signal)
                })
                .await
                {
                    tracing::warn!(
                        %session_id,
                        %error,
                        "the released registration did not reach its mob"
                    );
                }
            }
        }
        tracing::info!(%session_id, "MeerkatMachine::unregister_session_inner_locked_authorized complete");
Ok::<(), RuntimeDriverError>(())
})
.await
    }

    #[cfg(feature = "live")]
    async fn lock_exact_unregister_mutation_gate(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        live_lifecycle_lease: &crate::member_live::MemberLiveLifecycleLease,
    ) -> Result<Option<crate::tokio::sync::OwnedMutexGuard<()>>, RuntimeDriverError> {
        if !live_lifecycle_lease.matches_gate(&entry_incarnation.live_lifecycle_gate) {
            return Ok(None);
        }
        self.lock_exact_unregister_mutation_gate_inner(session_id, entry_incarnation)
            .await
    }

    #[cfg(not(feature = "live"))]
    async fn lock_exact_unregister_mutation_gate(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
    ) -> Result<Option<crate::tokio::sync::OwnedMutexGuard<()>>, RuntimeDriverError> {
        self.lock_exact_unregister_mutation_gate_inner(session_id, entry_incarnation)
            .await
    }

    /// Take an unregister saga's exact mutation gate, waiting as `wait`
    /// says. A free gate is taken first, so a degraded session whose gate
    /// nobody holds is still unregistered.
    async fn wait_for_unregister_mutation_gate(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        wait: UnregisterGateWait,
    ) -> Result<crate::tokio::sync::OwnedMutexGuard<()>, RuntimeDriverError> {
        match wait {
            UnregisterGateWait::EndsOnDegradation => self
                .lock_live_session_mutation_gate(session_id, &entry_incarnation.mutation_gate)
                .await
                .map_err(|required| RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: format!(
                        "unregister cannot take the mutation gate of a durability-degraded session; \
                         reload it first: {required}"
                    ),
                }),
            UnregisterGateWait::UntilFree => Ok(entry_incarnation
                .mutation_gate
                .lock_settled(SettledGateWait::StagedUnregister)
                .await),
        }
    }

    /// The saga's exact mutation gate before its durable finalization: `None`
    /// once the entry is no longer this saga's incarnation, typed
    /// `RecoveryRepairBlocked` once the session degrades while another holder
    /// keeps the gate.
    async fn lock_exact_unregister_mutation_gate_inner(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
    ) -> Result<Option<crate::tokio::sync::OwnedMutexGuard<()>>, RuntimeDriverError> {
        loop {
            let guard = self
                .wait_for_unregister_mutation_gate(
                    session_id,
                    entry_incarnation,
                    UnregisterGateWait::EndsOnDegradation,
                )
                .await?;
            let sessions = match self.sessions.try_read() {
                Ok(sessions) => sessions,
                Err(_) => {
                    drop(guard);
                    crate::tokio::task::yield_now().await;
                    continue;
                }
            };
            let Some(entry) = sessions.get(session_id) else {
                return Ok(None);
            };
            if entry_incarnation.matches(entry) {
                return Ok(Some(guard));
            }
            return Ok(None);
        }
    }

    /// The sessions writer plus the exact mutation gate, for a saga step
    /// before its durable finalization (see [`UnregisterGateWait`]).
    #[cfg(feature = "live")]
    async fn lock_exact_unregister_sessions_for_write(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        live_lifecycle_lease: &crate::member_live::MemberLiveLifecycleLease,
    ) -> Result<
        Option<(
            crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
            crate::tokio::sync::OwnedMutexGuard<()>,
        )>,
        RuntimeDriverError,
    > {
        if !live_lifecycle_lease.matches_gate(&entry_incarnation.live_lifecycle_gate) {
            return Ok(None);
        }
        self.lock_exact_unregister_sessions_for_write_inner(
            session_id,
            entry_incarnation,
            UnregisterGateWait::EndsOnDegradation,
        )
        .await
    }

    /// The sessions writer plus the exact mutation gate, for a saga step
    /// before its durable finalization (see [`UnregisterGateWait`]).
    #[cfg(not(feature = "live"))]
    async fn lock_exact_unregister_sessions_for_write(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
    ) -> Result<
        Option<(
            crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
            crate::tokio::sync::OwnedMutexGuard<()>,
        )>,
        RuntimeDriverError,
    > {
        self.lock_exact_unregister_sessions_for_write_inner(
            session_id,
            entry_incarnation,
            UnregisterGateWait::EndsOnDegradation,
        )
        .await
    }

    /// The sessions writer plus the exact mutation gate once the final
    /// `UnregisterSession` is staged: the saga waits for the gate as long as
    /// it takes (see [`UnregisterGateWait`]).
    #[cfg(feature = "live")]
    async fn lock_staged_unregister_sessions_for_write(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        live_lifecycle_lease: &crate::member_live::MemberLiveLifecycleLease,
    ) -> Result<
        Option<(
            crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
            crate::tokio::sync::OwnedMutexGuard<()>,
        )>,
        RuntimeDriverError,
    > {
        if !live_lifecycle_lease.matches_gate(&entry_incarnation.live_lifecycle_gate) {
            return Ok(None);
        }
        self.lock_exact_unregister_sessions_for_write_inner(
            session_id,
            entry_incarnation,
            UnregisterGateWait::UntilFree,
        )
        .await
    }

    /// The sessions writer plus the exact mutation gate once the final
    /// `UnregisterSession` is staged: the saga waits for the gate as long as
    /// it takes (see [`UnregisterGateWait`]).
    #[cfg(not(feature = "live"))]
    async fn lock_staged_unregister_sessions_for_write(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
    ) -> Result<
        Option<(
            crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
            crate::tokio::sync::OwnedMutexGuard<()>,
        )>,
        RuntimeDriverError,
    > {
        self.lock_exact_unregister_sessions_for_write_inner(
            session_id,
            entry_incarnation,
            UnregisterGateWait::UntilFree,
        )
        .await
    }

    async fn lock_exact_unregister_sessions_for_write_inner(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        wait: UnregisterGateWait,
    ) -> Result<
        Option<(
            crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
            crate::tokio::sync::OwnedMutexGuard<()>,
        )>,
        RuntimeDriverError,
    > {
        loop {
            // Join the fair writer queue without retaining M. Once the map is
            // exclusively held, M is acquired only if immediately available.
            let sessions = self.sessions.write().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(None);
            };
            if !entry_incarnation.matches(entry) {
                return Ok(None);
            }
            match entry_incarnation.mutation_gate.try_lock() {
                Ok(mutation_guard) => return Ok(Some((sessions, mutation_guard))),
                Err(_) => {
                    drop(sessions);
                    let mutation_guard = self
                        .wait_for_unregister_mutation_gate(session_id, entry_incarnation, wait)
                        .await?;
                    drop(mutation_guard);
                }
            }
        }
    }

    #[cfg(feature = "live")]
    async fn lock_finalized_unregister_removal_fences(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        live_lifecycle_lease: &crate::member_live::MemberLiveLifecycleLease,
    ) -> Option<(
        crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
        crate::tokio::sync::OwnedMutexGuard<()>,
        crate::tokio::sync::OwnedMutexGuard<()>,
    )> {
        if !live_lifecycle_lease.matches_gate(&entry_incarnation.live_lifecycle_gate) {
            return None;
        }
        self.lock_finalized_unregister_removal_fences_inner(session_id, entry_incarnation)
            .await
    }

    #[cfg(not(feature = "live"))]
    async fn lock_finalized_unregister_removal_fences(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
    ) -> Option<(
        crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
        crate::tokio::sync::OwnedMutexGuard<()>,
        crate::tokio::sync::OwnedMutexGuard<()>,
    )> {
        self.lock_finalized_unregister_removal_fences_inner(session_id, entry_incarnation)
            .await
    }

    async fn lock_finalized_unregister_removal_fences_inner(
        &self,
        session_id: &SessionId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
    ) -> Option<(
        crate::tokio::sync::RwLockWriteGuard<'_, HashMap<SessionId, RuntimeSessionEntry>>,
        crate::tokio::sync::OwnedMutexGuard<()>,
        crate::tokio::sync::OwnedMutexGuard<()>,
    )> {
        let registration_slot = self.session_registration_transaction_slot(session_id);
        loop {
            let sessions = self.sessions.write().await;
            let entry = sessions.get(session_id)?;
            if !entry_incarnation.matches(entry) {
                return None;
            }
            let registration_guard = match Arc::clone(&registration_slot).try_lock_owned() {
                Ok(guard) => guard,
                Err(_) => {
                    drop(sessions);
                    let guard = Arc::clone(&registration_slot).lock_owned().await;
                    drop(guard);
                    continue;
                }
            };
            match entry_incarnation.mutation_gate.try_lock() {
                Ok(mutation_guard) => {
                    return Some((sessions, registration_guard, mutation_guard));
                }
                Err(_) => {
                    drop(registration_guard);
                    drop(sessions);
                    let mutation_guard = entry_incarnation
                        .mutation_gate
                        .lock_settled(SettledGateWait::StagedUnregister)
                        .await;
                    drop(mutation_guard);
                }
            }
        }
    }

    /// Commit the process-local half of a successful durable unregister.
    ///
    /// Slow mechanical joins run after an exact L + M capture with M released.
    /// The unregister worker's original exact L stays held through those joins
    /// and the final compare-remove. The commit point queues for the sessions
    /// writer without another fence, then non-blockingly acquires T and exact
    /// M, revalidates the complete witness, and removes from the map without
    /// awaiting while multiple fences are held. On T or M contention it drops
    /// the sessions writer before awaiting the contended guard alone, releases
    /// that guard, and retries the exact compare-remove. This bounded
    /// L -> sessions.write() -> try(T) -> try(M) section is safe only after the
    /// exact unregister coordinator is installed: every archive/retire T -> L
    /// path rejects that coordinator under T before attempting L.
    // These fields are the exact unregister witness and remain explicit so no
    // partial lifecycle bundle can be mistaken for removal authority.
    #[allow(clippy::too_many_arguments)]
    async fn compare_remove_finalized_unregister_entry(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        driver: &SharedDriver,
        coordinator_id: uuid::Uuid,
        expected_terminal_snapshot: &crate::meerkat_machine::dsl::MeerkatMachineAuthoritySnapshot,
        expected_pending: Option<&PendingUnregisterFinalization>,
        #[cfg(feature = "live")] live_lifecycle_lease: crate::member_live::MemberLiveLifecycleLease,
    ) -> Result<(), RuntimeDriverError> {
        self.quiesce_finalized_unregister_entry_mechanics(
            session_id,
            epoch_id,
            entry_incarnation,
            driver,
            coordinator_id,
            expected_terminal_snapshot,
            expected_pending,
            #[cfg(feature = "live")]
            &live_lifecycle_lease,
        )
        .await?;

        #[cfg(feature = "live")]
        let Some((mut sessions, registration_transaction_guard, mutation_guard)) = self
            .lock_finalized_unregister_removal_fences(
                session_id,
                entry_incarnation,
                &live_lifecycle_lease,
            )
            .await
        else {
            return Ok(());
        };
        #[cfg(not(feature = "live"))]
        let Some((mut sessions, registration_transaction_guard, mutation_guard)) = self
            .lock_finalized_unregister_removal_fences(session_id, entry_incarnation)
            .await
        else {
            return Ok(());
        };
        let Some(entry) = sessions.get(session_id) else {
            return Ok(());
        };
        if !Self::finalized_unregister_entry_is_exact(
            entry,
            session_id,
            epoch_id,
            entry_incarnation,
            driver,
            coordinator_id,
            expected_terminal_snapshot,
            expected_pending,
        )? {
            return Ok(());
        }
        #[cfg(feature = "live")]
        self.release_finalized_live_context_preparation_jobs(session_id);
        let removed_entry = sessions.remove(session_id);
        if let Some(entry) = removed_entry.as_ref() {
            entry.post_commit_hooks.shutdown();
            entry.notify_registration_removed();
            // The session is no longer served: its grants' deadlines are
            // settled by the next read, boundary or dispatch, wherever it is
            // served next.
            self.tool_grant_deadlines.disarm(session_id);
        }
        drop(sessions);
        drop(mutation_guard);
        #[cfg(feature = "live")]
        drop(live_lifecycle_lease);
        drop(registration_transaction_guard);
        #[cfg(feature = "live")]
        let entry_removed = removed_entry.is_some();
        drop(removed_entry);
        // The entry carried the session's machine state, including every
        // channel's Closed record: the host's close tombstones go with it.
        // After the locks above, so the publisher cannot contend with them.
        #[cfg(feature = "live")]
        if entry_removed && let Some(publisher) = self.live_channel_close_publisher() {
            publisher
                .retire_live_session_close_tombstones(session_id)
                .await;
        }
        Ok(())
    }

    // Keep the same exact unregister witness explicit across the mechanical
    // quiescence phase rather than introducing a second shadow authority type.
    #[allow(clippy::too_many_arguments)]
    async fn quiesce_finalized_unregister_entry_mechanics(
        &self,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        driver: &SharedDriver,
        coordinator_id: uuid::Uuid,
        expected_terminal_snapshot: &crate::meerkat_machine::dsl::MeerkatMachineAuthoritySnapshot,
        expected_pending: Option<&PendingUnregisterFinalization>,
        #[cfg(feature = "live")]
        live_lifecycle_lease: &crate::member_live::MemberLiveLifecycleLease,
    ) -> Result<(), RuntimeDriverError> {
        let (drain_task, rotation_task) = {
            #[cfg(feature = "live")]
            let Some((mut sessions, mutation_guard)) = self
                .lock_staged_unregister_sessions_for_write(
                    session_id,
                    entry_incarnation,
                    live_lifecycle_lease,
                )
                .await?
            else {
                return Ok(());
            };
            #[cfg(not(feature = "live"))]
            let Some((mut sessions, mutation_guard)) = self
                .lock_staged_unregister_sessions_for_write(session_id, entry_incarnation)
                .await?
            else {
                return Ok(());
            };
            let Some(entry) = sessions.get_mut(session_id) else {
                return Ok(());
            };
            if !Self::finalized_unregister_entry_is_exact(
                entry,
                session_id,
                epoch_id,
                entry_incarnation,
                driver,
                coordinator_id,
                expected_terminal_snapshot,
                expected_pending,
            )? {
                return Ok(());
            }
            let mechanics = (
                entry.drain_slot.take_handle(),
                Arc::clone(&entry.supervisor_rotation_task),
            );
            drop(sessions);
            drop(mutation_guard);
            mechanics
        };
        if let Some(drain_task) = drain_task {
            drain_task.abort();
            let _ = drain_task.await;
        }
        let rotation_handle = rotation_task.abort_keeping_handle().await;
        if let Some(rotation_handle) = rotation_handle {
            let _ = rotation_handle.await;
        }
        Ok(())
    }

    // Exact compare-and-remove validation intentionally names every witness
    // component at this single ownership seam.
    #[allow(clippy::too_many_arguments)]
    fn finalized_unregister_entry_is_exact(
        entry: &RuntimeSessionEntry,
        session_id: &SessionId,
        epoch_id: &meerkat_core::RuntimeEpochId,
        entry_incarnation: &UnregisterEntryIncarnationWitness,
        driver: &SharedDriver,
        coordinator_id: uuid::Uuid,
        expected_terminal_snapshot: &crate::meerkat_machine::dsl::MeerkatMachineAuthoritySnapshot,
        expected_pending: Option<&PendingUnregisterFinalization>,
    ) -> Result<bool, RuntimeDriverError> {
        let expected_state = expected_terminal_snapshot.state();
        if expected_state.registration_phase
            != crate::meerkat_machine::dsl::RegistrationPhase::Draining
        {
            return Err(RuntimeDriverError::Internal(format!(
                "final unregister removal for session {session_id} received a non-Draining witness"
            )));
        }
        if &entry.epoch_id != epoch_id
            || !entry_incarnation.matches(entry)
            || !Arc::ptr_eq(&entry.driver, driver)
        {
            return Ok(false);
        }
        if !entry
            .unregister_coordinator
            .as_ref()
            .is_some_and(|coordinator| {
                coordinator.epoch_id == *epoch_id && coordinator.coordinator_id == coordinator_id
            })
        {
            return Ok(false);
        }
        let current_state = entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshot();
        if current_state.state() != expected_state
            || !pending_unregister_finalization_matches(
                entry.pending_unregister_finalization.as_ref(),
                expected_pending,
            )
            || entry.handle_teardown_gate.is_open()
            || entry.ops_lifecycle_persistence_worker.is_some()
        {
            return Err(RuntimeDriverError::UnregisterFinalizationOutcomeUnknown {
                reason: format!(
                    "session {session_id} no longer matches the exact post-commit unregister witness"
                ),
            });
        }
        Ok(true)
    }

    /// Check whether a runtime driver is already registered for a session.
    pub async fn contains_session(&self, session_id: &SessionId) -> bool {
        self.sessions.read().await.contains_key(session_id)
    }

    /// Report whether `session_id`'s registration is leaving through its
    /// unregister: the unregister staged its final transition, and the
    /// finalization is in flight or its outcome is unknown and a retry owes
    /// it, or the registration is the teardown-only anchor that a failed
    /// finalization (or a reload-required discard) leaves to the next
    /// unregister. Such a registration refuses every other lifecycle
    /// mutation, run-start holds and releases included, and its runtime loop
    /// already exited, so it starts no run; only an unregister, joined or
    /// retried, removes it. The state lasts until then. `false` when the
    /// session is not registered here.
    pub async fn unregister_owed(&self, session_id: &SessionId) -> bool {
        self.lifecycle_mutation_refused_by_unregister(session_id)
            .await
            .is_some()
    }

    /// Report whether `session_id`'s registration is leaving: its drain
    /// window is open (the unregister's opening is committed and ingress is
    /// refused as not ready), an unregister of it is running (its teardown
    /// coordinator is installed), or its unregister is owed
    /// ([`Self::unregister_owed`]). `false` when the session is not
    /// registered here. One read of the registration decides it.
    ///
    /// The drain window can be open while no unregister runs. The host
    /// retires an idle session-owned registration from its own runtime loop:
    /// the loop commits the unregister's opening and exits, and only then is
    /// the teardown taken up. An unregister that failed after its opening
    /// leaves the same.
    ///
    /// These are the registrations an executor claim does not serve as they
    /// stand: it joins or starts their teardown first. A door reads it to
    /// tell such a registration from one that serves: input a leaving
    /// registration refuses met a teardown, which a caller may retry, and is
    /// not a request the session cannot take.
    pub async fn registration_leaving(&self, session_id: &SessionId) -> bool {
        self.sessions
            .read()
            .await
            .get(session_id)
            .is_some_and(|entry| Self::registration_entry_is_leaving(entry, session_id))
    }

    /// Settle a leaving registration of `session_id`
    /// ([`Self::registration_leaving`]): join the unregister that runs for
    /// it, or start the one it is owed, and wait for that teardown's end at
    /// most `bound`. `Ok(true)` when a leaving registration was met and its
    /// teardown ended, `Ok(false)` when the session has no leaving
    /// registration here (nothing was joined or started). A teardown that
    /// still runs at the bound answers `UnregisterInProgress`; its
    /// coordinator keeps owning it. A teardown that failed answers its own
    /// error.
    ///
    /// It is the call an executor claim makes for such a registration,
    /// offered to a caller that holds nothing the teardown takes. A caller
    /// that holds its surface's turn-finalization boundary must not call
    /// it: the teardown's cleanup after the runtime's stop takes that
    /// boundary, so the two would wait for each other.
    pub async fn settle_leaving_registration(
        &self,
        session_id: &SessionId,
        bound: std::time::Duration,
    ) -> Result<bool, RuntimeDriverError> {
        let registration = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(false);
            };
            if !Self::registration_entry_is_leaving(entry, session_id) {
                return Ok(false);
            }
            // A predecessor settlement's internal registration leaves only
            // through the settlement's exact removal: no teardown starts on
            // it.
            if entry.is_predecessor_settlement() {
                return Err(RuntimeDriverError::UnregisterInProgress {
                    runtime_id: entry.runtime_id.clone(),
                });
            }
            RuntimeSessionRegistrationWitness::new(
                Arc::downgrade(&self.shared),
                session_id.clone(),
                entry.epoch_id.clone(),
                entry.mutation_gate.downgrade(),
            )
        };
        self.join_or_start_unregister_teardown_with_admission(
            session_id,
            Some(registration.epoch_id()),
            UnregisterTeardownCaller::ObservedRegistration(&registration),
            UnregisterTeardownAdmission::AnyCurrentRegistration,
            None,
            UnregisterTeardownWait::CallerGrace(meerkat_core::time_compat::Instant::now() + bound),
        )
        .await?
        .require_completed()?;
        Ok(true)
    }

    /// Whether a registration entry is leaving: the facts by which an
    /// executor claim decides that the registration needs its unregister
    /// settled before anything else (draining, a teardown coordinator, a
    /// pending finalization, the closed handle teardown gate), and the
    /// predecessor settlement's internal registration, which never serves.
    fn registration_entry_is_leaving(entry: &RuntimeSessionEntry, session_id: &SessionId) -> bool {
        entry
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .registration_phase
            == crate::meerkat_machine::dsl::RegistrationPhase::Draining
            || entry.unregister_coordinator.is_some()
            || entry
                .dsl_mutation_blocked_by_unregister(session_id)
                .is_some()
    }

    /// The refusal a registration whose unregister is owed
    /// ([`Self::unregister_owed`]) answers every other lifecycle mutation
    /// with, typed: `UnregisterFinalizationOutcomeUnknown` while the
    /// unregister's final transition is staged, `ValidationFailed` as the
    /// teardown-only anchor. `None` for any other registration, and when the
    /// session is not registered here.
    pub(super) async fn lifecycle_mutation_refused_by_unregister(
        &self,
        session_id: &SessionId,
    ) -> Option<RuntimeDriverError> {
        self.sessions
            .read()
            .await
            .get(session_id)
            .and_then(|entry| entry.dsl_mutation_blocked_by_unregister(session_id))
    }

    /// The owner-loss proof whose settlement `session_id`'s registration
    /// completed when it published: present only when its hosting claim's
    /// lineage began with a cross-process fresh acquisition or takeover, the
    /// installed issuing consent owner settled it, and no earlier
    /// registration of the lineage completed it. `None` when the session is
    /// not registered here. Historical record only, never authority.
    pub async fn session_owner_loss_proof(
        &self,
        session_id: &SessionId,
    ) -> Option<meerkat_core::session_hosting::HostingOwnerLossProof> {
        self.sessions
            .read()
            .await
            .get(session_id)
            .and_then(|entry| entry.owner_loss_proof.clone())
    }

    /// Report intervals elapsed so far while an in-flight unregister waits for
    /// the runtime loop to hand off the exact executor.
    ///
    /// `None` once the registration is gone. Observation only: a non-zero count
    /// never fails or bounds the wait.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn unregister_runtime_loop_handoff_wait_reports(
        &self,
        session_id: &SessionId,
    ) -> Option<u32> {
        self.sessions.read().await.get(session_id).map(|entry| {
            entry
                .unregister_teardown_observations
                .runtime_loop_handoff_wait_reports
                .load(std::sync::atomic::Ordering::Acquire)
        })
    }

    /// Observe whether archiving still has runtime retirement work to finish.
    ///
    /// A live registration is immediate residue. After a process restart the
    /// in-memory registry is empty, so the machine-owned durable lifecycle is
    /// also consulted. A clean unbound Idle row is the fixed-point observation
    /// of a dead process, not unfinished process authority. Bound/torn rows and
    /// durable unregister progress remain cleanup residue. Retired, Destroyed,
    /// and an absent row are likewise quiescent. Store read failures are
    /// surfaced so callers fail closed instead of misclassifying unknown
    /// durable state as a completed archive. The read is the only failure,
    /// and it keeps the store's typed error, so a caller can tell a store
    /// that could not serve now ([`crate::store::RuntimeStoreError::Unavailable`])
    /// from data that does not decode
    /// ([`crate::store::RuntimeStoreError::Corrupt`]).
    pub async fn archive_runtime_residue_present(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, crate::store::RuntimeStoreError> {
        if let Some(live_state) = self
            .existing_session_visible_runtime_state(session_id)
            .await
        {
            return Ok(!matches!(
                live_state,
                RuntimeState::Retired | RuntimeState::Destroyed
            ));
        }
        let Some(store) = self.store.as_ref() else {
            return Ok(false);
        };
        let runtime_id = LogicalRuntimeId::for_session(session_id);
        let durable_lifecycle =
            crate::store::load_machine_lifecycle(store.as_ref(), &runtime_id).await?;
        Ok(durable_lifecycle
            .as_ref()
            .is_some_and(machine_lifecycle_has_runtime_archive_residue))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub async fn discard_terminal_storeless_session(&self, _session_id: &SessionId) -> bool {
        // Compatibility seam for the WASM provisioner. Teardown must be owned
        // by the canonical unregister coordinator, which installs the exact
        // registration transaction, attachment-incarnation, and final
        // compare-remove witnesses. This shortcut cannot establish those
        // witnesses atomically and therefore always fails closed; its caller
        // immediately falls through to canonical unregister.
        false
    }

    /// Check whether a session has an active RuntimeLoop or attachment in
    /// progress.
    ///
    /// `Ok(false)` means unknown, `Queuing` (registered via
    /// `prepare_bindings()` with no executor), or a registration whose exact
    /// attachment channels have closed. Driver faults are returned explicitly
    /// so callers cannot accidentally treat a control-plane fault as absence.
    pub async fn session_has_executor(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::SessionHasExecutor {
                    session_id: session_id.clone(),
                },
            )
            .await
        {
            Ok(MeerkatMachineCommandResult::Bool(present)) => Ok(present),
            Ok(other) => Err(RuntimeDriverError::Internal(format!(
                "session_has_executor: unexpected command result variant: {other:?}"
            ))),
            Err(error) => Err(MeerkatMachine::driver_error_from_command_error(error)),
        }
    }

    /// Process-mechanical witness for an attached runtime loop whose command
    /// channels are still open. Unlike `session_has_executor`, this does not
    /// read the generated registration claim, which can remain Active after a
    /// task exits unexpectedly.
    pub async fn session_has_live_executor_attachment(&self, session_id: &SessionId) -> bool {
        self.sessions
            .read()
            .await
            .get(session_id)
            .is_some_and(RuntimeSessionEntry::physical_attachment_is_live)
    }

    /// Arm a one-shot loop abort immediately after the materializer's next
    /// executor ensure returns. This deterministically exercises the startup
    /// window in which runtime-loop cleanup can race sidecar publication.
    #[cfg(feature = "test-support")]
    pub fn test_stop_next_executor_after_ensure(&self) {
        self.test_stop_executor_after_ensure
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Arm the post-ensure stop fault and pause its owner before cleanup.
    /// Cross-crate lock-order tests use the pause to acquire a competing
    /// service boundary without relying on scheduler timing.
    #[cfg(feature = "test-support")]
    pub fn test_pause_next_executor_after_ensure(&self) {
        self.test_pause_executor_after_ensure
            .store(true, std::sync::atomic::Ordering::Release);
        self.test_stop_next_executor_after_ensure();
    }

    #[cfg(feature = "test-support")]
    pub async fn test_wait_for_executor_after_ensure_pause(&self) {
        self.test_executor_after_ensure_pause_reached
            .notified()
            .await;
    }

    /// Hold the next unregister teardown saga this machine starts before it
    /// tears anything down. The first receiver resolves when the saga reaches
    /// the hold; sending on (or dropping) the returned sender lets it go on.
    /// Callers that wait on the plain unregister then see its caller grace
    /// elapse while the saga is still running.
    #[cfg(feature = "test-support")]
    pub fn test_hold_next_unregister_saga(
        &self,
    ) -> (
        crate::tokio::sync::oneshot::Receiver<()>,
        crate::tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = crate::tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = crate::tokio::sync::oneshot::channel();
        let replaced = self
            .test_unregister_saga_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace((entered_tx, release_rx));
        assert!(
            replaced.is_none(),
            "unregister saga test hold already armed"
        );
        (entered_rx, release_tx)
    }

    /// Hold the next unregister this machine runs inside its drain window:
    /// the registration's phase is draining, its mutation gate is let go,
    /// and the runtime loop's quiescence is not yet awaited. The first
    /// receiver resolves when the unregister reaches the hold; sending on
    /// (or dropping) the returned sender lets it go on. While the hold
    /// stands, ingress for the session is refused as not ready and
    /// [`Self::registration_leaving`] answers `true`.
    #[cfg(feature = "test-support")]
    pub fn test_hold_next_unregister_drain_window(
        &self,
    ) -> (
        crate::tokio::sync::oneshot::Receiver<()>,
        crate::tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = crate::tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = crate::tokio::sync::oneshot::channel();
        let replaced = self
            .test_unregister_drain_window_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace((entered_tx, release_rx));
        assert!(
            replaced.is_none(),
            "unregister drain window test hold already armed"
        );
        (entered_rx, release_tx)
    }

    #[cfg(feature = "test-support")]
    async fn run_unregister_drain_window_test_hold(&self) {
        let hold = self
            .test_unregister_drain_window_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((entered_tx, release_rx)) = hold {
            let _ = entered_tx.send(());
            let _ = release_rx.await;
        }
    }

    /// Leave `session_id`'s registration draining with no unregister
    /// running: the unregister's opening transition is committed and no
    /// teardown coordinator is installed. It is the registration an
    /// unregister that failed after its opening leaves behind, and the state
    /// of a registration its own runtime loop retired before the teardown is
    /// taken up, except that here the loop is still attached: ingress is
    /// refused as not ready, [`Self::registration_leaving`] answers `true`,
    /// nothing runs for it, and
    /// [`Self::settle_leaving_registration`] or the next unregister takes it
    /// up.
    #[cfg(feature = "test-support")]
    pub async fn test_leave_registration_draining_without_unregister(
        &self,
        session_id: &SessionId,
    ) -> Result<(), String> {
        use crate::meerkat_machine::dsl;
        let state = self
            .session_dsl_state(session_id)
            .await
            .map_err(|error| error.to_string())?;
        self.apply_session_dsl_input(
            session_id,
            dsl::MeerkatMachineInput::BeginUnregisterSession {
                session_id: dsl::SessionId::from_domain(session_id),
                agent_runtime_id: state.active_runtime_id,
                fence_token: state.active_fence_token,
                generation: state.active_runtime_generation,
                runtime_epoch_id: state.active_runtime_epoch_id,
                queued_inputs: dsl::UnregisterQueuedInputsDisposition::Stop,
                requeue_max_age_ms: 0,
            },
            "BeginUnregisterSession(test: a drain no unregister runs for)",
        )
        .await
        .map(|_| ())
    }

    /// Park the watcher of `session_id`'s attached runtime loop right after
    /// its wake, before it takes the loop's teardown up. After an empty
    /// resume the loop retires its own registration (it commits the
    /// unregister's opening) and exits; with the watcher parked the
    /// registration stays in that span: draining, its loop gone, no
    /// unregister running. The receiver resolves when the watcher parks;
    /// sending on (or dropping) the returned sender lets it go on. `None`
    /// when the session has no attached loop here.
    #[cfg(feature = "test-support")]
    pub async fn test_hold_runtime_loop_watcher_wake(
        &self,
        session_id: &SessionId,
    ) -> Option<(
        crate::tokio::sync::oneshot::Receiver<()>,
        crate::tokio::sync::oneshot::Sender<()>,
    )> {
        let sessions = self.sessions.read().await;
        let slot = sessions.get(session_id)?.runtime_loop_teardown.as_ref()?;
        Some(slot.support_hold_watcher_wake())
    }

    /// Set this machine's unregister caller grace (the plain unregister's
    /// bounded wait before it reports `UnregisterInProgress`) for a test.
    #[cfg(any(test, feature = "test-support"))]
    pub fn test_set_unregister_caller_wait_grace(&self, grace: std::time::Duration) {
        *self
            .test_unregister_caller_wait_grace
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(grace);
    }

    /// Hold this machine's map of sessions for writing while `body` runs:
    /// the map is taken, `body` is awaited, and the map is let go before
    /// this returns `body`'s output. While the hold stands the non-waiting
    /// quiescence read (`session_quiescence`) answers unavailable with the
    /// session map's reason for every session, as it does while a
    /// registration or an executor claim holds the map. A fixture's seam for
    /// that answer: the hold starts and ends where the caller's future says,
    /// with no task and no timer of its own. Whatever waits for the map
    /// waits until `body` has ended, so `body` must not wait for it.
    #[cfg(feature = "test-support")]
    pub async fn test_with_session_map_write_held<F>(&self, body: F) -> F::Output
    where
        F: std::future::Future,
    {
        let held = self.sessions.write().await;
        let output = body.await;
        drop(held);
        output
    }

    /// Witness the wait the next caller dispatches on once it has started or
    /// joined an unregister teardown saga and is about to wait on it. The
    /// report is sent at the dispatch itself, before any waiting, so a test
    /// holding the saga with [`Self::test_hold_next_unregister_saga`] proves
    /// which wait the caller took without relying on scheduling.
    #[cfg(feature = "test-support")]
    pub fn test_witness_next_unregister_wait(
        &self,
    ) -> crate::tokio::sync::oneshot::Receiver<super::UnregisterTeardownWaitWitness> {
        let (witness_tx, witness_rx) = crate::tokio::sync::oneshot::channel();
        let replaced = self
            .test_unregister_wait_witness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(witness_tx);
        assert!(
            replaced.is_none(),
            "unregister wait test witness already armed"
        );
        witness_rx
    }

    #[cfg(feature = "test-support")]
    fn report_unregister_wait_test_witness(&self, wait: &UnregisterTeardownWait) {
        let witness = match wait {
            // A returned caller-grace wait is still that caller's wait; it
            // is only awaited after the caller releases the machine.
            UnregisterTeardownWait::CallerGrace(_)
            | UnregisterTeardownWait::ReturnCallerGrace(_) => {
                super::UnregisterTeardownWaitWitness::CallerGrace
            }
            UnregisterTeardownWait::UntilTerminal => {
                super::UnregisterTeardownWaitWitness::UntilTerminal
            }
            // An observer return does not wait at all.
            UnregisterTeardownWait::ReturnObserver => return,
        };
        let witness_tx = self
            .test_unregister_wait_witness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(witness_tx) = witness_tx {
            let _ = witness_tx.send(witness);
        }
    }

    /// Report once the next unregister teardown saga this machine runs holds
    /// its session's live lifecycle lease. The saga keeps that lease through
    /// its surface cleanup, so a lock-order test can start a competing owner
    /// only while the saga provably holds it, without relying on scheduling.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn test_signal_next_unregister_saga_live_lease(
        &self,
    ) -> crate::tokio::sync::oneshot::Receiver<()> {
        let (held_tx, held_rx) = crate::tokio::sync::oneshot::channel();
        let replaced = self
            .test_unregister_saga_live_lease_signal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(held_tx);
        assert!(
            replaced.is_none(),
            "unregister saga live-lease test signal already armed"
        );
        held_rx
    }

    #[cfg(all(feature = "test-support", feature = "live"))]
    fn report_unregister_saga_live_lease_test_signal(&self) {
        let held_tx = self
            .test_unregister_saga_live_lease_signal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(held_tx) = held_tx {
            let _ = held_tx.send(());
        }
    }

    /// The deadline for a plain unregister caller's bounded wait.
    fn unregister_caller_wait_deadline(&self) -> meerkat_core::time_compat::Instant {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(grace) = *self
            .test_unregister_caller_wait_grace
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            return meerkat_core::time_compat::Instant::now() + grace;
        }
        unregister_caller_wait_deadline()
    }

    /// Hold the next live channel custody or playback-readiness read right
    /// after it takes its machine snapshot. The first receiver resolves when
    /// the read reaches the hold; sending on (or dropping) the returned sender
    /// lets it go on. One-shot and inert unless armed: a test commits a
    /// transition while the read holds its snapshot.
    #[cfg(all(feature = "live", any(test, feature = "test-support")))]
    pub fn test_hold_next_live_custody_read(
        &self,
    ) -> (
        crate::tokio::sync::oneshot::Receiver<()>,
        crate::tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = crate::tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = crate::tokio::sync::oneshot::channel();
        let replaced = self
            .test_live_custody_read_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace((entered_tx, release_rx));
        assert!(
            replaced.is_none(),
            "live custody read test hold already armed"
        );
        (entered_rx, release_tx)
    }

    #[cfg(all(feature = "live", any(test, feature = "test-support")))]
    pub(crate) async fn run_live_custody_read_test_hold(&self) {
        let hold = self
            .test_live_custody_read_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((entered_tx, release_rx)) = hold {
            let _ = entered_tx.send(());
            let _ = release_rx.await;
        }
    }

    #[cfg(feature = "test-support")]
    async fn run_unregister_saga_test_hold(&self) {
        let hold = self
            .test_unregister_saga_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((entered_tx, release_rx)) = hold {
            let _ = entered_tx.send(());
            let _ = release_rx.await;
        }
    }

    #[cfg(feature = "test-support")]
    pub fn test_release_executor_after_ensure_pause(&self) {
        self.test_executor_after_ensure_pause_release.notify_one();
    }

    /// Run the executor-attach post-ensure fault when test support armed it.
    /// Always present so production callers need no feature-dependent API;
    /// without `test-support` this compiles to a no-op.
    #[doc(hidden)]
    pub async fn run_executor_attach_post_ensure_test_hook(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        #[cfg(feature = "test-support")]
        {
            if self
                .test_stop_executor_after_ensure
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                if self
                    .test_pause_executor_after_ensure
                    .swap(false, std::sync::atomic::Ordering::AcqRel)
                {
                    self.test_executor_after_ensure_pause_reached.notify_one();
                    self.test_executor_after_ensure_pause_release
                        .notified()
                        .await;
                }
                let aborted_exact_pending = {
                    let sessions = self.sessions.read().await;
                    sessions.get(session_id).is_some_and(|entry| {
                        let RuntimeLoopAttachmentSlot::Pending(attachment) = &entry.attachment_slot
                        else {
                            return false;
                        };
                        attachment.loop_handle.abort();
                        true
                    })
                };
                return Err(RuntimeDriverError::Internal(if aborted_exact_pending {
                    "test fault: aborted pending executor in attach post-ensure window".to_string()
                } else {
                    format!(
                        "test fault: no exact pending executor existed in attach post-ensure window for {session_id}"
                    )
                }));
            }
        }
        #[cfg(not(feature = "test-support"))]
        let _ = session_id;
        Ok(())
    }

    /// Test-support fault injector: abort the runtime-loop task while retaining
    /// its pre-exit lifecycle/registration authority and without invoking the
    /// executor's terminal cleanup hook. This models a task panic or an early
    /// runtime-loop startup return so higher-level reconciliation can prove it
    /// does not depend on cooperative cleanup.
    #[cfg(feature = "test-support")]
    pub async fn test_abort_runtime_loop_without_cleanup(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        let attachment_id = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            match &entry.attachment_slot {
                RuntimeLoopAttachmentSlot::Pending(attachment)
                | RuntimeLoopAttachmentSlot::Attached(attachment) => {
                    // A real task panic closes the loop while the machine keeps
                    // the exact attachment slot until canonical cleanup. Keep
                    // that witness here as well; erasing it would manufacture
                    // an ownerless state that production cannot reach.
                    attachment.loop_handle.abort();
                    Some(attachment.id)
                }
                RuntimeLoopAttachmentSlot::Empty => None,
            }
        };
        let Some(attachment_id) = attachment_id else {
            return Ok(false);
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let finished = {
                    let sessions = self.sessions.read().await;
                    let entry = sessions.get(session_id).ok_or_else(|| {
                        RuntimeDriverError::StaleAuthority {
                            reason: format!(
                                "fault-injected attachment for session {session_id} disappeared before task exit"
                            ),
                        }
                    })?;
                    match &entry.attachment_slot {
                        RuntimeLoopAttachmentSlot::Pending(attachment)
                        | RuntimeLoopAttachmentSlot::Attached(attachment)
                            if attachment.id == attachment_id =>
                        {
                            attachment.loop_handle.is_finished()
                        }
                        _ => {
                            return Err(RuntimeDriverError::StaleAuthority {
                                reason: format!(
                                    "fault-injected attachment for session {session_id} changed before task exit"
                                ),
                            });
                        }
                    }
                };
                if finished {
                    return Ok(());
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .map_err(|_| RuntimeDriverError::Internal(format!(
            "fault-injected runtime loop for session {session_id} did not stop within 5s"
        )))??;
        Ok(true)
    }

    /// Unit-test fault injector for the exact final-publication rollback path.
    /// The runtime mechanics stay otherwise live and Pending, but the serving
    /// sender is replaced with one whose receiver is already closed.
    #[cfg(test)]
    pub(crate) async fn test_fail_next_attachment_serving_release(
        &self,
        session_id: &SessionId,
    ) -> Result<crate::runtime_loop::RuntimeLoopServingRelease, RuntimeDriverError> {
        let mut sessions = self.sessions.write().await;
        let entry = sessions
            .get_mut(session_id)
            .ok_or(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed,
            })?;
        let RuntimeLoopAttachmentSlot::Pending(attachment) = &mut entry.attachment_slot else {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: format!(
                    "session {session_id} has no pending attachment for serving-release fault"
                ),
            });
        };
        let original = attachment.serving_release.take().ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "pending attachment for session {session_id} lost its serving release"
            ))
        })?;
        attachment.serving_release =
            Some(crate::runtime_loop::RuntimeLoopServingRelease::closed_receiver_for_test());
        // The caller retains the real sender through the failed-publication
        // assertions, then drops it before abort so the parked runtime loop can
        // observe closure and publish its teardown handoff.
        Ok(original)
    }

    /// Whether the session's machine-owned input truth holds active work:
    /// accepted inputs that are queued, held or running. Read-only; a session
    /// this machine does not host has none.
    pub async fn session_has_active_inputs(&self, session_id: &SessionId) -> bool {
        let (driver, durability_health) = {
            let sessions = self.sessions.read().await;
            match sessions.get(session_id) {
                Some(entry) => (entry.driver.clone(), entry.durability_health.clone()),
                None => return false,
            }
        };
        // A degraded session whose driver a commit past its deadline still
        // holds answers busy: its inputs are not known until the store
        // answers.
        match super::lock_driver_live(&driver, durability_health.as_ref()).await {
            Ok(driver) => !driver.as_driver().active_input_ids().is_empty(),
            Err(_) => true,
        }
    }

    /// Wake the attached runtime loop when machine-owned input truth already
    /// contains active work. This does not mutate lifecycle state; it only
    /// replays the mechanical wake effect for callers that observe queued work
    /// at a boundary where user input must wait for canonical runtime work to
    /// drain.
    pub async fn wake_runtime_if_active_inputs(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        let (driver, wake_tx, durability_health) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            (
                entry.driver.clone(),
                entry.wake_sender(),
                entry.durability_health.clone(),
            )
        };

        let has_active_inputs = {
            let driver = super::lock_driver_live(&driver, durability_health.as_ref())
                .await
                .map_err(degraded_gate_wait_refusal)?;
            !driver.as_driver().active_input_ids().is_empty()
        };
        if !has_active_inputs {
            return Ok(false);
        }

        let Some(wake_tx) = wake_tx else {
            return Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Idle,
            });
        };

        match wake_tx.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(())) => Ok(true),
            Err(mpsc::error::TrySendError::Closed(())) => Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Idle,
            }),
        }
    }

    /// Check whether a session already has a comms runtime configured.
    ///
    /// Returns `true` if `update_peer_ingress_context` was previously called
    /// with a non-None comms runtime for this session (e.g., via
    /// `SessionRuntime::enable_comms_drain`).
    pub async fn session_has_comms(
        &self,
        session_id: &SessionId,
    ) -> Result<bool, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::SessionHasComms {
                    session_id: session_id.clone(),
                },
            )
            .await
        {
            Ok(MeerkatMachineCommandResult::Bool(present)) => Ok(present),
            Ok(other) => Err(RuntimeDriverError::Internal(format!(
                "session_has_comms: unexpected command result variant: {other:?}"
            ))),
            Err(error) => Err(MeerkatMachine::driver_error_from_command_error(error)),
        }
    }

    /// Resolve the session-liveness verdict for an attempted transcript edit
    /// (fork / rewrite / restore) through MeerkatMachine authority.
    ///
    /// The `SESSION_BUSY` disjunction (`runtime_running || has_active_inputs =>
    /// busy`) is a MeerkatMachine-owned fact. The shell extracts the two pure
    /// boolean observations it already computes — `runtime_running` from
    /// `runtime_state` and `has_active_inputs` from `list_active_inputs` — and
    /// mirrors the verdict emitted here. The classifier is a phase-preserving
    /// self-loop, so it never mutates lifecycle state. The caller fails closed
    /// (denies the edit) on any error.
    pub async fn resolve_transcript_edit_admission(
        &self,
        session_id: &SessionId,
        runtime_running: bool,
        has_active_inputs: bool,
    ) -> Result<crate::meerkat_machine::dsl::TranscriptEditAdmissionKind, RuntimeDriverError> {
        let _mutation_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ResolveTranscriptEditAdmission {
                    runtime_running,
                    has_active_inputs,
                },
                "ResolveTranscriptEditAdmission",
            )
            .await
            .map_err(RuntimeDriverError::Internal)?;
        effects
            .as_slice()
            .iter()
            .find_map(|effect| {
                match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::TranscriptEditAdmissionResolved {
                    verdict,
                } => Some(*verdict),
                _ => None,
            }
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "transcript-edit admission emitted no authority verdict".to_string(),
                )
            })
    }

    /// Hold run starts for `session_id` for `reason` (#1500): until that
    /// reason is released with [`Self::release_run_starts`], no transition
    /// establishes a new run, so admitted input stays queued. The current run,
    /// if any, is unaffected and reported, so the caller can cancel exactly
    /// that run. Idempotent per reason; a stopped runtime records the hold, a
    /// destroyed one ignores it. A registration whose unregister is owed
    /// ([`Self::unregister_owed`]) refuses the hold with that refusal's own
    /// type: `UnregisterFinalizationOutcomeUnknown` while the unregister's
    /// final transition is staged, `ValidationFailed` as the teardown-only
    /// anchor.
    pub async fn hold_run_starts(
        &self,
        session_id: &SessionId,
        reason: super::RunStartHoldReason,
    ) -> Result<super::RunStartsHold, RuntimeDriverError> {
        #[cfg(any(test, feature = "test-support"))]
        let _in_flight = self.enter_hold_run_starts_for_test(session_id).await?;
        let _gate = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        if let Some(refusal) = self
            .lifecycle_mutation_refused_by_unregister(session_id)
            .await
        {
            return Err(refusal);
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::HoldRunStarts {
                    reason: reason.dsl(),
                },
                "HoldRunStarts",
            )
            .await
            .map_err(RuntimeDriverError::Internal)?;
        let current_run = effects
            .as_slice()
            .iter()
            .find_map(|effect| match effect {
                crate::meerkat_machine::dsl::MeerkatMachineEffect::RunStartsHeld {
                    current_run,
                } => Some(current_run.clone()),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "HoldRunStarts committed without RunStartsHeld".to_string(),
                )
            })?;
        let current_run = current_run
            .map(|run_id| {
                uuid::Uuid::parse_str(&run_id.0)
                    .map(meerkat_core::lifecycle::RunId::from_uuid)
                    .map_err(|error| {
                        RuntimeDriverError::Internal(format!(
                            "RunStartsHeld carried a malformed run id {run_id:?}: {error}"
                        ))
                    })
            })
            .transpose()?;
        Ok(super::RunStartsHold { current_run })
    }

    /// Release `reason`'s hold on `session_id` (#1500), whether it was taken
    /// by [`Self::hold_run_starts`] or staged for registration with
    /// [`Self::stage_registration_run_start_hold`] or
    /// [`Self::stage_registration_run_start_hold_only`]. Runs start again
    /// once no reason holds the runtime: a runtime loop that parked on the
    /// hold is woken when input is queued, or when the registration keeps a
    /// run a graceful stop left open (its inputs are bound to the run, never
    /// queued, so nothing else would start it before the next input).
    /// Releasing a reason that does not hold is a no-op, and so is releasing
    /// on a session not registered yet: its registration then applies no hold
    /// for `reason`. A registration whose unregister is owed
    /// ([`Self::unregister_owed`]) refuses the release, after the reason is
    /// unstaged, with that refusal's own type, as [`Self::hold_run_starts`]
    /// does.
    pub async fn release_run_starts(
        &self,
        session_id: &SessionId,
        reason: super::RunStartHoldReason,
    ) -> Result<(), RuntimeDriverError> {
        // Unstage first: a registration reads the staged reasons under the
        // session's mutation gate, so it either already applied this hold
        // (and the gate below orders this release after it) or never sees it.
        self.unstage_registration_run_start_hold(session_id, reason);
        if self.session_mutation_gate(session_id).await.is_none() {
            return Ok(());
        }
        let gate = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;
        if let Some(refusal) = self
            .lifecycle_mutation_refused_by_unregister(session_id)
            .await
        {
            return Err(refusal);
        }
        let (_, effects) = self
            .apply_session_dsl_input(
                session_id,
                crate::meerkat_machine::dsl::MeerkatMachineInput::ReleaseRunStarts {
                    reason: reason.dsl(),
                },
                "ReleaseRunStarts",
            )
            .await
            .map_err(RuntimeDriverError::Internal)?;
        let released = effects.as_slice().iter().find_map(|effect| match effect {
            crate::meerkat_machine::dsl::MeerkatMachineEffect::RunStartsReleased { queued } => {
                Some(*queued)
            }
            _ => None,
        });
        // The machine's `queued` counts Queued inputs only. A run a graceful
        // stop kept open holds its inputs bound to the run, so a release that
        // lets runs start again must wake the loop for that run too, or it
        // waits for the next input (the registration's own commit wake ran
        // while the hold stood, and the loop parked on it). Read under the
        // mutation gate: a run that has already resumed, or that a settlement
        // ended, carries no resumable mark, and the machine's ResumeRun guard
        // refuses a second start of the same run whatever wakes the loop.
        let wake = match released {
            Some(true) => true,
            Some(false) => self.session_dsl_state(session_id).await.is_ok_and(|state| {
                state.run_start_holds.is_empty() && state.resumable_run_id.is_some()
            }),
            None => false,
        };
        let wake_tx = if wake {
            self.sessions
                .read()
                .await
                .get(session_id)
                .and_then(RuntimeSessionEntry::wake_sender)
        } else {
            None
        };
        drop(gate);
        if let Some(wake_tx) = wake_tx {
            let _ = wake_tx.try_send(());
        }
        Ok(())
    }

    /// Stage a run-start hold that `session_id`'s registration applies
    /// (#1500), before its runtime loop can start a run. If the session is
    /// already registered, the hold is applied now as well. The reason stays
    /// staged until [`Self::release_run_starts`] releases it, so a later
    /// re-registration re-applies it.
    ///
    /// The order is fixed: the reason is staged first and the hold is tried
    /// after. A hold that is refused (the current registration is not
    /// durability-ready, say) fails this call but leaves the reason staged,
    /// so the registration that replaces the refused one applies it.
    pub async fn stage_registration_run_start_hold(
        &self,
        session_id: &SessionId,
        reason: super::RunStartHoldReason,
    ) -> Result<(), RuntimeDriverError> {
        self.stage_registration_run_start_hold_only(session_id, reason);
        if self.session_mutation_gate(session_id).await.is_some() {
            self.hold_run_starts(session_id, reason).await?;
        }
        Ok(())
    }

    /// Stage a run-start hold that `session_id`'s next registration applies
    /// (#1500), and nothing more: unlike
    /// [`Self::stage_registration_run_start_hold`], no hold is tried on a
    /// registration that is already current, so this never waits on the
    /// session and never fails. A caller that also holds the current
    /// registration does so with [`Self::hold_run_starts`].
    ///
    /// The reason stays staged until [`Self::release_run_starts`] releases it
    /// or [`Self::unstage_registration_run_start_hold`] removes it. Unregister
    /// does not remove it: a registration that replaces this one for the same
    /// session (a reload, say) applies it.
    pub fn stage_registration_run_start_hold_only(
        &self,
        session_id: &SessionId,
        reason: super::RunStartHoldReason,
    ) {
        self.registration_run_start_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(session_id.clone())
            .or_default()
            .insert(reason.dsl());
    }

    /// Remove `reason` from the run-start holds staged for `session_id`'s
    /// registration (#1500), and nothing more: unlike
    /// [`Self::release_run_starts`], a hold that the current registration
    /// already applies stays in place. Its next registration no longer
    /// applies `reason`. Removing a reason that is not staged is a no-op.
    ///
    /// For an owner whose claim on the session is over for good (its member
    /// was retired or torn down), so that a later registration of the same
    /// session id is not held for it.
    pub fn unstage_registration_run_start_hold(
        &self,
        session_id: &SessionId,
        reason: super::RunStartHoldReason,
    ) {
        let mut staged = self
            .registration_run_start_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(reasons) = staged.get_mut(session_id) {
            reasons.remove(&reason.dsl());
            if reasons.is_empty() {
                staged.remove(session_id);
            }
        }
    }

    /// Whether `reason` is staged for `session_id`'s registration (#1500):
    /// [`Self::stage_registration_run_start_hold`] or
    /// [`Self::stage_registration_run_start_hold_only`] staged it, and
    /// neither [`Self::release_run_starts`] nor
    /// [`Self::unstage_registration_run_start_hold`] has removed it since. An
    /// owner that holds a session's run starts until its own release (a host
    /// whose member's tools are not published yet) stages its reason this
    /// way, so this answers whether that owner still holds them.
    pub fn registration_run_start_hold_staged(
        &self,
        session_id: &SessionId,
        reason: super::RunStartHoldReason,
    ) -> bool {
        self.registration_run_start_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .is_some_and(|reasons| reasons.contains(&reason.dsl()))
    }

    /// The run-start holds `session_id`'s registration applies (#1500).
    /// Read under the session's mutation gate.
    pub(super) fn registration_run_start_holds(
        &self,
        session_id: &SessionId,
    ) -> std::collections::BTreeSet<crate::meerkat_machine::dsl::RunStartHoldReason> {
        self.registration_run_start_holds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Request cancellation at the next safe boundary for the currently-running turn.
    pub async fn cancel_after_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        self.execute_meerkat_machine_command(
            None,
            MeerkatMachineCommand::CancelAfterBoundary {
                session_id: session_id.clone(),
            },
        )
        .await
        .map_err(MeerkatMachine::driver_error_from_command_error)
        .map(|_| ())
    }

    /// Cooperative boundary cancel for a host-materialized member, fenced to
    /// the exact registered host residency under the session mutation gate.
    /// A delayed controller command can therefore never target a replacement
    /// host incarnation that reused the same session/member tuple.
    pub async fn cancel_after_boundary_for_member_incarnation(
        &self,
        session_id: &SessionId,
        expected_member: &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
    ) -> Result<(), RuntimeDriverError> {
        self.cancel_after_boundary_inner_for_incarnation(
            session_id,
            Some(expected_member),
            true,
            None,
        )
        .await
        .map(|_| ())
    }

    /// Bridge cooperative cancel whose `None` target is an exact peer-only
    /// authority claim. The stable residency slot is held through the runtime
    /// effect, preventing a peer-only command from overtaking a placed-member
    /// install on the same session id.
    pub async fn cancel_after_boundary_for_optional_member_incarnation(
        &self,
        session_id: &SessionId,
        expected_member: Option<
            &meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation,
        >,
    ) -> Result<(), RuntimeDriverError> {
        self.cancel_after_boundary_inner_for_incarnation(session_id, expected_member, true, None)
            .await
            .map(|_| ())
    }

    /// Cooperative cancel admitted only while `expected_run_id` remains the
    /// machine-owned current run. The compare, generated stage, and exact
    /// attachment capture share M; the callback then follows the existing
    /// process-owned boundary dispatch path.
    pub async fn cancel_after_boundary_run_if_current(
        &self,
        session_id: &SessionId,
        expected_run_id: &meerkat_core::RunId,
    ) -> Result<bool, RuntimeDriverError> {
        self.cancel_after_boundary_inner_for_incarnation(
            session_id,
            None,
            false,
            Some(expected_run_id),
        )
        .await
    }

    /// Realize pending-input abandonment after the machine has already entered
    /// the Retired terminal phase.
    pub async fn abandon_retired_pending_inputs(
        &self,
        session_id: &SessionId,
        reason: impl Into<String>,
    ) -> Result<usize, RuntimeDriverError> {
        self.abandon_retired_pending_inputs_inner(session_id, reason.into(), None)
            .await
    }

    /// Deadline-aware retirement cleanup. The absolute deadline bounds only
    /// this caller's acknowledgement wait; a publication callback that
    /// outlives it remains owned by the process dispatch and exact durable
    /// outbox.
    pub async fn abandon_retired_pending_inputs_before(
        &self,
        session_id: &SessionId,
        reason: impl Into<String>,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<usize, RuntimeDriverError> {
        self.abandon_retired_pending_inputs_inner(session_id, reason.into(), Some(deadline))
            .await
    }

    async fn abandon_retired_pending_inputs_inner(
        &self,
        session_id: &SessionId,
        reason: String,
        deadline: Option<meerkat_core::time_compat::Instant>,
    ) -> Result<usize, RuntimeDriverError> {
        let state = self
            .existing_session_runtime_state(session_id)
            .await
            .unwrap_or(RuntimeState::Destroyed);
        if state != RuntimeState::Retired {
            return Err(RuntimeDriverError::NotReady { state });
        }

        let gate_guard = self
            .lock_current_durability_ready_session_mutation_gate(session_id)
            .await?;

        let (runtime_id, driver, completions, mutation_gate, publication_handle) = {
            let sessions = self.sessions.read().await;
            let entry = sessions
                .get(session_id)
                .ok_or(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                })?;
            (
                entry.runtime_id.clone(),
                entry.driver.clone(),
                entry.completions.clone(),
                entry.mutation_gate.clone(),
                entry.publication_handle(),
            )
        };

        // The abandonment and its durable write run detached, owning M and the
        // two announcements: a caller dropped while that write is in flight
        // cannot lose the notification of a write that commits later, nor
        // the pass for the answers that write made owed. The detached work
        // hands back M before the announcements, so an abandoned hand-back
        // releases M first, then tells, then starts the pass.
        // The pass is bound here, under M: it acts on the registration this
        // sweep ends.
        let mut peer_end_answers = self.owed_peer_end_answer_pass(session_id).await;
        let abandonment = crate::tokio::spawn({
            let driver = Arc::clone(&driver);
            let completions = Arc::clone(&completions);
            let reason = reason.clone();
            let mut runless_terminal = self.runless_terminal_announcement();
            async move {
                let outcome = Self::abandon_retired_pending_inputs_owing(
                    &driver,
                    &completions,
                    reason,
                    &mut runless_terminal,
                    &mut peer_end_answers,
                )
                .await;
                (gate_guard, runless_terminal, peer_end_answers, outcome)
            }
        });
        let (gate_guard, mut runless_terminal, mut peer_end_answers, outcome) =
            abandonment.await.map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "retired pending-input abandonment for session {session_id} failed: {error}"
                ))
            })?;
        let prepared = outcome.and_then(|(abandoned, terminal_batches)| {
            let dispatch = match publication_handle {
                Some(publication_handle) => {
                    Some(self.prepare_runless_terminal_publication_dispatch(
                        &driver,
                        &completions,
                        &mutation_gate,
                        publication_handle,
                    )?)
                }
                None => None,
            };
            Ok((abandoned, terminal_batches, dispatch))
        });
        drop(gate_guard);
        // Every native guard is released: tell the abandonment now, before
        // its publication and before any error returns. Entering retirement
        // abandons nothing here and tells nothing.
        runless_terminal.release();
        let (abandoned, terminal_batches, dispatch) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                // The sweep failed after its durable step committed (its
                // archival failed, or its publication could not be
                // prepared), or its durable step did not commit. What a
                // committed sweep made owed is sent before the error is
                // answered; one that did not commit owes no pass.
                peer_end_answers.release().await;
                return Err(error);
            }
        };

        // The dispatch publishes every committed directed batch with its
        // nondirected siblings; its start permit is sent before anything is
        // awaited. A batch with no directed recipient has no outbox, so
        // neither the dispatch nor the convergence ever resolves it: it is
        // resolved before either is awaited, so a directed publication that
        // fails or outlives the deadline still leaves its waiters answered.
        // The first error is returned once both are done.
        let dispatch = dispatch.map(|(result_rx, start_tx)| {
            if let Some(start_tx) = start_tx {
                let _ = start_tx.send(());
            }
            result_rx
        });
        let nondirected = terminal_batches
            .into_iter()
            .filter(|batch| !batch.is_directed())
            .collect::<Vec<_>>();
        let nondirected_result =
            crate::control_plane::publish_and_resolve_runless_runtime_terminations_before(
                &driver,
                Some(&completions),
                None,
                &nondirected,
                &reason,
                deadline,
            )
            .await;
        let directed_result = match dispatch {
            Some(result_rx) => {
                self.await_runless_terminal_publication_dispatch(&runtime_id, result_rx, deadline)
                    .await
            }
            None => {
                crate::control_plane::converge_known_committed_runless_runtime_terminations_before(
                    &driver,
                    Some(&completions),
                    None,
                    deadline,
                )
                .await
            }
        };
        // The sweep ended the session for the peer records the machine held
        // marked (a run cancelled after the retire marks the input a
        // committed round of it had applied): what the sweep made owed is
        // sent now, whatever the publication of the inputs it ended
        // answered, since no completion bridge is left for such an input.
        // The pass is the sweep's own: owed at its durable commit and run
        // by the machine's cleanup runtime, so a caller dropped at any
        // point after that commit leaves it running or starts it.
        peer_end_answers.release().await;
        directed_result.and(nondirected_result)?;
        Ok(abandoned)
    }

    /// The durable step of [`Self::abandon_retired_pending_inputs`], run by the
    /// detached work that holds the session's M: abandon every pending input
    /// of the retired session, owing `runless_terminal` when the abandonment
    /// commits, and, when a later step fails, as a conservative re-observation
    /// after a possibly committed transition. `peer_end_answers` is owed
    /// where the abandonment is committed, and only there. Returns the
    /// abandoned count and the committed terminal batches, which name the
    /// inputs whose waiters the abandonment terminates and each directed
    /// batch's outbox owner.
    async fn abandon_retired_pending_inputs_owing(
        driver: &SharedDriver,
        completions: &SharedCompletionRegistry,
        reason: String,
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
        peer_end_answers: &mut super::OwedPeerEndAnswerPass,
    ) -> Result<
        (
            usize,
            Vec<crate::meerkat_machine::driver::RunlessTerminalBatch>,
        ),
        RuntimeDriverError,
    > {
        let mut driver = driver.lock().await;
        // Inputs a store-owned durable-tail recovery consumed are not
        // pending: adopt them before this sweep names its batch.
        driver
            .adopt_durable_consumed_inputs(Some(completions))
            .await?;
        let completion_input_ids = driver.as_driver().active_input_ids();
        let prepared = driver.prepare_runless_runtime_terminated_interaction_outboxes(
            &completion_input_ids,
            reason,
        )?;
        let abandoned = match driver
            .abandon_pending_inputs_owing_peer_end_answers(
                crate::input_state::InputAbandonReason::Retired,
                peer_end_answers,
            )
            .await
        {
            Ok(abandoned) => abandoned,
            Err(error) => {
                driver.rollback_prepared_runless_interaction_terminal_outboxes(prepared);
                // The abandonment may have committed before a later step (its
                // archival) failed, or left its commit uncertain: when inputs
                // left the active set, a conservative re-observation after a
                // possibly committed transition is owed, and the error stands.
                // The pass for peer answers is not conservative: the driver
                // owed it only if the commit landed.
                if driver.as_driver().active_input_ids().len() < completion_input_ids.len() {
                    runless_terminal.owe();
                }
                return Err(error);
            }
        };
        if abandoned > 0 {
            runless_terminal.owe();
        }
        let terminal_batches =
            crate::meerkat_machine::driver::DriverEntry::commit_prepared_runless_interaction_terminal_outboxes(prepared);
        Ok((abandoned, terminal_batches))
    }

    /// Abandon every input `session_id` holds queued, in either lane, at one
    /// cancel point, and report the run the machine records as current there.
    ///
    /// The cancel point is one hold of the session mutation gate, the gate
    /// the runtime loop holds to stage queued input into a run. While it is
    /// held nothing is staged, so the snapshot of the current run and the
    /// queued inputs is exact, and each queued input is abandoned through the
    /// machine's `AbandonInput` transition before any of them could start.
    /// Input admitted after the gate is released is never named here, so it
    /// is never touched.
    ///
    /// The current run is left running: the caller cancels exactly that run
    /// (for example with [`Self::cancel_after_boundary_run_if_current`]). A run
    /// started after the cancel point comes from input admitted after it.
    ///
    /// Returns `Ok(None)` when the session is not registered.
    pub async fn abandon_queued_inputs_at_cancel_point(
        &self,
        session_id: &SessionId,
        reason: impl Into<String>,
    ) -> Result<Option<AdmittedWork>, RuntimeDriverError> {
        let reason = reason.into();
        let driver = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(None);
            };
            entry.driver.clone()
        };
        let gate_guard = match self
            .lock_current_session_driver_gate(session_id, &driver)
            .await
        {
            Ok(gate_guard) => gate_guard,
            Err(
                RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                }
                | RuntimeDriverError::Destroyed,
            ) => return Ok(None),
            Err(error) => return Err(error),
        };
        let (runtime_id, completions, mutation_gate, publication_handle, dsl_authority) = {
            let sessions = self.sessions.read().await;
            let Some(entry) = sessions.get(session_id) else {
                return Ok(None);
            };
            (
                entry.runtime_id.clone(),
                entry.completions.clone(),
                entry.mutation_gate.clone(),
                entry.publication_handle(),
                Arc::clone(&entry.dsl_authority),
            )
        };

        // The abandonments and their durable writes run detached, owning M and
        // the runless-terminal announcement: a caller dropped while a write is
        // in flight cannot lose the notification of a write that commits
        // later. The detached work hands back M before the announcement, so an
        // abandoned hand-back releases M first and then tells.
        let abandonment = crate::tokio::spawn({
            let driver = Arc::clone(&driver);
            let completions = Arc::clone(&completions);
            let reason = reason.clone();
            let mut runless_terminal = self.runless_terminal_announcement();
            async move {
                let outcome = Self::abandon_queued_inputs_owing(
                    &driver,
                    &completions,
                    &dsl_authority,
                    reason,
                    &mut runless_terminal,
                )
                .await;
                (gate_guard, runless_terminal, outcome)
            }
        });
        let (gate_guard, mut runless_terminal, (current_run, abandoned, failure)) =
            abandonment.await.map_err(|error| {
                RuntimeDriverError::Internal(format!(
                    "queued-input cancel point for session {session_id} failed: {error}"
                ))
            })?;

        let dispatch = match publication_handle.clone() {
            Some(publication_handle)
                if abandoned
                    .iter()
                    .any(|(_, candidate_owner_input_id)| candidate_owner_input_id.is_some()) =>
            {
                self.prepare_runless_terminal_publication_dispatch(
                    &driver,
                    &completions,
                    &mutation_gate,
                    publication_handle,
                )
                .map(Some)
            }
            _ => Ok(None),
        };
        drop(gate_guard);
        // Every native guard is released: tell the committed abandonments
        // now, before their publication and before any error returns.
        runless_terminal.release();
        let dispatch = dispatch?;

        if let Some((result_rx, start_tx)) = dispatch {
            if let Some(start_tx) = start_tx {
                let _ = start_tx.send(());
            }
            self.await_runless_terminal_publication_dispatch(&runtime_id, result_rx, None)
                .await?;
        }
        for (input_id, candidate_owner_input_id) in &abandoned {
            if candidate_owner_input_id.is_some() && publication_handle.is_some() {
                // Published by the dispatch above.
                continue;
            }
            crate::control_plane::publish_and_resolve_runless_runtime_termination_before(
                &driver,
                Some(&completions),
                None,
                std::slice::from_ref(input_id),
                candidate_owner_input_id.as_ref(),
                &reason,
                None,
            )
            .await?;
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(Some(AdmittedWork {
            current_run,
            queued_inputs: abandoned
                .into_iter()
                .map(|(input_id, _)| input_id)
                .collect(),
        }))
    }

    /// The durable step of [`Self::abandon_queued_inputs_at_cancel_point`], run
    /// by the detached work that holds the session's M: abandon every queued
    /// input in admission order, owing `runless_terminal` for each abandonment
    /// that commits, and, when a step after an abandonment fails, as a
    /// conservative re-observation after a possibly committed transition.
    /// Returns the current run, the abandoned inputs with the candidate owners
    /// of their committed terminal outboxes, and the first failure, which
    /// stops the walk.
    async fn abandon_queued_inputs_owing(
        driver: &SharedDriver,
        completions: &SharedCompletionRegistry,
        dsl_authority: &Arc<std::sync::Mutex<dsl::MeerkatMachineAuthority>>,
        reason: String,
        runless_terminal: &mut super::RunlessTerminalAnnouncement,
    ) -> (
        Option<meerkat_core::lifecycle::RunId>,
        Vec<(InputId, Option<InputId>)>,
        Option<RuntimeDriverError>,
    ) {
        use crate::input_state::InputAbandonReason;

        let mut driver_guard = driver.lock().await;
        // Inputs a store-owned durable-tail recovery consumed are not
        // queued: adopt them before this sweep reads the lane.
        if let Err(error) = driver_guard
            .adopt_durable_consumed_inputs(Some(completions))
            .await
        {
            return (None, Vec::new(), Some(error));
        }
        let (current_run, lane) = {
            let authority = dsl_authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = authority.state();
            let mut lane = state
                .input_lane
                .keys()
                .map(|key| {
                    let seq = state
                        .input_admission_seq
                        .get(key)
                        .copied()
                        .unwrap_or(u64::MAX);
                    (seq, key.clone())
                })
                .collect::<Vec<_>>();
            lane.sort();
            (
                super::dsl_authority::current_run_id_from_authority(&authority),
                lane,
            )
        };
        // Each input is abandoned with its own terminal carrier, so an error
        // leaves every input before it consistently terminal; the error is
        // returned after those are published.
        let mut abandoned: Vec<(InputId, Option<InputId>)> = Vec::new();
        let mut failure = None;
        for (_, key) in lane {
            let input_id = match uuid::Uuid::parse_str(&key) {
                Ok(uuid) => InputId(uuid),
                Err(error) => {
                    failure = Some(RuntimeDriverError::Internal(format!(
                        "queued input lane key {key:?} is not an input id: {error}"
                    )));
                    break;
                }
            };
            let prepared = match driver_guard
                .prepare_sole_runless_runtime_termination(&input_id, reason.clone())
            {
                Ok(prepared) => prepared,
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            };
            match driver_guard
                .abandon_queued_input(&input_id, InputAbandonReason::Cancelled)
                .await
            {
                Ok(true) => {
                    let candidate_owner_input_id =
                        crate::meerkat_machine::driver::DriverEntry::commit_prepared_sole_runless_termination(
                            prepared,
                        );
                    runless_terminal.owe();
                    abandoned.push((input_id, candidate_owner_input_id));
                }
                // Lane membership is the queued phase, and nothing leaves the
                // lane while the gate is held; an input that is not queued has
                // no queued work to abandon.
                Ok(false) => {
                    driver_guard.rollback_prepared_sole_runless_termination(prepared);
                }
                Err(error) => {
                    driver_guard.rollback_prepared_sole_runless_termination(prepared);
                    // The abandonment may have committed before a later step
                    // (its archival) failed, or left its commit uncertain:
                    // when the input left the active set, a conservative
                    // re-observation after a possibly committed transition is
                    // owed, and the error stands.
                    if !driver_guard
                        .as_driver()
                        .active_input_ids()
                        .contains(&input_id)
                    {
                        runless_terminal.owe();
                    }
                    failure = Some(error);
                    break;
                }
            }
        }
        (current_run, abandoned, failure)
    }

    /// Stage a durable session visibility filter through the machine-owned visibility state.
    pub async fn stage_persistent_filter(
        &self,
        session_id: &SessionId,
        filter: meerkat_core::ToolFilter,
        witnesses: std::collections::BTreeMap<
            meerkat_core::ToolName,
            meerkat_core::ToolVisibilityWitness,
        >,
    ) -> Result<meerkat_core::ToolScopeRevision, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::StagePersistentFilter {
                    session_id: session_id.clone(),
                    filter,
                    witnesses,
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::VisibilityRevision(revision) => Ok(revision),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected MeerkatMachineCommandResult for stage_persistent_filter: {other:?}"
            ))),
        }
    }

    /// Record durable deferred-tool visibility intent through the machine seam.
    pub async fn request_deferred_tools(
        &self,
        session_id: &SessionId,
        authorities: Vec<meerkat_core::DeferredToolLoadAuthority>,
    ) -> Result<meerkat_core::ToolScopeRevision, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::RequestDeferredTools {
                    session_id: session_id.clone(),
                    authorities,
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::VisibilityRevision(revision) => Ok(revision),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected MeerkatMachineCommandResult for request_deferred_tools: {other:?}"
            ))),
        }
    }

    /// Publish the committed visible tool set through the machine dispatch.
    ///
    /// Routes the visibility publication through the canonical command path,
    /// enforcing session-existence and Destroyed guards per the TLA+
    /// `VisibleSurfacesMatchAppliedStateInvariant`.
    ///
    /// Returns the validated visibility state on success.
    pub async fn publish_committed_visible_set(
        &self,
        session_id: &SessionId,
        visibility_state: meerkat_core::SessionToolVisibilityState,
    ) -> Result<meerkat_core::SessionToolVisibilityState, RuntimeDriverError> {
        match self
            .execute_meerkat_machine_command(
                None,
                MeerkatMachineCommand::PublishCommittedVisibleSet {
                    session_id: session_id.clone(),
                    visibility_state: Box::new(visibility_state),
                },
            )
            .await
            .map_err(MeerkatMachine::driver_error_from_command_error)?
        {
            MeerkatMachineCommandResult::VisibilityPublished(state) => Ok(state),
            other => Err(RuntimeDriverError::Internal(format!(
                "unexpected MeerkatMachineCommandResult for publish_committed_visible_set: {other:?}"
            ))),
        }
    }

    /// Install the runtime-owned shell seam for live LLM reconfiguration.
    pub fn set_session_llm_reconfigure_host(&self, host: Arc<dyn SessionLlmReconfigureHost>) {
        *self
            .llm_reconfigure_host
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(host);
        // Publish readiness to every model-routing handle this machine has
        // already handed out. Bindings are prepared per session, often before
        // the surface installs its host, so the flag has to be shared rather
        // than snapshotted.
        self.reconfigure_host_ready
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// The shell host installed for live LLM reconfiguration, if any.
    ///
    /// The machine holds one host, and
    /// [`Self::set_session_llm_reconfigure_host`] replaces it. A composition
    /// that installs a host on a machine that may already have one reads the
    /// standing host here first, so its own host can hand that one the
    /// sessions its own service does not hold.
    #[must_use]
    pub fn session_llm_reconfigure_host(&self) -> Option<Arc<dyn SessionLlmReconfigureHost>> {
        self.llm_reconfigure_host
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Whether this concrete adapter has a shell host capable of realizing
    /// live session LLM reconfiguration.
    ///
    /// Generic runtime-turn application is a separate capability: callers
    /// must require both before admitting a per-turn LLM identity override.
    #[must_use]
    pub fn has_session_llm_reconfigure_host(&self) -> bool {
        self.llm_reconfigure_host
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    // NOTE: Realtime-attachment public API was removed as part of
    // the realtime/live-topology DSL plane deletion.
    // Provider session lifecycle now lives outside MeerkatMachine (live-adapter MVP).
}

/// The scoped destination an attached recovery requires, checked under the
/// recovery's own session mutation gate.
struct ExpectedScopedContext<'a> {
    registration: &'a RuntimeSessionRegistrationWitness,
    binding: String,
    generation: u64,
    /// The agent mandate the registration must be bound to (`None`: unbound).
    mandate: Option<&'a super::SessionAgentMandate>,
}
