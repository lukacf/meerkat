//! EphemeralRuntimeDriver -- in-memory runtime driver for ephemeral sessions.
//!
//! Implements `RuntimeDriver` with:
//! - Input acceptance with validation, policy resolution, dedup, supersession
//! - Input lifecycle transitions driven directly through the MeerkatMachine
//!   DSL authority (`input_phases` + associated transitions); `InputState`
//!   carries only shell-mirror metadata (history, timestamps, cached terminal
//!   outcome, compatibility retry counter)
//! - Machine-owned FIFO lanes with payload hydration from the input ledger
//! - S24 ephemeral recovery
//! - S25 retire/reset/destroy lifecycle operations

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, RwLock as StdRwLock};

use chrono::Utc;
#[cfg(test)]
use meerkat_core::SessionId;
use meerkat_core::lifecycle::{InputId, RunBoundaryReceipt, RunId};
use meerkat_core::types::HandlingMode;

use crate::accept::{
    AcceptOutcome, AdmissionPlan, AdmissionQueueAction, CoarseAdmissionFlags,
    ExistingQueuedAdmissionAction, MachineAdmissionAuthority, RejectReason, ResolvedAdmission,
};
use crate::identifiers::{IdempotencyKey, LogicalRuntimeId, PolicyVersion};
use crate::ingress_types::{
    ContentShape, RequestId, ReservationKey, RuntimeInputProjection, RuntimeInputSemantics,
};
use crate::input::Input;
use crate::input_ledger::InputLedger;
use crate::input_state::{
    InputAbandonReason, InputLifecycleState, InputState, InputStateHistoryEntry,
    InputStatePersistenceRecord, InputStateSeed, InputTerminalOutcome, PolicySnapshot,
    StoredInputState,
};
use crate::meerkat_machine::dsl as mm_dsl;
use crate::policy::PolicyDecision;
use crate::runtime_event::{
    InputLifecycleEvent, RuntimeEvent, RuntimeEventEnvelope, RuntimeStateChangeEvent,
};
use crate::runtime_state::RuntimeState;
use crate::store::MachineLifecycleBindingFacts;
use crate::traits::{RecoveryReport, ResetReport, RetireReport, RuntimeDriverError};

/// Typed post-admission signal that the runtime loop should act on.
///
/// Replaces the boolean `wake_requested` / `process_requested` flags with
/// an ordered enum where each variant is strictly stronger than the previous.
/// The driver accumulates the maximum signal across ingress effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PostAdmissionSignal {
    /// No action needed.
    None,
    /// Wake the runtime loop to process queued work (idle → running).
    WakeLoop,
    /// Interrupt cooperative yielding points within an active turn.
    ///
    /// This is weaker than immediate processing but still stronger than a
    /// plain wake. The current ingress authority no longer emits this
    /// independently, but the runtime/control seam still uses the noun and the
    /// stronger `RequestImmediateProcessing` implies it.
    InterruptYielding,
    /// Request immediate steer/checkpoint processing within the current turn.
    /// Implies WakeLoop — strictly strongest.
    RequestImmediateProcessing,
}

impl PostAdmissionSignal {
    /// Whether the runtime loop should be woken.
    pub fn should_wake(self) -> bool {
        self >= Self::WakeLoop
    }

    /// Whether cooperative yield points should be interrupted.
    pub fn should_interrupt_yielding(self) -> bool {
        self >= Self::InterruptYielding
    }

    /// Whether immediate in-turn processing was requested.
    pub fn should_process_immediately(self) -> bool {
        self == Self::RequestImmediateProcessing
    }
}

/// Shared coarse runtime control projection owned by the checked-in
/// `MeerkatMachine` and borrowed by concrete driver shells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeControlProjection {
    pub(crate) phase: RuntimeState,
    pub(crate) current_run_id: Option<RunId>,
    pub(crate) pre_run_phase: Option<RuntimeState>,
}

impl Default for RuntimeControlProjection {
    fn default() -> Self {
        Self {
            phase: RuntimeState::Idle,
            current_run_id: None,
            pre_run_phase: None,
        }
    }
}

struct AdmissionValidationFacts<'a> {
    input_kind: crate::identifiers::InputKind,
    input_origin: &'a crate::input::InputOrigin,
    durability: crate::input::InputDurability,
    peer_handling_mode_valid: bool,
    peer_response_terminal_structurally_valid: bool,
    peer_response_terminal_observed_status: mm_dsl::PeerResponseTerminalObservedStatus,
}

#[derive(Debug, Clone, Default)]
pub struct ReplayQueuedContributorsPlan {
    pub queue_work_ids: Vec<InputId>,
    pub steer_work_ids: Vec<InputId>,
    pub notice_kind: &'static str,
}

/// How many undrained runtime events a driver keeps. The doc comments of
/// `drain_events` on both drivers state this number.
const UNDRAINED_EVENT_BOUND: usize = 256;

/// A driver's record of the runtime events nobody has drained yet: the
/// newest [`UNDRAINED_EVENT_BOUND`] of them, oldest first.
///
/// A driver records events for as long as its session lives, and a host need
/// not drain them, so the record is bounded: an event recorded at the bound
/// drops the oldest undrained one. What the record holds is always the most
/// recently recorded events, in recording order.
///
/// `recorded` counts every event recorded and not rolled back, drained or
/// not. A rollback snapshot keeps that count ([`RecordedEventsMark`]) in
/// place of a copy of the events, and its restore drops the events recorded
/// after it.
#[derive(Clone, Default)]
struct RecordedEvents {
    undrained: VecDeque<RuntimeEventEnvelope>,
    recorded: u64,
}

/// How many events a driver had recorded when a rollback snapshot was taken.
#[derive(Clone, Copy)]
struct RecordedEventsMark(u64);

impl RecordedEvents {
    fn push(&mut self, envelope: RuntimeEventEnvelope) {
        if self.undrained.len() >= UNDRAINED_EVENT_BOUND {
            self.undrained.pop_front();
        }
        self.undrained.push_back(envelope);
        self.recorded = self.recorded.saturating_add(1);
    }

    fn mark(&self) -> RecordedEventsMark {
        RecordedEventsMark(self.recorded)
    }

    /// Drops the events recorded after `mark`, which are the newest ones
    /// and so sit at the back of the record. Nothing comes back: not an
    /// event recorded before the mark that the bound has dropped since, and
    /// not one a drain has handed out.
    fn roll_back_to(&mut self, mark: RecordedEventsMark) {
        let recorded_since = self.recorded.saturating_sub(mark.0);
        let dropped = usize::try_from(recorded_since).unwrap_or(usize::MAX);
        let kept = self.undrained.len().saturating_sub(dropped);
        self.undrained.truncate(kept);
        self.recorded = self.recorded.min(mark.0);
    }

    fn drain(&mut self) -> Vec<RuntimeEventEnvelope> {
        std::mem::take(&mut self.undrained).into()
    }
}

#[derive(Clone)]
pub(crate) struct EphemeralDriverRollbackSnapshot {
    control_projection: RuntimeControlProjection,
    dsl_snapshot: mm_dsl::MeerkatMachineAuthoritySnapshot,
    ledger: InputLedger,
    /// The count of events recorded so far, not a copy of them: restoring
    /// the snapshot drops the events recorded after it.
    events: RecordedEventsMark,
    post_admission_signal: PostAdmissionSignal,
    handling_mode: HashMap<InputId, HandlingMode>,
    runtime_semantics: HashMap<InputId, RuntimeInputSemantics>,
    primitive_projection: HashMap<InputId, RuntimeInputProjection>,
    is_prompt_set: std::collections::HashSet<InputId>,
    content_shape: HashMap<InputId, ContentShape>,
    request_id: HashMap<InputId, Option<RequestId>>,
    reservation_key: HashMap<InputId, Option<ReservationKey>>,
    policy_snapshot: HashMap<InputId, PolicyDecision>,
    admission_order: HashSet<InputId>,
    live_boundary_join_witnesses: HashMap<InputId, meerkat_core::CoreBoundaryDeliveryWitness>,
    staged_retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
}

/// The driver's slot for the retained work identity of its last staged work
/// context. Cloning copies the current value, so an isolated driver clone
/// keeps its own slot. A poisoned lock still holds a plain `Option` with no
/// invariant to break, so reads and writes both recover its value.
#[derive(Default)]
struct StagedRetainedWork(
    std::sync::Mutex<Option<meerkat_core::retained_work::RetainedWorkIdentity>>,
);

impl StagedRetainedWork {
    fn get(&self) -> Option<meerkat_core::retained_work::RetainedWorkIdentity> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set(&self, identity: Option<meerkat_core::retained_work::RetainedWorkIdentity>) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = identity;
    }
}

impl Clone for StagedRetainedWork {
    fn clone(&self) -> Self {
        Self(std::sync::Mutex::new(self.get()))
    }
}

/// Ephemeral runtime driver -- all state in-memory.
#[derive(Clone)]
pub struct EphemeralRuntimeDriver {
    work_authorization_host: crate::input_authority::NativeWorkAuthorizationSlot,
    executor_supports_work_authorization: bool,
    work_durability_health: Option<crate::meerkat_machine::DurabilityHealthHandle>,
    /// Whether a durable store, not only this live state, holds idempotency.
    durable_replay_authority: bool,
    /// The hosting domain of this runtime's store, when its claims are
    /// cross-process: with the staged run's owner session it is the passive
    /// scope a consent approval admitted in that run commits.
    consent_scope_domain: Option<meerkat_core::session_hosting::HostingDomainRef>,
    /// A lineage clone of the registration's hosting claim. A work context
    /// staged with a consent scope carries a clone of it, which a consent
    /// candidate admitted under that context keeps while it holds custody.
    consent_hosting: Option<meerkat_core::session_hosting::HostingClaim>,
    runtime_id: LogicalRuntimeId,
    /// Shared coarse runtime projection owned by the machine/session entry.
    ///
    /// The concrete driver may read and realize this state, but it is not the
    /// semantic owner of the lifecycle tuple.
    control: Arc<StdRwLock<RuntimeControlProjection>>,
    ledger: InputLedger,
    /// The newest undrained runtime events (see [`Self::drain_events`]).
    events: RecordedEvents,
    /// Bumped on every input accepted into the ledger, so a waiter for an
    /// admission (see `MeerkatMachine::wait_input_admitted_by_idempotency_key`)
    /// is woken by the admission itself rather than re-reading on a timer.
    admissions: Arc<crate::tokio::sync::watch::Sender<u64>>,
    /// Bumped on every committed step of an admitted input's lifecycle (its
    /// run association, a phase step or its terminal), so a waiter for an
    /// input's next step (see `MeerkatMachine::cancel_input_if_present`) is
    /// woken by the commit itself rather than re-reading on a timer.
    input_transitions: Arc<crate::tokio::sync::watch::Sender<u64>>,
    /// Typed post-admission signal replacing boolean wake/process flags.
    ///
    /// Accumulates the strongest signal across all ingress effects since last
    /// drain. `RequestImmediateProcessing` is strictly stronger than `WakeLoop`.
    post_admission_signal: PostAdmissionSignal,
    /// Shared session-owned DSL authority for ingress semantics (queue/steer
    /// lanes, input phases, admission ordering).
    dsl: DslAuthority,
    /// Session-scoped staged -> executing window record for out-of-band
    /// health reads. Mechanical shell state created here and shared with the
    /// machine's session entry (like `control`); the runtime loop arms it at
    /// the durable `StageForRun` commit. See the void condition on
    /// [`crate::run_progress::SharedRunStartWindowCell`].
    run_start_window: crate::run_progress::SharedRunStartWindowCell,
    /// Per-input admission metadata with no DSL home (content shape,
    /// correlation IDs, policy snapshot, handling mode). These are pure
    /// shell mechanics — they feed observability and queue routing, never
    /// decide semantics.
    handling_mode: HashMap<InputId, HandlingMode>,
    runtime_semantics: HashMap<InputId, RuntimeInputSemantics>,
    primitive_projection: HashMap<InputId, RuntimeInputProjection>,
    is_prompt_set: std::collections::HashSet<InputId>,
    content_shape: HashMap<InputId, ContentShape>,
    request_id: HashMap<InputId, Option<RequestId>>,
    reservation_key: HashMap<InputId, Option<ReservationKey>>,
    policy_snapshot: HashMap<InputId, PolicyDecision>,
    /// Live input ids participating in the generated admission-sequence
    /// ordering. The generated `input_admission_seq` is the order authority;
    /// this set is only a bounded membership index and supports O(1) terminal
    /// removal.
    admission_order: HashSet<InputId>,
    /// Core delivery witness of every durable Steer input joined to the
    /// current run (`JoinLiveBoundaryDurableAppend`). The generated join maps
    /// own which inputs are joined; this shell map only carries the runner's
    /// typed apply fact to the run terminal, where
    /// `ResolveLiveBoundaryDurableAppendJoin` consumes it.
    live_boundary_join_witnesses: HashMap<InputId, meerkat_core::CoreBoundaryDeliveryWitness>,
    /// The retained work identity minted for the last successfully staged
    /// work context (`batch_work_authorization`), so a producer dispatched in
    /// that run can be admitted against the exact batch the driver staged.
    /// It names its run; a stale value fails the caller's active-run check.
    /// Passive data, never permission.
    staged_retained_work: StagedRetainedWork,
    /// Order of the durable-class live-boundary Steer work of this session.
    /// Shared with clones (rollback snapshots never restore it): it tracks
    /// live ingress tasks, not runtime state.
    durable_steer_order: Arc<DurableSteerOrder>,
    /// When each kept retained-resume row the machine holds for its
    /// controller (`input_controller_holds`) was first answered "cannot say
    /// now" in this registration, and when the held rows were last asked
    /// again. Shell timing only: the machine owns which rows are held; the
    /// runtime loop paces its re-asks by it and ends a row whose budget ran
    /// out. Rollback snapshots never restore it.
    controller_hold_clock: ControllerHoldClock,
    /// When this registration's driver applied the machine's mark of the run
    /// it keeps resumable (`resumable_run_id`), with that run. Shell timing
    /// only, for a host that reads how long the run has waited: the machine
    /// owns which run is marked, the stamp counts only while the machine's
    /// mark names its run, and no decision reads it.
    resumable_mark_clock: Option<(RunId, meerkat_core::time_compat::Instant)>,
    /// What the undecided rounds of the run the machine holds for its
    /// admission were in this registration (`resumed_run_admission_hold`):
    /// written in the step that holds the run, after the machine accepted
    /// the hold. Diagnostics only, for a host that reads the held run: the
    /// machine alone says whether a run is held and which, the note counts
    /// only while the machine's hold names its run, and no decision reads
    /// it.
    resumed_run_admission_note: Option<crate::resumed_run_admission::UndecidedRoundsNote>,
}

/// The timing of the machine's controller holds of one registration (see
/// `EphemeralRuntimeDriver::controller_hold_clock`).
#[derive(Clone, Debug, Default)]
struct ControllerHoldClock {
    /// Each held row's first "cannot say now" answer in this registration:
    /// the start of its budget
    /// ([`crate::retained_work::CONTROLLER_HOLD_BUDGET`]).
    first_unanswered: HashMap<InputId, meerkat_core::time_compat::Instant>,
    /// When the held rows were last asked again, or first held; the next
    /// ask is [`crate::retained_work::CONTROLLER_HOLD_RETRY_DELAY`] later.
    last_asked: Option<meerkat_core::time_compat::Instant>,
}

/// The kind of a kept input, admitted before a stop or a restart, whose
/// controller client did not survive the store
/// (`EphemeralRuntimeDriver::kept_inputs_without_client`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeptInputKind {
    /// A resume of retained work: its row carries the retained-resume
    /// record. Its host is asked with the record's evidence
    /// (`NativeWorkAuthorizationHost::authenticate_retained_resume`); held,
    /// it is asked again once per pause and refused once its budget ran out.
    RetainedResume,
    /// A governed input admitted under an authority association of its own
    /// (a governed prompt). Its host is asked with its stored association
    /// (`NativeWorkAuthorizationHost::authenticate_kept_original`); held, it
    /// is asked again at each wake of the runtime loop and at the session's
    /// next registration, never on a timer, and never refused for its time.
    KeptOriginal,
}

impl KeptInputKind {
    /// The kind of `row`, when it is governed work whose client can be asked
    /// for again.
    fn of(row: &InputState) -> Option<Self> {
        if row.retained_resume.is_some() {
            Some(Self::RetainedResume)
        } else if !row.authority_contributors.is_empty() {
            Some(Self::KeptOriginal)
        } else {
            None
        }
    }
}

/// Session-local order of durable-class live-boundary Steer deliveries.
///
/// Each boundary of a running run has one durable claim, so durable Steer
/// inputs prepare one at a time, oldest first in the steer lane: the
/// preparing one holds the claim for the lane. Once the runner has parked at
/// the boundary, the holder's work joins its own input and every durable
/// Steer waiting behind it in the lane to the run and publishes them
/// together. A durable Steer whose live-boundary work finds an older durable
/// Steer still in the lane waits until that one's work settles, then reads
/// the lane again: if the holder joined it, it is done; if it is still
/// queued it prepares for the next boundary; and if an older one went back
/// to its follow-up turn it follows it there. A holder whose own input is
/// recalled while it waits keeps the claim for the steers behind it. The
/// generated lanes stay the order authority; this only sequences the live
/// ingress tasks and is never persisted.
#[derive(Debug, Default)]
pub(crate) struct DurableSteerOrder {
    state: std::sync::Mutex<DurableSteerOrderState>,
    settled: crate::tokio::sync::Notify,
}

#[derive(Debug, Default)]
struct DurableSteerOrderState {
    /// Durable Steer inputs whose live-boundary work is still running.
    working: HashSet<InputId>,
    /// The one of them preparing its boundary delivery, if any.
    preparing: Option<InputId>,
}

/// What a durable Steer's live-boundary work does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DurableSteerTurn {
    /// It is the oldest durable Steer in the steer lane and no other durable
    /// delivery is preparing: prepare it for the next boundary.
    Prepare,
    /// An older durable Steer's work, or the previous delivery's, is still
    /// running: wait for it to settle.
    Wait,
    /// An older durable Steer waits in the lane with no work running (it went
    /// back to its follow-up turn): follow it there, in order.
    FollowUp,
}

/// One durable Steer's membership in [`DurableSteerOrder`] for as long as its
/// live-boundary work runs. Dropping it (on every return, error or
/// cancellation) ends the work and its preparation and wakes the waiters.
pub(crate) struct DurableSteerWork {
    order: Arc<DurableSteerOrder>,
    input_id: InputId,
}

impl DurableSteerOrder {
    fn state(&self) -> std::sync::MutexGuard<'_, DurableSteerOrderState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Start `input_id`'s live-boundary work.
    pub(crate) fn begin(self: &Arc<Self>, input_id: &InputId) -> DurableSteerWork {
        self.state().working.insert(input_id.clone());
        DurableSteerWork {
            order: Arc::clone(self),
            input_id: input_id.clone(),
        }
    }

    /// Whether `input_id`'s live-boundary work is running.
    pub(crate) fn is_working(&self, input_id: &InputId) -> bool {
        self.state().working.contains(input_id)
    }
}

impl DurableSteerWork {
    /// Notified whenever some durable Steer's work in this work's own order
    /// settles. A waiter waits here, not on whatever order its session's
    /// driver holds now, so it waits on the order its blocker signals.
    /// Enable the `Notified` before [`Self::turn`] reads the order, so a
    /// settlement after the read still wakes the wait.
    pub(crate) fn settled(&self) -> &crate::tokio::sync::Notify {
        &self.order.settled
    }

    /// Decide this work's next step. `oldest` is the oldest durable Steer in
    /// the steer lane, read under the session mutation gate with this input
    /// still in the lane. `Prepare` makes this work the preparing one.
    pub(crate) fn turn(&self, oldest: Option<&InputId>) -> DurableSteerTurn {
        let mut state = self.order.state();
        match oldest {
            Some(oldest) if oldest == &self.input_id => match &state.preparing {
                Some(preparing) if preparing != &self.input_id => DurableSteerTurn::Wait,
                _ => {
                    state.preparing = Some(self.input_id.clone());
                    DurableSteerTurn::Prepare
                }
            },
            Some(oldest) if state.working.contains(oldest) => DurableSteerTurn::Wait,
            _ => DurableSteerTurn::FollowUp,
        }
    }
}

impl Drop for DurableSteerWork {
    fn drop(&mut self) {
        {
            let mut state = self.order.state();
            state.working.remove(&self.input_id);
            if state.preparing.as_ref() == Some(&self.input_id) {
                state.preparing = None;
            }
        }
        self.order.settled.notify_waiters();
    }
}

/// Wrapper around the DSL authority that provides `Debug` output.
///
/// The generated `MeerkatMachineAuthority` does not derive `Debug`, but
/// `EphemeralRuntimeDriver` requires `Clone` which is satisfied via the
/// custom impl below.
pub(crate) type SharedIngressDslAuthority = Arc<Mutex<mm_dsl::MeerkatMachineAuthority>>;

/// What a terminal archive's last audit check found
/// ([`EphemeralRuntimeDriver::archive_terminal_inputs_with_committed_audit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommittedAuditArchive {
    /// Every row's stored row held all its records: the archive ran.
    Archived,
    /// A row's live records ran ahead of its stored ones: nothing was
    /// archived.
    AuditAhead,
}

/// What the machine's `AbandonQueuedInput` answered for one input
/// ([`EphemeralRuntimeDriver::resolve_queued_input_abandon`],
/// [`EphemeralRuntimeDriver::preview_queued_input_abandon`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueuedInputAbandon {
    /// The input was queued and is abandoned. `attempt_count` is the number
    /// of earlier runs that took it and returned it to the queue.
    Abandoned { attempt_count: u32 },
    /// A run holds the input (`Staged`, `Applied` or
    /// `AppliedPendingConsumption`): nothing changed.
    NotQueued { phase: InputLifecycleState },
    /// The input already ended in `phase`: nothing changed.
    AlreadyTerminal { phase: InputLifecycleState },
    /// The machine does not hold the input: nothing changed.
    Untracked,
}

/// What a queued peer request or plain peer message is to the machine's
/// peer records: the interaction id it was sent under, the canonical id of
/// the peer it came from, and whether it is a request.
struct PeerInputInteraction {
    corr_id: mm_dsl::PeerCorrelationId,
    sender: mm_dsl::PeerId,
    is_request: bool,
}

/// The driver's handle on the session's shared authority, together with the
/// session entry's quiescence counter. The two travel as one value so a
/// recycled driver, which keeps this value, keeps the same counter.
struct DslAuthority {
    shared: SharedIngressDslAuthority,
    quiescence: crate::session_quiescence::SessionQuiescenceCounter,
}

impl Clone for DslAuthority {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            quiescence: self.quiescence.clone(),
        }
    }
}

impl DslAuthority {
    fn lock(&self) -> std::sync::MutexGuard<'_, mm_dsl::MeerkatMachineAuthority> {
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub(crate) fn new_ingress_dsl_authority() -> SharedIngressDslAuthority {
    Arc::new(Mutex::new(
        crate::meerkat_machine::dsl_authority::new_initialized_authority(
            "ingress DSL authority must initialize",
        ),
    ))
}

#[cfg(test)]
fn recover_ingress_dsl_authority(
    state: mm_dsl::MeerkatMachineState,
) -> mm_dsl::MeerkatMachineAuthority {
    crate::meerkat_machine::recover_projected_authority(
        state,
        "projected ingress DSL state must be recoverable",
    )
}

impl EphemeralRuntimeDriver {
    fn read_control_projection(&self) -> std::sync::RwLockReadGuard<'_, RuntimeControlProjection> {
        match self.control.read() {
            Ok(guard) => guard,
            Err(poisoned) => {
                tracing::error!("runtime control projection lock poisoned");
                poisoned.into_inner()
            }
        }
    }

    fn write_control_projection(
        &self,
    ) -> std::sync::RwLockWriteGuard<'_, RuntimeControlProjection> {
        match self.control.write() {
            Ok(guard) => guard,
            Err(poisoned) => {
                tracing::error!("runtime control projection lock poisoned");
                poisoned.into_inner()
            }
        }
    }

    pub fn new(runtime_id: LogicalRuntimeId) -> Self {
        Self::new_with_control_and_dsl(
            runtime_id,
            Arc::new(StdRwLock::new(RuntimeControlProjection::default())),
            new_ingress_dsl_authority(),
            // A driver built outside a session entry counts for itself.
            crate::session_quiescence::SessionQuiescenceCounter::new(),
        )
    }

    pub(crate) fn new_with_control(
        runtime_id: LogicalRuntimeId,
        control: Arc<StdRwLock<RuntimeControlProjection>>,
    ) -> Self {
        Self::new_with_control_and_dsl(
            runtime_id,
            control,
            new_ingress_dsl_authority(),
            // A driver built outside a session entry counts for itself.
            crate::session_quiescence::SessionQuiescenceCounter::new(),
        )
    }

    /// `quiescence` is the counter created with `dsl`: the session entry's
    /// own for a session's driver.
    pub(crate) fn new_with_control_and_dsl(
        runtime_id: LogicalRuntimeId,
        control: Arc<StdRwLock<RuntimeControlProjection>>,
        dsl: SharedIngressDslAuthority,
        quiescence: crate::session_quiescence::SessionQuiescenceCounter,
    ) -> Self {
        Self {
            work_authorization_host: Arc::new(std::sync::OnceLock::new()),
            executor_supports_work_authorization: false,
            work_durability_health: None,
            durable_replay_authority: false,
            consent_scope_domain: None,
            consent_hosting: None,
            runtime_id,
            control,
            ledger: InputLedger::new(),
            events: RecordedEvents::default(),
            admissions: Arc::new(crate::tokio::sync::watch::Sender::new(0)),
            input_transitions: Arc::new(crate::tokio::sync::watch::Sender::new(0)),
            post_admission_signal: PostAdmissionSignal::None,
            dsl: DslAuthority {
                shared: dsl,
                quiescence,
            },
            run_start_window: crate::run_progress::SharedRunStartWindowCell::default(),
            handling_mode: HashMap::new(),
            runtime_semantics: HashMap::new(),
            primitive_projection: HashMap::new(),
            is_prompt_set: std::collections::HashSet::new(),
            content_shape: HashMap::new(),
            request_id: HashMap::new(),
            reservation_key: HashMap::new(),
            policy_snapshot: HashMap::new(),
            admission_order: HashSet::new(),
            live_boundary_join_witnesses: HashMap::new(),
            staged_retained_work: StagedRetainedWork::default(),
            durable_steer_order: Arc::new(DurableSteerOrder::default()),
            controller_hold_clock: ControllerHoldClock::default(),
            resumable_mark_clock: None,
            resumed_run_admission_note: None,
        }
    }

    /// The session's durable live-boundary Steer order (shell coordination).
    pub(crate) fn durable_steer_order(&self) -> Arc<DurableSteerOrder> {
        Arc::clone(&self.durable_steer_order)
    }

    pub(crate) fn set_work_authorization_host(
        &mut self,
        host: crate::input_authority::NativeWorkAuthorizationSlot,
    ) {
        self.work_authorization_host = host;
    }

    pub(crate) fn set_work_durability_health(
        &mut self,
        health: crate::meerkat_machine::DurabilityHealthHandle,
    ) {
        self.work_durability_health = Some(health);
    }

    #[cfg(test)]
    pub(crate) fn consent_scope_domain(
        &self,
    ) -> Option<&meerkat_core::session_hosting::HostingDomainRef> {
        self.consent_scope_domain.as_ref()
    }

    pub(crate) fn set_consent_scope_domain(
        &mut self,
        domain: Option<meerkat_core::session_hosting::HostingDomainRef>,
    ) {
        self.consent_scope_domain = domain;
    }

    pub(crate) fn set_consent_hosting(
        &mut self,
        claim: Option<meerkat_core::session_hosting::HostingClaim>,
    ) {
        self.consent_hosting = claim;
    }

    pub(crate) fn set_executor_work_authorization_support(&mut self, supported: bool) {
        self.executor_supports_work_authorization = supported;
    }

    pub(crate) fn authenticate_work(&self, input: &Input) -> Result<(), RuntimeDriverError> {
        self.authenticate_work_with_replay(input, None)
    }

    /// The native replay lookup for `input` against this driver's live
    /// admission state: the existing qualified-key preview and exact replay
    /// verification. When the live state finds no holder but is not the whole
    /// idempotency authority (a persistent driver's durable store also is),
    /// the verdict is unresolved here.
    fn live_replay_lookup(
        &self,
        input: &Input,
    ) -> Result<Option<crate::input_authority::NativeReplayLookup>, RuntimeDriverError> {
        use crate::input_authority::NativeReplayLookup;
        let Some(key) = crate::input_authority::qualified_idempotency_key(input)? else {
            return Ok(Some(NativeReplayLookup::FirstAuthentication));
        };
        match self.preview_idempotency(input.id(), Some(key.to_string()))? {
            Some(existing_id) => {
                let existing = self
                    .stored_input_state(&existing_id)
                    .ok_or_else(crate::input_authority::unavailable)?;
                crate::input_authority::verify_retained_replay(&existing.state, input)?;
                Ok(Some(NativeReplayLookup::RetainedReplay { existing_id }))
            }
            None if self.durable_replay_authority => Ok(None),
            None => Ok(Some(NativeReplayLookup::FirstAuthentication)),
        }
    }

    /// Authenticate `input` with the replay lookup verdict the caller already
    /// resolved (`Some`), or the live lookup's (`None`).
    pub(crate) fn authenticate_work_with_replay(
        &self,
        input: &Input,
        resolved: Option<crate::input_authority::NativeReplayLookup>,
    ) -> Result<(), RuntimeDriverError> {
        crate::input_authority::verify_single_requester(input)?;
        if let Some(row) = self.ledger.get(input.id()) {
            crate::input_authority::verify_retained_replay(row, input)?;
        }
        self.check_scoped_context(input)?;
        if let Some(grant) = input.header().retained_resume.as_ref() {
            return self.authenticate_retained_resume(input, grant);
        }
        match (
            self.work_authorization_host.get(),
            input.header().authority_association.as_ref(),
        ) {
            (None, None) => Ok(()),
            (Some(host), Some(association)) => {
                if association.candidate().controller_grant_lineage.is_empty()
                    || association.candidate().controller_model.is_none()
                    || association.candidate().target.logical_runtime.as_str()
                        != self.runtime_id.to_string()
                    || (self.runtime_phase_snapshot() == RuntimeState::Running
                        && input.handling_mode() == Some(HandlingMode::Steer))
                {
                    return Err(crate::input_authority::unavailable());
                }
                let ingress = input
                    .header()
                    .ingress_context
                    .as_ref()
                    .ok_or_else(crate::input_authority::unavailable)?;
                ingress.verify_submission(input)?;
                if ingress.requester() != &association.candidate().requester
                    || ingress.ingress_actor() != &association.candidate().ingress_actor
                    || ingress.realm() != &association.candidate().ingress_namespace.realm
                {
                    return Err(crate::input_authority::unavailable());
                }
                let replay = match resolved {
                    Some(resolved) => Some(resolved),
                    None => self.live_replay_lookup(input)?,
                };
                let ingress = ingress.with_replay_lookup(replay);
                host.host()
                    .authenticate_association(&self.runtime_id, input, &ingress, association)
                    .map_err(RuntimeDriverError::from)?;
                // A valid governed input still needs an executor that actually
                // supports its context. This is pre-admission readiness only.
                if !self.executor_supports_work_authorization {
                    return Err(RuntimeDriverError::ControllerReadinessUnavailable {
                        reason: crate::traits::ControllerReadinessFailure::ExecutorUnavailable,
                    });
                }
                Ok(())
            }
            _ => Err(crate::input_authority::unavailable()),
        }
    }

    /// A kept, already admitted resume row has no runnable client: one never
    /// survives persistence, so a row that a graceful requeue stop kept, or
    /// that a restart found, in the store comes back without it. Ask the
    /// currently installed host for a usable, exactly selected client again
    /// from the row's historical evidence; never build one from it. `None`
    /// when `state` is not a retained resume, already holds its client, or
    /// carries no payload to ask with.
    ///
    /// A destination its session has since superseded can never be admitted
    /// again whatever the host answers (as at a fresh admission,
    /// `MeerkatMachine::accept_retained_resume`), so it is refused before the
    /// host is asked. A host that is not installed any more supplies nothing.
    /// The host's own answer is classified by
    /// [`crate::retained_work::classify_reacquired_client`]. Asking decides
    /// nothing: the caller pins the client, and the machine holds a row the
    /// host cannot answer for now, or ends a refused one.
    ///
    /// The host is asked with the row's stored input: no ingress context and
    /// no retained-resume grant survive the store, and the original
    /// contributors are not checked again here (see
    /// `NativeWorkAuthorizationHost::authenticate_retained_resume`).
    pub(crate) fn reacquire_retained_resume_client(
        &self,
        state: &InputState,
    ) -> Option<crate::retained_work::RetainedClientReacquisition> {
        use crate::retained_work::RetainedClientReacquisition;
        let record = state.retained_resume.as_ref()?;
        if state.controller_client.is_some() {
            return None;
        }
        let input = state.persisted_input.as_ref()?;
        let Some(host) = self.work_authorization_host.get() else {
            return Some(RetainedClientReacquisition::Refused);
        };
        if let Some(canonical) = state.authority_contributors.first() {
            match self.scoped_destination_superseded(&canonical.association().candidate().target) {
                Ok(true) => return Some(RetainedClientReacquisition::Refused),
                Ok(false) => {}
                Err(_) => {
                    return Some(RetainedClientReacquisition::NotReady(
                        crate::traits::ControllerReadinessFailure::PolicyUnavailable,
                    ));
                }
            }
        }
        let evidence = crate::retained_work::RetainedResumeEvidence {
            identity: record.identity.clone(),
            delivery: record.delivery.clone(),
            contributors: state.authority_contributors.clone(),
        };
        Some(crate::retained_work::classify_reacquired_client(
            &record.identity,
            host.host()
                .authenticate_retained_resume(&self.runtime_id, input, &evidence),
        ))
    }

    /// [`Self::reacquire_retained_resume_client`] for a kept governed input
    /// admitted under its own association (a governed prompt, not a resume
    /// of retained work): ask the installed host for its controller client
    /// again with the row's stored input and its canonical stored
    /// association (`NativeWorkAuthorizationHost::authenticate_kept_original`).
    /// `None` when `state` is not such an input, already holds its client,
    /// or carries no payload to ask with. A destination its session has
    /// since superseded is refused before the host is asked, and a host that
    /// is not installed any more supplies nothing. A client for another
    /// selection than the stored association's is a refusal. Asking decides
    /// nothing: the caller pins the client, holds the input, or ends it.
    pub(crate) fn reacquire_kept_original_client(
        &self,
        state: &InputState,
    ) -> Option<crate::retained_work::RetainedClientReacquisition> {
        use crate::retained_work::RetainedClientReacquisition;
        if state.retained_resume.is_some() || state.controller_client.is_some() {
            return None;
        }
        let original = state.authority_contributors.first()?;
        let input = state.persisted_input.as_ref()?;
        let Some(host) = self.work_authorization_host.get() else {
            return Some(RetainedClientReacquisition::Refused);
        };
        let association = original.association();
        match self.scoped_destination_superseded(&association.candidate().target) {
            Ok(true) => return Some(RetainedClientReacquisition::Refused),
            Ok(false) => {}
            Err(_) => {
                return Some(RetainedClientReacquisition::NotReady(
                    crate::traits::ControllerReadinessFailure::PolicyUnavailable,
                ));
            }
        }
        Some(crate::retained_work::classify_reacquired_selection(
            association.candidate().controller_model.as_ref(),
            host.host()
                .authenticate_kept_original(&self.runtime_id, input, association),
        ))
    }

    /// Ask the installed host again for the controller client of `state`,
    /// a kept input of either kind ([`KeptInputKind`]):
    /// [`Self::reacquire_retained_resume_client`] or
    /// [`Self::reacquire_kept_original_client`].
    pub(crate) fn reacquire_kept_input_client(
        &self,
        state: &InputState,
    ) -> Option<crate::retained_work::RetainedClientReacquisition> {
        if state.retained_resume.is_some() {
            self.reacquire_retained_resume_client(state)
        } else {
            self.reacquire_kept_original_client(state)
        }
    }

    /// Whether `input_id`'s row is a kept resume of retained work: a resume
    /// (its row carries the retained-resume record) that this registration
    /// recovered from the store (the machine's `recovered_admitted_inputs`).
    pub(crate) fn is_kept_retained_resume(&self, input_id: &InputId) -> bool {
        self.ledger
            .get(input_id)
            .is_some_and(|row| row.retained_resume.is_some())
            && self.with_dsl_state(|state| {
                state
                    .recovered_admitted_inputs
                    .contains(&Self::dsl_key(input_id))
            })
    }

    /// Whether `input_id` is a kept resume of retained work that holds no
    /// controller client (yet).
    pub(crate) fn kept_retained_resume_without_client(&self, input_id: &InputId) -> bool {
        self.is_kept_retained_resume(input_id)
            && self
                .ledger
                .get(input_id)
                .is_some_and(|row| row.controller_client.is_none())
    }

    /// Whether `input_id` is a kept resume of retained work whose canonical
    /// original names a destination its session has since superseded
    /// ([`Self::scoped_destination_superseded`]): it can never be admitted
    /// again, so it is refused at staging whether or not it holds its
    /// controller client.
    pub(crate) fn kept_retained_resume_destination_superseded(
        &self,
        input_id: &InputId,
    ) -> Result<bool, RuntimeDriverError> {
        if !self.is_kept_retained_resume(input_id) {
            return Ok(false);
        }
        let Some(canonical) = self
            .ledger
            .get(input_id)
            .and_then(|row| row.authority_contributors.first())
        else {
            return Ok(false);
        };
        self.scoped_destination_superseded(&canonical.association().candidate().target)
    }

    /// The kept rows of either kind ([`KeptInputKind`]) that hold no
    /// controller client and wait unstaged for one (queued in a lane, or
    /// bound to the run marked resumable, as the machine's
    /// `HoldInputController` guard requires), in admission order, each with
    /// whether the machine holds it for its controller and its kind. A held
    /// row never holds a client: the hold is released when its client is
    /// pinned.
    fn kept_inputs_without_client(&self) -> Vec<(InputId, bool, KeptInputKind)> {
        let mut rows: Vec<(u64, String, InputId, bool, KeptInputKind)> =
            self.with_dsl_state(|state| {
                if state.recovered_admitted_inputs.is_empty() {
                    return Vec::new();
                }
                self.ledger
                    .iter()
                    .filter_map(|(input_id, row)| {
                        if row.controller_client.is_some() {
                            return None;
                        }
                        let kind = KeptInputKind::of(row)?;
                        let key = Self::dsl_key(input_id);
                        if !state.recovered_admitted_inputs.contains(&key) {
                            return None;
                        }
                        let waits_unstaged = match state.input_phases.get(&key) {
                            Some(mm_dsl::InputPhase::Queued) => state.input_lane.contains_key(&key),
                            Some(
                                mm_dsl::InputPhase::Staged
                                | mm_dsl::InputPhase::Applied
                                | mm_dsl::InputPhase::AppliedPendingConsumption,
                            ) => {
                                state.resumable_run_id.is_some()
                                    && state.input_run_associations.get(&key)
                                        == state.resumable_run_id.as_ref()
                            }
                            _ => false,
                        };
                        waits_unstaged.then(|| {
                            let held = state.input_controller_holds.contains(&key);
                            let sequence = state
                                .input_admission_seq
                                .get(&key)
                                .copied()
                                .unwrap_or(u64::MAX);
                            (sequence, key, input_id.clone(), held, kind)
                        })
                    })
                    .collect()
            });
        rows.sort_by(|(left_seq, left_key, ..), (right_seq, right_key, ..)| {
            left_seq
                .cmp(right_seq)
                .then_with(|| left_key.cmp(right_key))
        });
        rows.into_iter()
            .map(|(_, _, input_id, held, kind)| (input_id, held, kind))
            .collect()
    }

    /// Whether `input_id` is a kept row of either kind without its
    /// controller client that waits unstaged for one, so the machine may hold
    /// it (see [`Self::kept_inputs_without_client`]).
    pub(crate) fn kept_input_waits_unstaged(&self, input_id: &InputId) -> bool {
        self.kept_inputs_without_client()
            .iter()
            .any(|(kept, ..)| kept == input_id)
    }

    /// Whether `input_id` is a kept row of either kind that holds no
    /// controller client (yet): a kept resume of retained work, or a kept
    /// governed input admitted under its own association.
    pub(crate) fn kept_input_without_client(&self, input_id: &InputId) -> bool {
        self.kept_retained_resume_without_client(input_id)
            || self.kept_governed_input_without_controller(input_id)
    }

    /// Whether the machine holds any input for its controller.
    pub(crate) fn has_input_controller_holds(&self) -> bool {
        self.with_dsl_state(|state| !state.input_controller_holds.is_empty())
    }

    /// Whether the machine holds `input_id` for its controller
    /// (`input_controller_holds`).
    pub(crate) fn input_controller_held(&self, input_id: &InputId) -> bool {
        self.with_dsl_state(|state| {
            state
                .input_controller_holds
                .contains(&Self::dsl_key(input_id))
        })
    }

    /// Whether the machine holds a kept resume of retained work for its
    /// controller: the holds the re-ask pause and the budget apply to. A
    /// held kept governed input (admitted under its own association) is
    /// asked at the runtime loop's wakes and the session's registrations
    /// only.
    fn has_retained_controller_holds(&self) -> bool {
        self.with_dsl_state(|state| {
            !state.input_controller_holds.is_empty()
                && self.ledger.iter().any(|(input_id, row)| {
                    row.retained_resume.is_some()
                        && state
                            .input_controller_holds
                            .contains(&Self::dsl_key(input_id))
                })
        })
    }

    /// Whether `row` is a kept governed input admitted under its own
    /// association that the machine holds for its controller and that holds
    /// no client: the machine-wide refusals of work without its client (the
    /// controller veto, `NativeControllerGrantMutation::with_preserved_controllers`,
    /// and the credential observer's reference check) skip it, as it has no
    /// client to preserve, and its pin decides again under the grants and
    /// credentials current then. A held resume of retained work keeps both
    /// refusals, which its budget bounds.
    pub(crate) fn held_kept_original_without_client(&self, row: &InputState) -> bool {
        row.retained_resume.is_none()
            && row.controller_client.is_none()
            && !row.authority_contributors.is_empty()
            && self.input_controller_held(&row.input_id)
    }

    /// Whether the machine holds an input bound to `run_id` for its
    /// controller: the run does not resume until the hold is released or the
    /// input ends (the machine's `ResumeRun` guard and resumed-run plan).
    pub(crate) fn run_inputs_controller_held(&self, run_id: &RunId) -> bool {
        let run = mm_dsl::RunId::from_domain(run_id);
        self.with_dsl_state(|state| {
            state
                .input_controller_holds
                .iter()
                .any(|held| state.input_run_associations.get(held) == Some(&run))
        })
    }

    /// Whether the run `run_id` marked resumable waits for its destination:
    /// a governed run on a document that requires one, before the
    /// registration owner binds it again. The machine decides
    /// (`resumed_run_destination_attached`, the `ResumeRun` guard and the
    /// resumed-run plan mirror it); the run stays marked, with its inputs
    /// bound, and resumes under that destination once it is bound.
    pub(crate) fn resumed_run_waits_for_destination(&self, run_id: &RunId) -> bool {
        let run = mm_dsl::RunId::from_domain(run_id);
        self.with_dsl_state(|state| {
            !mm_dsl::command_capabilities::resumed_run_destination_attached(state, &run)
        })
    }

    /// The run marked resumable that the machine holds because its
    /// resumed-run admission could not decide, if any
    /// (`resumed_run_admission_hold`).
    pub(crate) fn resumed_run_admission_held(&self) -> Option<RunId> {
        self.with_dsl_state(|state| {
            state
                .resumed_run_admission_hold
                .as_ref()
                .and_then(crate::meerkat_machine::dsl_authority::current_run_id_from_dsl)
        })
    }

    /// What this registration noted of the undecided rounds of a held run
    /// (see `resumed_run_admission_note`). The caller reads the machine's
    /// hold first and shows the note only for the run the machine holds.
    pub(crate) fn resumed_run_admission_note(
        &self,
    ) -> Option<&crate::resumed_run_admission::UndecidedRoundsNote> {
        self.resumed_run_admission_note.as_ref()
    }

    /// Hold the run `run_id` marked resumable through the machine
    /// (`HoldResumedRunForAdmission`): one more round of its resumed-run
    /// admission ended undecided, by `cause` and with `reason`. The run
    /// stays marked, with its inputs bound and none ended, and neither
    /// `ResumeRun` nor the resumed-run plan admits it until a later answer
    /// releases it.
    ///
    /// Once the machine has accepted the hold, the round is noted for a host
    /// that reads the held run: counted, with how and why it ended. A note
    /// of another run starts over. A hold the machine refuses notes nothing
    /// and forgets nothing: a run the machine already holds, whose stop
    /// arrived during the ask, keeps what its earlier rounds noted until its
    /// settlement drops the hold.
    pub(crate) fn hold_resumed_run_for_admission(
        &mut self,
        run_id: &RunId,
        cause: crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause,
        reason: &str,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::HoldResumedRunForAdmission {
                run_id: mm_dsl::RunId::from_domain(run_id),
            },
            "HoldResumedRunForAdmission",
        )?;
        crate::resumed_run_admission::UndecidedRoundsNote::note_round(
            &mut self.resumed_run_admission_note,
            run_id,
            cause,
            reason,
            meerkat_core::time_compat::Instant::now(),
        );
        Ok(())
    }

    /// Release the admission hold of the run `run_id`
    /// (`ReleaseResumedRunAdmission`): a later answer let it continue, and
    /// the caller resumes it. A run the machine does not hold is left as it
    /// is.
    pub(crate) fn release_resumed_run_admission(
        &mut self,
        run_id: &RunId,
    ) -> Result<(), RuntimeDriverError> {
        if self.resumed_run_admission_held().as_ref() != Some(run_id) {
            return Ok(());
        }
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::ReleaseResumedRunAdmission {
                run_id: mm_dsl::RunId::from_domain(run_id),
            },
            "ReleaseResumedRunAdmission",
        )
    }

    /// Whether `input_id` may join the current run `run_id` at a live
    /// boundary: without mixing requesters (its batch key, its governed
    /// binding's, its requester's, or none, is the key of the batch the run
    /// staged), and without overtaking a steer of another requester (no
    /// stageable Steer-lane input admitted before it waits with another
    /// key). The machine decides (`live_boundary_joins_run_batch`, which
    /// mirrors the `JoinLiveBoundaryDurableAppend` and
    /// `ResolveLiveBoundaryContextReceipt` guards `live_join_same_requester`
    /// and `steer_lane_fifo_across_requesters`); an input it refuses keeps
    /// its place in the Steer lane and waits for a run of its own.
    pub(crate) fn live_boundary_joins_run_batch(&self, input_id: &InputId, run_id: &RunId) -> bool {
        let input = Self::dsl_key(input_id);
        let run = mm_dsl::RunId::from_domain(run_id);
        self.with_dsl_state(|state| {
            mm_dsl::command_capabilities::live_boundary_joins_run_batch(state, &input, &run)
        })
    }

    /// Whether the pause since the held rows were last asked is over.
    fn controller_hold_ask_due(&self, now: meerkat_core::time_compat::Instant) -> bool {
        self.controller_hold_clock.last_asked.is_none_or(|last| {
            now.saturating_duration_since(last) >= crate::retained_work::CONTROLLER_HOLD_RETRY_DELAY
        })
    }

    /// When the runtime loop asks again for the clients of the rows the
    /// machine holds for their controller: one
    /// [`crate::retained_work::CONTROLLER_HOLD_RETRY_DELAY`] after the last
    /// ask, while the machine holds any kept resume of retained work. `None`
    /// while it holds none: the re-ask timer is armed exactly while the
    /// machine reports such holds. A held kept governed input arms no timer:
    /// it is asked again at the loop's wakes and the session's
    /// registrations.
    pub(crate) fn controller_reask_due_at(&self) -> Option<meerkat_core::time_compat::Instant> {
        if !self.has_retained_controller_holds() {
            return None;
        }
        Some(match self.controller_hold_clock.last_asked {
            Some(last) => last + crate::retained_work::CONTROLLER_HOLD_RETRY_DELAY,
            None => meerkat_core::time_compat::Instant::now(),
        })
    }

    /// Whether the runtime loop has an ask to make for kept rows without a
    /// controller client at `now`: a row the machine does not hold yet
    /// (asked at once), held resumes of retained work whose pause is over,
    /// or a held kept governed input (asked at each pass of the loop, which
    /// a wake starts).
    pub(crate) fn kept_resume_controller_ask_due(
        &self,
        now: meerkat_core::time_compat::Instant,
    ) -> bool {
        let rows = self.kept_inputs_without_client();
        rows.iter().any(|(_, held, _)| !held)
            || rows
                .iter()
                .any(|(_, held, kind)| *held && *kind == KeptInputKind::KeptOriginal)
            || (rows
                .iter()
                .any(|(_, held, kind)| *held && *kind == KeptInputKind::RetainedResume)
                && self.controller_hold_ask_due(now))
    }

    /// Hold `input_id`, a kept row whose host cannot say yet whether it
    /// supplies its controller client, through the machine
    /// (`HoldInputController`), and start its budget at `now` unless it
    /// started earlier in this registration (only a resume of retained work
    /// is ever refused by it). The first hold while the machine held nothing
    /// restarts the re-ask pause from `now`.
    pub(crate) fn hold_input_controller(
        &mut self,
        input_id: &InputId,
        now: meerkat_core::time_compat::Instant,
    ) -> Result<(), RuntimeDriverError> {
        let held_before = self.has_input_controller_holds();
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::HoldInputController {
                input_id: Self::dsl_key(input_id),
            },
            "HoldInputController",
        )?;
        self.controller_hold_clock
            .first_unanswered
            .entry(input_id.clone())
            .or_insert(now);
        if !held_before {
            self.controller_hold_clock.last_asked = Some(now);
        }
        Ok(())
    }

    /// Whether a kept row of either kind without its controller client
    /// waits unstaged and is not held by the machine yet.
    pub(crate) fn has_unheld_kept_resume_without_client(&self) -> bool {
        self.kept_inputs_without_client()
            .iter()
            .any(|(_, held, _)| !held)
    }

    /// Hold, through the machine and without asking its host, every kept row
    /// of either kind without its controller client that the machine does
    /// not hold yet, for a registration that drains for its unregister: it
    /// asks nothing (what it keeps, the next registration asks about again),
    /// and a held row is never selected or staged. Each budget starts at
    /// `now`. Returns whether any row was held.
    pub(crate) fn hold_kept_resumes_without_client(
        &mut self,
        now: meerkat_core::time_compat::Instant,
    ) -> Result<bool, RuntimeDriverError> {
        let mut held_any = false;
        for (input_id, held, _) in self.kept_inputs_without_client() {
            if !held {
                self.hold_input_controller(&input_id, now)?;
                held_any = true;
            }
        }
        Ok(held_any)
    }

    /// Release `input_id`'s controller hold (`ReleaseInputController`): its
    /// host supplied the client, which the caller pinned. Returns whether
    /// the machine asked the runtime to plan again (`InputControllerReleased`).
    fn release_input_controller(&mut self, input_id: &InputId) -> Result<bool, RuntimeDriverError> {
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::ReleaseInputController {
                input_id: Self::dsl_key(input_id),
            },
            "ReleaseInputController",
        )?;
        self.controller_hold_clock.first_unanswered.remove(input_id);
        Ok(effects.iter().any(|effect| {
            matches!(
                effect,
                mm_dsl::MeerkatMachineEffect::InputControllerReleased
            )
        }))
    }

    /// Ask the installed host again, once, for the controller client of every
    /// kept row that holds none (see [`Self::reacquire_kept_input_client`]):
    /// a row the machine does not hold yet at once; a held resume of retained
    /// work once per [`crate::retained_work::CONTROLLER_HOLD_RETRY_DELAY`]; a
    /// held kept governed input at every ask, which the runtime loop makes
    /// at each pass a wake starts and the registration makes at recovery.
    /// One ask per row each time, never a burst.
    ///
    /// A client is pinned on its row, and a held row is released. A definite
    /// refusal ends the row: a queued row is returned for the caller to end
    /// as a refused resume, and for a row bound to the run marked resumable
    /// that run is returned, to settle as refused (a kept governed input's in
    /// lists of their own, which end with the kept-governed termination
    /// reason). A row the host cannot answer for now is held (it keeps its
    /// attempts). A held resume of retained work still unanswered once its
    /// budget ([`crate::retained_work::CONTROLLER_HOLD_BUDGET`]) ran out ends
    /// as refused too; a held kept governed input waits for an answer, and
    /// the run it is bound to stays marked.
    pub(crate) fn ask_kept_resume_controllers(
        &mut self,
        now: meerkat_core::time_compat::Instant,
    ) -> Result<crate::retained_work::KeptResumeControllerAsks, RuntimeDriverError> {
        use crate::retained_work::RetainedClientReacquisition;
        let mut asks = crate::retained_work::KeptResumeControllerAsks::default();
        let held_due = self.controller_hold_ask_due(now);
        let mut asked_held = false;
        for (input_id, held, kind) in self.kept_inputs_without_client() {
            let retained = kind == KeptInputKind::RetainedResume;
            if retained && held && !held_due {
                continue;
            }
            asked_held |= retained && held;
            // A listed row carries no client; without its stored payload no
            // host can be asked, so that is as final as a refusal.
            let answer = self
                .ledger
                .get(&input_id)
                .and_then(|row| self.reacquire_kept_input_client(row))
                .unwrap_or(RetainedClientReacquisition::Refused);
            match answer {
                RetainedClientReacquisition::Pinned(client) => {
                    if let Some(row) = self.ledger.get_mut(&input_id) {
                        row.controller_client = Some(client);
                    }
                    self.controller_hold_clock
                        .first_unanswered
                        .remove(&input_id);
                    if held {
                        asks.released |= self.release_input_controller(&input_id)?;
                    }
                }
                RetainedClientReacquisition::Refused if retained => {
                    tracing::warn!(
                        %input_id,
                        "the installed host supplies no controller for a kept retained-work resume; it ends as a refused resume"
                    );
                    self.refuse_kept_resume(&input_id, &mut asks);
                }
                RetainedClientReacquisition::Refused => {
                    tracing::warn!(
                        %input_id,
                        "the installed host supplies no controller again for kept governed work; it ends as a refused resume"
                    );
                    self.refuse_kept_original(&input_id, &mut asks);
                }
                RetainedClientReacquisition::NotReady(reason) if held && retained => {
                    let first = *self
                        .controller_hold_clock
                        .first_unanswered
                        .entry(input_id.clone())
                        .or_insert(now);
                    if now.saturating_duration_since(first)
                        >= crate::retained_work::CONTROLLER_HOLD_BUDGET
                    {
                        tracing::warn!(
                            %input_id,
                            ?reason,
                            "the installed host did not supply a kept retained-work resume's controller within its budget; it ends as a refused resume"
                        );
                        self.refuse_kept_resume(&input_id, &mut asks);
                    } else {
                        tracing::debug!(
                            %input_id,
                            ?reason,
                            "the installed host still cannot answer for a held retained-work resume's controller; it stays held with its attempts"
                        );
                    }
                }
                RetainedClientReacquisition::NotReady(reason) if held => {
                    tracing::debug!(
                        %input_id,
                        ?reason,
                        "the installed host still cannot answer for a held kept governed input's controller; it stays held, and is asked again at the next wake or registration"
                    );
                }
                RetainedClientReacquisition::NotReady(reason) => {
                    tracing::debug!(
                        %input_id,
                        ?reason,
                        ?kind,
                        "the installed host cannot answer for a kept input's controller now; the machine holds it with its attempts"
                    );
                    self.hold_input_controller(&input_id, now)?;
                    asks.held = true;
                }
            }
        }
        if asked_held {
            self.controller_hold_clock.last_asked = Some(now);
        }
        // Rows that are no longer held keep no budget.
        let holds = self.with_dsl_state(|state| state.input_controller_holds.clone());
        self.controller_hold_clock
            .first_unanswered
            .retain(|input_id, _| holds.contains(&Self::dsl_key(input_id)));
        Ok(asks)
    }

    /// Record the definite end of kept governed input `input_id` (admitted
    /// under its own association) in `asks`: a queued input ends as a
    /// refused kept governed input; one bound to the run marked resumable
    /// settles that run as refused.
    fn refuse_kept_original(
        &self,
        input_id: &InputId,
        asks: &mut crate::retained_work::KeptResumeControllerAsks,
    ) {
        let key = Self::dsl_key(input_id);
        let (queued, resumable) = self.with_dsl_state(|state| {
            (
                state.input_phases.get(&key) == Some(&mm_dsl::InputPhase::Queued),
                state
                    .resumable_run_id
                    .clone()
                    .filter(|run| state.input_run_associations.get(&key) == Some(run)),
            )
        });
        if queued {
            asks.refused_kept.push(input_id.clone());
        } else if let Some(run) = resumable
            .as_ref()
            .and_then(crate::meerkat_machine::dsl_authority::current_run_id_from_dsl)
        {
            asks.refused_kept_run = Some(run);
        }
    }

    /// Record the definite end of kept retained-resume row `input_id` in
    /// `asks`: a queued row ends as a refused resume; a row bound to the run
    /// marked resumable settles that run as refused.
    fn refuse_kept_resume(
        &self,
        input_id: &InputId,
        asks: &mut crate::retained_work::KeptResumeControllerAsks,
    ) {
        let key = Self::dsl_key(input_id);
        let (queued, resumable) = self.with_dsl_state(|state| {
            (
                state.input_phases.get(&key) == Some(&mm_dsl::InputPhase::Queued),
                state
                    .resumable_run_id
                    .clone()
                    .filter(|run| state.input_run_associations.get(&key) == Some(run)),
            )
        });
        if queued {
            asks.refused.push(input_id.clone());
        } else if let Some(run) = resumable
            .as_ref()
            .and_then(crate::meerkat_machine::dsl_authority::current_run_id_from_dsl)
        {
            asks.refused_run = Some(run);
        }
    }

    /// Whether `input_id` is kept governed work without its controller
    /// client: an input this registration recovered from the store, admitted
    /// with an authority association of its own (not a resume of retained
    /// work), whose client did not survive the store. Its host is asked for
    /// the client again with its stored association
    /// ([`Self::reacquire_kept_original_client`]).
    pub(crate) fn kept_governed_input_without_controller(&self, input_id: &InputId) -> bool {
        self.ledger.get(input_id).is_some_and(|row| {
            row.retained_resume.is_none()
                && !row.authority_contributors.is_empty()
                && row.controller_client.is_none()
        }) && self.with_dsl_state(|state| {
            state
                .recovered_admitted_inputs
                .contains(&Self::dsl_key(input_id))
        })
    }

    /// Whether `input_id` is kept governed work without its controller
    /// client ([`Self::kept_governed_input_without_controller`]) that the
    /// machine does not hold for it: its host was asked and supplies no
    /// client, definitely, so it can never run. A held one waits for a later
    /// answer.
    fn kept_governed_input_refused_its_controller(&self, input_id: &InputId) -> bool {
        self.kept_governed_input_without_controller(input_id)
            && !self.input_controller_held(input_id)
    }

    /// The queued kept governed inputs whose host supplies no controller
    /// client again ([`Self::kept_governed_input_refused_its_controller`]),
    /// in admission order.
    pub(crate) fn queued_kept_governed_inputs_without_controller(&self) -> Vec<InputId> {
        self.admission_order()
            .into_iter()
            .filter(|input_id| {
                self.input_phase(input_id) == Some(InputLifecycleState::Queued)
                    && self.kept_governed_input_refused_its_controller(input_id)
            })
            .collect()
    }

    /// Whether the first input of the run marked resumable `run_id`, whose
    /// controller client a resumed run executes with, is kept governed work
    /// whose host supplies no client again
    /// ([`Self::kept_governed_input_refused_its_controller`]): the run can
    /// never resume. A held first input keeps the run marked, waiting.
    pub(crate) fn resumed_run_first_input_lacks_controller(&self, run_id: &RunId) -> bool {
        self.resumed_run_bound_input_ids(run_id)
            .first()
            .is_some_and(|first| self.kept_governed_input_refused_its_controller(first))
    }

    /// A governed resume of retained work: runtime-minted custody bound to
    /// this exact input and this runtime, re-validated by the native owner
    /// under driver custody. It never carries an association or ingress of
    /// its own.
    fn authenticate_retained_resume(
        &self,
        input: &Input,
        grant: &crate::retained_work::RetainedResumeGrant,
    ) -> Result<(), RuntimeDriverError> {
        let host = self
            .work_authorization_host
            .get()
            .ok_or_else(crate::input_authority::unavailable)?;
        if input.header().authority_association.is_some()
            || input.header().ingress_context.is_some()
            || grant.evidence.identity.runtime_id() != self.runtime_id.to_string()
            || (self.runtime_phase_snapshot() == RuntimeState::Running
                && input.handling_mode() == Some(HandlingMode::Steer))
        {
            return Err(crate::input_authority::unavailable());
        }
        grant.verify_submission(input)?;
        let client = host
            .host()
            .authenticate_retained_resume(&self.runtime_id, input, &grant.evidence)
            .map_err(crate::retained_work::classify_resume_error)?;
        if client.selection() != grant.controller_client.selection() {
            return Err(crate::input_authority::unavailable());
        }
        if !self.executor_supports_work_authorization {
            return Err(RuntimeDriverError::ControllerReadinessUnavailable {
                reason: crate::traits::ControllerReadinessFailure::ExecutorUnavailable,
            });
        }
        Ok(())
    }

    /// Exact query of this driver's accepted rows and generated lifecycle.
    /// Callers must cover every driver in the grant's attached native scope
    /// under the same admission/revocation publication custody. This result
    /// makes no assertion about any absent, detached or unavailable scope.
    pub fn unfinished_work_references_controller(
        &self,
        grant: &meerkat_authorization_contracts::work_association::GrantLineageRef,
    ) -> Result<bool, RuntimeDriverError> {
        self.visit_unfinished_controller_inputs(|row| {
            Ok(row.authority_contributors.iter().any(|original| {
                original
                    .association()
                    .candidate()
                    .controller_grant_lineage
                    .contains(grant)
            }))
        })
    }

    /// Visit the actual governed rows still capable of contributing to work.
    /// No generated-state mutex is held across the callback. The caller owns
    /// driver custody; no secondary active-work inventory is maintained.
    pub(crate) fn visit_unfinished_controller_inputs(
        &self,
        mut visit: impl FnMut(&InputState) -> Result<bool, RuntimeDriverError>,
    ) -> Result<bool, RuntimeDriverError> {
        let current_run = self.with_dsl_state(|state| {
            state
                .current_run_id
                .as_ref()
                .filter(|run| {
                    state.lifecycle_phase == mm_dsl::MeerkatPhase::Running
                        && state.turn_terminal_run_id.as_ref() != Some(run)
                })
                .and_then(crate::meerkat_machine::dsl_authority::current_run_id_from_dsl)
        });
        for (id, row) in self.ledger.iter() {
            let input_terminal = self.input_is_terminal_by_authority(id)?;
            let contributes_to_current_run = current_run
                .as_ref()
                .is_some_and(|run| self.input_last_run_id(id).as_ref() == Some(run));
            if (!input_terminal || contributes_to_current_run)
                && !row.authority_contributors.is_empty()
                && visit(row)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn batch_work_authorization(
        &self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> Result<Option<meerkat_core::WorkAuthorizationContext>, RuntimeDriverError> {
        let mut originals = Vec::new();
        let mut selected_input_bindings = std::collections::BTreeMap::new();
        for input_id in input_ids {
            let row = self
                .ledger
                .get(input_id)
                .ok_or_else(crate::input_authority::unavailable)?;
            if self.work_authorization_host.get().is_some() && row.authority_contributors.is_empty()
            {
                return Err(crate::input_authority::unavailable());
            }
            // A resume of retained work has no association of its own: it is
            // bound under its canonical original contributor.
            let own = if row.retained_resume.is_some() {
                row.authority_contributors.first()
            } else {
                row.authority_contributors
                    .iter()
                    .find(|item| item.input_id() == input_id)
            };
            let expected = match own {
                Some(item) => crate::input_authority::association_binding(item.association())?,
                // An ungoverned row has no binding; its batch key is its
                // requester's, when its host supplied one.
                None => (
                    None,
                    row.requester
                        .as_ref()
                        .map(crate::input_authority::requester_batch_key)
                        .transpose()?,
                ),
            };
            let key = Self::dsl_key(input_id);
            if !self.with_dsl_state(|state| {
                state.input_authority_bindings.get(&key) == expected.0.as_ref()
                    && state.input_authority_batch_keys.get(&key) == expected.1.as_ref()
            }) {
                return Err(crate::input_authority::unavailable());
            }
            if let (Some(binding), Some(batch_key)) = expected
                && selected_input_bindings
                    .insert(key, (binding, batch_key))
                    .is_some()
            {
                return Err(crate::input_authority::unavailable());
            }
            originals.extend(row.authority_contributors.iter().cloned());
        }
        if originals.is_empty() {
            return Ok(None);
        }
        if selected_input_bindings.len() != input_ids.len() {
            return Err(crate::input_authority::unavailable());
        }
        let first = originals
            .first()
            .ok_or_else(crate::input_authority::unavailable)?;
        if !self.executor_supports_work_authorization
            || originals.iter().any(|item| {
                !first
                    .association()
                    .batch_compatible_with(item.association())
            })
        {
            return Err(crate::input_authority::unavailable());
        }
        let host = self
            .work_authorization_host
            .get()
            .ok_or_else(crate::input_authority::unavailable)?;
        let canonical_input_id = input_ids
            .first()
            .ok_or_else(crate::input_authority::unavailable)?
            .clone();
        let selected = self
            .ledger
            .get(&canonical_input_id)
            .ok_or_else(crate::input_authority::unavailable)?;
        let authority = self.shared_dsl_authority();
        // This is structural staging under the actual driver custody. A
        // concurrent reader of the same generated owner must not turn valid
        // admitted work into a metadata conflict or a failed run. Use the
        // existing owner projection; warm checks read this same short-lived lock.
        let (owner_session_id, runtime_epoch_id) = self.with_dsl_state(|state| {
            let session = state
                .session_id
                .as_ref()
                .ok_or_else(crate::input_authority::unavailable)?;
            let epoch = state
                .active_runtime_epoch_id
                .as_ref()
                .ok_or_else(crate::input_authority::unavailable)?;
            Ok::<_, RuntimeDriverError>((
                meerkat_core::SessionId::parse(&session.0)
                    .map_err(|_| crate::input_authority::unavailable())?,
                meerkat_core::RuntimeEpochId::from_uuid(
                    uuid::Uuid::parse_str(&epoch.0)
                        .map_err(|_| crate::input_authority::unavailable())?,
                ),
            ))
        })?;
        let execution_scope =
            meerkat_core::exact_operation::OperationExecutionScope::RuntimeInput {
                owner_session_id,
                runtime_epoch_id,
                submitted_input_id: canonical_input_id.clone(),
                canonical_input_id: canonical_input_id.clone(),
            };
        let audit_sink = selected
            .authorization_audit
            .bind(
                &canonical_input_id,
                execution_scope.clone(),
                run_id.clone(),
                &originals,
                selected.retained_resume.is_some(),
            )
            .map_err(|_| crate::input_authority::unavailable())?;
        let batch = crate::input_authority::NativeWorkBatch {
            runtime_id: self.runtime_id.clone(),
            run_id: run_id.clone(),
            execution_scope,
            contributors: originals,
            selected_input_bindings,
            controller_client: selected.controller_client.clone(),
            authority,
            audit_sink,
            durability_health: self.work_durability_health.clone(),
        };
        let identity = crate::retained_work::identity_of(&batch)?;
        let context = host
            .host()
            .work_context(&batch)
            .map_err(|_| crate::input_authority::unavailable())?;
        // Retained only once the context is built. A failed staging keeps
        // the previous run's identity, which the caller's active-run check
        // rejects.
        self.staged_retained_work.set(Some(identity.clone()));
        let context = context.with_retained_work(identity);
        // The governed origin of the staged run, minted from the admitted
        // associations of every original it stages: the work its comms
        // tools' in-process deliveries are sent under. Core sets it, or none,
        // whatever the host's context held.
        let context = context.with_governed_send_origin(
            crate::input_authority::GovernedPeerOrigin::from_associations(
                batch
                    .contributors
                    .iter()
                    .map(crate::input_authority::RetainedInputAuthority::association),
            )
            .map(|origin| origin.to_send_origin()),
        );
        // The staged inputs that resume retained work, each with the run it
        // resumes: the consent owner moves parked custody into this run only
        // for an input its own committed notice receipt names.
        let resumed = input_ids
            .iter()
            .filter_map(|input_id| {
                let resumes = self.ledger.get(input_id)?.retained_resume.as_ref()?;
                Some(meerkat_core::retained_work::ResumedInput {
                    input_id: input_id.clone(),
                    resumes: resumes.identity.clone(),
                })
            })
            .collect::<Vec<_>>();
        let context = if resumed.is_empty() {
            context
        } else {
            context.with_resumed_inputs(resumed)
        };
        let context = match (&self.consent_scope_domain, &batch.execution_scope) {
            (
                Some(domain),
                meerkat_core::exact_operation::OperationExecutionScope::RuntimeInput {
                    owner_session_id,
                    ..
                },
            ) => {
                let context = context.with_consent_scope(meerkat_core::ApprovalConsentScope {
                    domain: domain.clone(),
                    session_id: owner_session_id.clone(),
                });
                // The scoped work carries the registration's claim lineage
                // when that lineage holds exactly this run's session in this
                // store's domain, so consent custody admitted under it keeps
                // the session's claim held.
                match &self.consent_hosting {
                    Some(claim)
                        if claim.session_id() == owner_session_id
                            && claim.domain_ref().as_ref() == Some(domain) =>
                    {
                        context.with_consent_hosting(claim.clone())
                    }
                    _ => context,
                }
            }
            _ => context,
        };
        Ok(Some(context))
    }

    /// The retained work identity of the last successfully staged work
    /// context. Callers must still check that its run is the active staged
    /// run in the generated state.
    #[cfg(feature = "live")]
    pub(crate) fn staged_retained_work(
        &self,
    ) -> Option<meerkat_core::retained_work::RetainedWorkIdentity> {
        self.staged_retained_work.get()
    }

    pub(crate) fn rollback_snapshot(&self) -> EphemeralDriverRollbackSnapshot {
        EphemeralDriverRollbackSnapshot {
            control_projection: self.read_control_projection().clone(),
            dsl_snapshot: self.dsl.lock().snapshot(),
            ledger: self.ledger.clone(),
            events: self.events.mark(),
            post_admission_signal: self.post_admission_signal,
            handling_mode: self.handling_mode.clone(),
            runtime_semantics: self.runtime_semantics.clone(),
            primitive_projection: self.primitive_projection.clone(),
            is_prompt_set: self.is_prompt_set.clone(),
            content_shape: self.content_shape.clone(),
            request_id: self.request_id.clone(),
            reservation_key: self.reservation_key.clone(),
            policy_snapshot: self.policy_snapshot.clone(),
            admission_order: self.admission_order.clone(),
            live_boundary_join_witnesses: self.live_boundary_join_witnesses.clone(),
            staged_retained_work: self.staged_retained_work.get(),
        }
    }

    #[cfg(test)]
    pub(crate) fn clone_with_isolated_dsl_authority(&self) -> Self {
        let mut clone = self.clone();
        let dsl_state = self.with_dsl_state(Clone::clone);
        clone.dsl = DslAuthority {
            shared: Arc::new(Mutex::new(recover_ingress_dsl_authority(dsl_state))),
            // An isolated authority is another authority: it counts for itself.
            quiescence: crate::session_quiescence::SessionQuiescenceCounter::new(),
        };
        clone.control = Arc::new(StdRwLock::new(self.read_control_projection().clone()));
        clone
    }

    pub(crate) fn restore_rollback_snapshot(&mut self, snapshot: EphemeralDriverRollbackSnapshot) {
        {
            let mut control = self.write_control_projection();
            *control = snapshot.control_projection;
        }
        {
            let mut authority = self.dsl.lock();
            crate::session_quiescence::doors::counted_restore_snapshot(
                &mut authority,
                &self.dsl.quiescence,
                snapshot.dsl_snapshot,
            );
        }
        self.ledger = snapshot.ledger;
        self.events.roll_back_to(snapshot.events);
        self.post_admission_signal = snapshot.post_admission_signal;
        self.handling_mode = snapshot.handling_mode;
        self.runtime_semantics = snapshot.runtime_semantics;
        self.primitive_projection = snapshot.primitive_projection;
        self.is_prompt_set = snapshot.is_prompt_set;
        self.content_shape = snapshot.content_shape;
        self.request_id = snapshot.request_id;
        self.reservation_key = snapshot.reservation_key;
        self.policy_snapshot = snapshot.policy_snapshot;
        self.admission_order = snapshot.admission_order;
        self.live_boundary_join_witnesses = snapshot.live_boundary_join_witnesses;
        self.staged_retained_work.set(snapshot.staged_retained_work);
    }

    pub(crate) fn shared_dsl_authority(&self) -> SharedIngressDslAuthority {
        Arc::clone(&self.dsl.shared)
    }

    /// The quiescence counter that belongs to [`Self::shared_dsl_authority`].
    pub(crate) fn quiescence_counter(&self) -> crate::session_quiescence::SessionQuiescenceCounter {
        self.dsl.quiescence.clone()
    }

    #[cfg(test)]
    pub(crate) fn replace_runtime_authority(&mut self, authority: mm_dsl::MeerkatMachineAuthority) {
        *self.dsl.lock() = authority;
        self.sync_control_projection_from_dsl_authority();
    }

    /// Test seam: seed one ledger row directly, bypassing admission. The
    /// parked-work census tests use this to pair a synthetic queued phase in
    /// the DSL authority with a ledger clock they control.
    #[cfg(test)]
    pub(crate) fn insert_input_state_for_test(&mut self, state: crate::input_state::InputState) {
        self.ledger.accept(state);
    }

    pub(crate) fn session_authority_id_for_recovery(&self) -> mm_dsl::SessionId {
        self.with_dsl_state(|state| state.session_id.clone())
            .unwrap_or_else(|| self.contract_session_authority_id())
    }

    pub(crate) fn machine_lifecycle_binding_facts(&self) -> MachineLifecycleBindingFacts {
        self.with_dsl_state(|state| {
            MachineLifecycleBindingFacts::new(
                state
                    .active_runtime_id
                    .as_ref()
                    .map(|value| value.0.clone()),
                state.active_fence_token.map(|token| token.0),
                state
                    .active_runtime_generation
                    .map(|generation| generation.0),
                state
                    .active_runtime_epoch_id
                    .as_ref()
                    .map(|value| value.0.clone()),
            )
        })
    }

    fn supervisor_revocation_pending_receipt_from_state(
        state: &mm_dsl::MeerkatMachineState,
    ) -> Option<crate::store::SupervisorRevocationPendingReceipt> {
        match (
            state.supervisor_revoke_pending_name.as_ref(),
            state.supervisor_revoke_pending_peer_id.as_ref(),
            state.supervisor_revoke_pending_address.as_ref(),
            state.supervisor_revoke_pending_signing_public_key.as_ref(),
            state.supervisor_revoke_pending_epoch,
        ) {
            (Some(name), Some(peer_id), Some(address), Some(signing_public_key), Some(epoch)) => {
                Some(crate::store::SupervisorRevocationPendingReceipt::new(
                    name.clone(),
                    peer_id.clone(),
                    address.clone(),
                    signing_public_key.clone(),
                    epoch,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn supervisor_authority_snapshot_from_state(
        state: &mm_dsl::MeerkatMachineState,
    ) -> crate::store::SupervisorAuthoritySnapshot {
        let current = if let (
            Some(operation_id),
            Some(phase),
            Some(previous_name),
            Some(previous_peer_id),
            Some(previous_address),
            Some(previous_signing_public_key),
            Some(previous_epoch),
            Some(next_name),
            Some(next_peer_id),
            Some(next_address),
            Some(next_signing_public_key),
            Some(next_epoch),
        ) = (
            state.supervisor_rotation_operation_id.as_ref(),
            state.supervisor_rotation_phase,
            state.supervisor_rotation_previous_name.as_ref(),
            state.supervisor_rotation_previous_peer_id.as_ref(),
            state.supervisor_rotation_previous_address.as_ref(),
            state
                .supervisor_rotation_previous_signing_public_key
                .as_ref(),
            state.supervisor_rotation_previous_epoch,
            state.supervisor_rotation_next_name.as_ref(),
            state.supervisor_rotation_next_peer_id.as_ref(),
            state.supervisor_rotation_next_address.as_ref(),
            state.supervisor_rotation_next_signing_public_key.as_ref(),
            state.supervisor_rotation_next_epoch,
        ) {
            let phase = match phase {
                mm_dsl::SupervisorRotationPhase::PreviousRevokePending => {
                    crate::store::SupervisorRotationPersistencePhase::PreviousRevokePending
                }
                mm_dsl::SupervisorRotationPhase::NextPublishPending => {
                    crate::store::SupervisorRotationPersistencePhase::NextPublishPending
                }
                mm_dsl::SupervisorRotationPhase::Completed => {
                    crate::store::SupervisorRotationPersistencePhase::Completed
                }
                mm_dsl::SupervisorRotationPhase::Rejected => {
                    crate::store::SupervisorRotationPersistencePhase::Rejected
                }
            };
            let rejection = state
                .supervisor_rotation_rejection
                .map(|rejection| match rejection {
                    mm_dsl::SupervisorRotationRejectionKind::OperationConflict => {
                        crate::store::SupervisorRotationRejection::OperationConflict
                    }
                    mm_dsl::SupervisorRotationRejectionKind::NotBound => {
                        crate::store::SupervisorRotationRejection::NotBound
                    }
                    mm_dsl::SupervisorRotationRejectionKind::SenderMismatch => {
                        crate::store::SupervisorRotationRejection::SenderMismatch
                    }
                    mm_dsl::SupervisorRotationRejectionKind::TargetEpochNotAdvanced => {
                        crate::store::SupervisorRotationRejection::TargetEpochNotAdvanced
                    }
                    mm_dsl::SupervisorRotationRejectionKind::InvalidTarget => {
                        crate::store::SupervisorRotationRejection::InvalidTarget
                    }
                    mm_dsl::SupervisorRotationRejectionKind::UnsupportedProtocolVersion => {
                        crate::store::SupervisorRotationRejection::UnsupportedProtocolVersion
                    }
                });
            let Ok(operation_id) = operation_id.parse() else {
                return crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt;
            };
            crate::store::SupervisorAuthoritySnapshot::RotationOperation(
                crate::store::SupervisorRotationReceipt::new(
                    operation_id,
                    phase,
                    rejection,
                    crate::store::SupervisorBindingReceipt::new(
                        previous_name.clone(),
                        previous_peer_id.clone(),
                        previous_address.clone(),
                        previous_signing_public_key.clone(),
                        previous_epoch,
                    ),
                    crate::store::SupervisorBindingReceipt::new(
                        next_name.clone(),
                        next_peer_id.clone(),
                        next_address.clone(),
                        next_signing_public_key.clone(),
                        next_epoch,
                    ),
                ),
            )
        } else if state.supervisor_binding_kind == mm_dsl::SupervisorBindingKind::Bound {
            match (
                state.supervisor_bound_name.as_ref(),
                state.supervisor_bound_peer_id.as_ref(),
                state.supervisor_bound_address.as_ref(),
                state.supervisor_bound_signing_public_key.as_ref(),
                state.supervisor_bound_epoch,
            ) {
                (
                    Some(name),
                    Some(peer_id),
                    Some(address),
                    Some(signing_public_key),
                    Some(epoch),
                ) => crate::store::SupervisorAuthoritySnapshot::Bound(
                    crate::store::SupervisorBindingReceipt::new(
                        name.clone(),
                        peer_id.clone(),
                        address.clone(),
                        signing_public_key.clone(),
                        epoch,
                    ),
                ),
                _ => crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            }
        } else if let Some(pending) = Self::supervisor_revocation_pending_receipt_from_state(state)
        {
            crate::store::SupervisorAuthoritySnapshot::RevocationPending(pending)
        } else {
            match (
                state.supervisor_revoked_peer_id.as_ref(),
                state.supervisor_revoked_signing_public_key.as_ref(),
                state.supervisor_revoked_epoch,
            ) {
                (Some(peer_id), Some(signing_public_key), Some(epoch)) => {
                    crate::store::SupervisorAuthoritySnapshot::RevokedReceipt(
                        crate::store::RevokedSupervisorReceipt::new(
                            peer_id.clone(),
                            signing_public_key.clone(),
                            epoch,
                        ),
                    )
                }
                _ => crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
            }
        };

        let active_operation_id = state.supervisor_rotation_operation_id.as_deref();
        let terminal_receipts = state
            .supervisor_rotation_terminal_phases
            .iter()
            .filter(|(operation_id, _)| Some(operation_id.as_str()) != active_operation_id)
            .filter_map(|(operation_id, phase)| {
                let previous = crate::store::SupervisorBindingReceipt::new(
                    state
                        .supervisor_rotation_terminal_previous_names
                        .get(operation_id)?
                        .clone(),
                    state
                        .supervisor_rotation_terminal_previous_peer_ids
                        .get(operation_id)?
                        .clone(),
                    state
                        .supervisor_rotation_terminal_previous_addresses
                        .get(operation_id)?
                        .clone(),
                    state
                        .supervisor_rotation_terminal_previous_signing_public_keys
                        .get(operation_id)?
                        .clone(),
                    *state
                        .supervisor_rotation_terminal_previous_epochs
                        .get(operation_id)?,
                );
                let next = crate::store::SupervisorBindingReceipt::new(
                    state
                        .supervisor_rotation_terminal_next_names
                        .get(operation_id)?
                        .clone(),
                    state
                        .supervisor_rotation_terminal_next_peer_ids
                        .get(operation_id)?
                        .clone(),
                    state
                        .supervisor_rotation_terminal_next_addresses
                        .get(operation_id)?
                        .clone(),
                    state
                        .supervisor_rotation_terminal_next_signing_public_keys
                        .get(operation_id)?
                        .clone(),
                    *state
                        .supervisor_rotation_terminal_next_epochs
                        .get(operation_id)?,
                );
                let (phase, rejection) = match phase {
                    mm_dsl::SupervisorRotationPhase::Completed => (
                        crate::store::SupervisorRotationPersistencePhase::Completed,
                        None,
                    ),
                    mm_dsl::SupervisorRotationPhase::Rejected => (
                        crate::store::SupervisorRotationPersistencePhase::Rejected,
                        Some(match state
                            .supervisor_rotation_terminal_rejections
                            .get(operation_id)?
                        {
                            mm_dsl::SupervisorRotationRejectionKind::OperationConflict => {
                                crate::store::SupervisorRotationRejection::OperationConflict
                            }
                            mm_dsl::SupervisorRotationRejectionKind::NotBound => {
                                crate::store::SupervisorRotationRejection::NotBound
                            }
                            mm_dsl::SupervisorRotationRejectionKind::SenderMismatch => {
                                crate::store::SupervisorRotationRejection::SenderMismatch
                            }
                            mm_dsl::SupervisorRotationRejectionKind::TargetEpochNotAdvanced => {
                                crate::store::SupervisorRotationRejection::TargetEpochNotAdvanced
                            }
                            mm_dsl::SupervisorRotationRejectionKind::InvalidTarget => {
                                crate::store::SupervisorRotationRejection::InvalidTarget
                            }
                            mm_dsl::SupervisorRotationRejectionKind::UnsupportedProtocolVersion => {
                                crate::store::SupervisorRotationRejection::UnsupportedProtocolVersion
                            }
                        }),
                    ),
                    mm_dsl::SupervisorRotationPhase::PreviousRevokePending
                    | mm_dsl::SupervisorRotationPhase::NextPublishPending => return None,
                };
                let typed_operation_id = operation_id.parse().ok()?;
                Some((typed_operation_id, crate::store::SupervisorRotationReceipt::new(
                    typed_operation_id,
                    phase,
                    rejection,
                    previous,
                    next,
                )))
            })
            .collect::<std::collections::BTreeMap<_, _>>();

        if terminal_receipts.is_empty() {
            current
        } else {
            crate::store::SupervisorAuthoritySnapshot::WithRotationHistory {
                current: Box::new(current),
                terminal_receipts,
            }
        }
    }

    pub(crate) fn supervisor_authority_snapshot(
        &self,
    ) -> crate::store::SupervisorAuthoritySnapshot {
        self.with_dsl_state(Self::supervisor_authority_snapshot_from_state)
    }

    /// Test-only seed helper for existing supervisor/binding recovery tests.
    /// It constructs state exclusively through normal generated transitions;
    /// production cold recovery observes and reconciles the lifecycle row.
    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
    pub(crate) fn install_registered_authority_for_test(
        &mut self,
        session_id: mm_dsl::SessionId,
        runtime_id: Option<&LogicalRuntimeId>,
        active_fence_token: Option<u64>,
        active_runtime_generation: Option<mm_dsl::Generation>,
        active_runtime_epoch_id: Option<mm_dsl::RuntimeEpochId>,
        supervisor_authority: crate::store::SupervisorAuthoritySnapshot,
    ) -> Result<(), RuntimeDriverError> {
        // The seeded epoch is a REGISTRATION fact: install it here, and let the
        // optional placement below assert it. Threading it only as a placement
        // passenger would seed a shape the machine no longer admits.
        let mut recovered =
            crate::meerkat_machine::dsl_authority::new_registered_authority_with_optional_epoch(
                session_id.clone(),
                active_runtime_epoch_id.clone(),
            )
            .map_err(|err| {
                RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
                    err,
                    "test runtime registration",
                ))
            })?;
        if let (Some(runtime_id), Some(fence_token)) = (runtime_id, active_fence_token) {
            crate::meerkat_machine::dsl::MeerkatMachineMutator::apply(
                &mut recovered,
                crate::meerkat_machine::dsl::MeerkatMachineInput::PrepareBindings {
                    agent_runtime_id: crate::meerkat_machine::dsl::AgentRuntimeId::from_domain(
                        runtime_id,
                    ),
                    fence_token: crate::meerkat_machine::dsl::FenceToken::from(fence_token),
                    generation: active_runtime_generation,
                    runtime_epoch_id: active_runtime_epoch_id,
                    session_id,
                    residency_owner: crate::meerkat_machine::dsl::SessionResidencyOwner::Session,
                },
            )
            .map_err(|err| {
                RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
                    err,
                    "fresh runtime binding",
                ))
            })?;
        }
        crate::meerkat_machine::dsl_authority::recover_supervisor_authority_snapshot(
            &mut recovered,
            // A test's own authority value counts for itself.
            &crate::session_quiescence::SessionQuiescenceCounter::new(),
            supervisor_authority,
        )
        .map_err(|err| {
            RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
                err,
                "test supervisor authority recovery",
            ))
        })?;
        self.replace_runtime_authority(recovered);
        Ok(())
    }

    /// Apply a DSL input locally, mapping any rejection into a driver error.
    /// Used inside the ingress/input lifecycle paths that previously flowed
    /// through the deleted `RuntimeIngressAuthority` helper.
    ///
    /// Effects emitted by the transition are absorbed into the driver's
    /// machine-owned projections — notably `PostAdmissionSignal` is
    /// promoted into `self.post_admission_signal` so the runtime loop
    /// observes the wake/interrupt/immediate intent without a shell
    /// accumulator. Monotonic: only stronger signals overwrite.
    fn dsl_apply(
        &mut self,
        input: mm_dsl::MeerkatMachineInput,
        context: &str,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply_effects(input, context).map(|_| ())
    }

    fn dsl_apply_effects(
        &mut self,
        input: mm_dsl::MeerkatMachineInput,
        context: &str,
    ) -> Result<Vec<mm_dsl::MeerkatMachineEffect>, RuntimeDriverError> {
        let transition = {
            let mut authority = self.dsl.lock();
            crate::session_quiescence::doors::counted_apply(
                &mut authority,
                &self.dsl.quiescence,
                input,
            )
            .map_err(|err| {
                RuntimeDriverError::Internal(format!("DSL rejected {context}: {err:?}"))
            })?
        };
        self.absorb_dsl_effects(transition.effects());
        Ok(transition.into_effects())
    }

    fn dsl_preview(
        &self,
        input: mm_dsl::MeerkatMachineInput,
        context: &str,
    ) -> Result<Vec<mm_dsl::MeerkatMachineEffect>, RuntimeDriverError> {
        let mut preview = match self.dsl.shared.lock() {
            Ok(authority) => Ok(authority.fork()),
            Err(poisoned) => {
                // A panic may have left a partial state. Retain cold validation
                // after cloning and releasing the actual poisoned guard.
                let state = poisoned.into_inner().state().clone();
                mm_dsl::MeerkatMachineAuthority::recover_from_state(state)
            }
        }
        .map_err(|err| RuntimeDriverError::Internal(format!("DSL rejected {context}: {err:?}")))?;
        mm_dsl::MeerkatMachineMutator::apply(&mut preview, input)
            .map(|transition| transition.into_effects())
            .map_err(|err| RuntimeDriverError::Internal(format!("DSL rejected {context}: {err:?}")))
    }

    /// Walk the effects emitted by a DSL transition and project any machine-
    /// owned signals into the driver's accumulated state. `PostAdmissionSignal`
    /// is the primary consumer today: it captures the typed admission signal
    /// the DSL decided (WakeLoop / InterruptYielding / RequestImmediateProcessing)
    /// so the runtime loop's `take_post_admission_signal` / `take_wake_requested`
    /// observe exactly what the machine authorized.
    ///
    /// Every input-lifecycle input this driver commits either applies through
    /// `dsl_apply` or hands its effects here (admission and run failure
    /// through `absorb_post_admission_effects`, the terminal archive), which
    /// makes this the single commit point of the input lifecycle: a
    /// transition that associates an input with a run, steps its phase or
    /// records its terminal emits one of the lifecycle effects below, and
    /// waiters for an input's next step are told once per such commit. Some
    /// transitions (comms and handle inputs, for example) apply on the shared
    /// authority without passing here. An input-lifecycle input applied that
    /// way would skip the step signal, and each waiter would then sit out its
    /// settle bound before it reads the input again: keep every such input on
    /// this path.
    fn absorb_dsl_effects(&mut self, effects: &[mm_dsl::MeerkatMachineEffect]) {
        let mut input_transition = false;
        for effect in effects {
            if let mm_dsl::MeerkatMachineEffect::PostAdmissionSignal { signal } = effect {
                let new_signal = match signal {
                    mm_dsl::PostAdmissionSignalKind::WakeLoop => PostAdmissionSignal::WakeLoop,
                    mm_dsl::PostAdmissionSignalKind::InterruptYielding => {
                        PostAdmissionSignal::InterruptYielding
                    }
                    mm_dsl::PostAdmissionSignalKind::RequestImmediateProcessing => {
                        PostAdmissionSignal::RequestImmediateProcessing
                    }
                };
                if new_signal > self.post_admission_signal {
                    self.post_admission_signal = new_signal;
                }
            }
            input_transition |= matches!(
                effect,
                mm_dsl::MeerkatMachineEffect::RecordRunAssociation
                    | mm_dsl::MeerkatMachineEffect::InputLifecycleNotice
                    | mm_dsl::MeerkatMachineEffect::RecordTerminalOutcome
            );
        }
        if input_transition {
            self.publish_input_transition();
        }
    }

    /// Tell the waiters subscribed through
    /// [`Self::subscribe_input_transitions`] that an input lifecycle step
    /// committed.
    fn publish_input_transition(&self) {
        self.input_transitions
            .send_modify(|transitions| *transitions = transitions.wrapping_add(1));
    }

    /// Subscribe to committed input lifecycle steps. Subscribe while holding
    /// the driver before reading an input, so a step committed after the read
    /// is a change on this receiver.
    pub(crate) fn subscribe_input_transitions(&self) -> crate::tokio::sync::watch::Receiver<u64> {
        self.input_transitions.subscribe()
    }

    /// Step a queued input to `AppliedPendingConsumption` with no run
    /// association: an input caught between steps, neither queued nor
    /// terminal, with no run to cancel.
    #[cfg(test)]
    pub(crate) fn apply_without_run_for_test(
        &mut self,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        let key = Self::dsl_key(input_id);
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::MarkApplied {
                input_id: key.clone(),
            },
            "MarkApplied(test)",
        )?;
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::MarkAppliedPendingConsumption { input_id: key },
            "MarkAppliedPendingConsumption(test)",
        )
    }

    pub(crate) fn absorb_post_admission_effects(
        &mut self,
        effects: &[mm_dsl::MeerkatMachineEffect],
    ) {
        self.absorb_dsl_effects(effects);
    }

    fn dsl_key(input_id: &InputId) -> String {
        input_id.to_string()
    }

    /// A governed input is admitted only for the scoped destination this
    /// session document currently serves, when one is bound.
    ///
    /// A resume of retained work names its original's destination. When the
    /// document has since bound a later generation of that same destination,
    /// the resume can never be admitted here (a document's generations only
    /// advance): it is refused for good, so the delivery carrying it settles
    /// instead of retrying forever. Every other mismatch stays retryable. The
    /// runtime reads the same rule before it asks any owner
    /// (`scoped_destination_superseded`); this is its check under custody.
    fn check_scoped_context(&self, input: &Input) -> Result<(), RuntimeDriverError> {
        let (current, current_scope, current_generation, ever_bound) =
            self.with_dsl_state(|state| {
                (
                    state.scoped_context_binding.clone(),
                    state.scoped_context_scope.clone(),
                    state.scoped_context_generation,
                    state.scoped_context_generation > 0 || state.scoped_context_required,
                )
            });
        match (
            current,
            crate::input_authority::input_context_target(input)?,
        ) {
            (Some(current), Some(target)) if current != target => {
                if crate::input_authority::retained_resume_destination_superseded(
                    input,
                    current_scope.as_deref(),
                    current_generation,
                )? {
                    return Err(RuntimeDriverError::RetainedResumeRefused {
                        reason:
                            crate::retained_work::RetainedResumeRefusal::NoAdmissibleWorkBinding,
                    });
                }
                Err(crate::input_authority::unavailable())
            }
            // A retired destination (or a required, not yet bound one) is
            // never treated as never-bound.
            (None, Some(_)) if ever_bound || self.requires_scoped_destination() => {
                Err(crate::input_authority::unavailable())
            }
            _ => Ok(()),
        }
    }

    /// Whether this session document has superseded the destination
    /// `target`: it is bound, under `target`'s stable scope, at a generation
    /// strictly newer than `target`'s
    /// (`input_authority::destination_superseded`). Work naming `target` can
    /// never be admitted here again. A retained resume reads it before any
    /// owner is asked, so an owner that is not ready for that work (no
    /// client for its controller any more) cannot keep it owed; admission
    /// applies the same rule again (`check_scoped_context`).
    pub(crate) fn scoped_destination_superseded(
        &self,
        target: &meerkat_authorization_contracts::work_association::NativeWorkTarget,
    ) -> Result<bool, RuntimeDriverError> {
        let (bound, scope, generation) = self.with_dsl_state(|state| {
            (
                state.scoped_context_binding.is_some(),
                state.scoped_context_scope.clone(),
                state.scoped_context_generation,
            )
        });
        if !bound {
            return Ok(false);
        }
        crate::input_authority::destination_superseded(target, scope.as_deref(), generation)
    }

    fn requires_scoped_destination(&self) -> bool {
        self.work_authorization_host
            .get()
            .is_some_and(|host| host.host().requires_scoped_destination())
    }

    /// Record the destination an admitted governed input names. Attribution
    /// only; staging requires it to be the current binding.
    fn bind_input_context_target(
        &mut self,
        input_id: &InputId,
        input: &Input,
    ) -> Result<(), RuntimeDriverError> {
        let Some(target) = crate::input_authority::input_context_target(input)? else {
            return Ok(());
        };
        self.bind_context_target(input_id, target)
    }

    /// Record `target`, the destination binding governed input `input_id`
    /// names (`input_authority::context_target_binding`), as
    /// [`Self::bind_input_context_target`] records an input's own. On a host
    /// that requires scoped destinations it first requires one of the
    /// document (`RequireScopedContext`), so recovered governed work waits,
    /// queued, until the registration owner binds its destination again.
    fn bind_context_target(
        &mut self,
        input_id: &InputId,
        target: String,
    ) -> Result<(), RuntimeDriverError> {
        let key = Self::dsl_key(input_id);
        let (governed, scoped) = self.with_dsl_state(|state| {
            (
                state.input_authority_bindings.contains_key(&key),
                state.scoped_context_generation > 0 || state.scoped_context_binding.is_some(),
            )
        });
        // Only a session document that serves (or requires) a scoped
        // destination records one; unscoped governed work is unchanged.
        if !governed || !(scoped || self.requires_scoped_destination()) {
            return Ok(());
        }
        if self.requires_scoped_destination()
            && !self.with_dsl_state(|state| state.scoped_context_required)
        {
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::RequireScopedContext,
                "RequireScopedContext",
            )?;
        }
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::BindInputContextTarget {
                input_id: key,
                target,
            },
            "BindInputContextTarget",
        )
    }

    /// Restore the destination a recovered governed input was admitted
    /// under, from its row's persisted witness. A reopened document is
    /// unbound until its owner binds it again, so recovery's ordinary
    /// recording skips it on a host where destinations are optional; the
    /// input was still admitted for that destination. Restoring it records
    /// attribution only: the input stages as before on such a host, and its
    /// destination's currentness is decided against it at each use (its
    /// destination-scoped operations and the disclosure of its result are
    /// refused while the document is unbound or bound elsewhere, current once
    /// that destination is bound again). This is fail-closed on purpose: on a
    /// host that never binds the document again after a reopen, the
    /// recovered input's destination-scoped operations stay refused, and the
    /// input never runs as unscoped work.
    fn restore_admitted_context_target(
        &mut self,
        input_id: &InputId,
        witness: &crate::input_state::ScopedDestinationWitness,
    ) -> Result<(), RuntimeDriverError> {
        let crate::input_state::ScopedDestinationWitness::Bound { binding } = witness else {
            return Ok(());
        };
        let key = Self::dsl_key(input_id);
        let (governed, recorded) = self.with_dsl_state(|state| {
            (
                state.input_authority_bindings.contains_key(&key),
                state.input_context_targets.contains_key(&key),
            )
        });
        if !governed || recorded {
            return Ok(());
        }
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::BindInputContextTarget {
                input_id: key,
                target: binding.clone(),
            },
            "BindInputContextTarget(recovered witness)",
        )
    }

    /// Bind this session document to one exact scoped destination, within
    /// its binder's final decision: `within` runs while this document's DSL
    /// authority is held and receives the binding's one transition, which it
    /// runs at most once. Once the transition ran, its result is the outcome;
    /// otherwise nothing changed and `within`'s refusal is returned.
    pub(crate) fn bind_scoped_context_within(
        &mut self,
        binding: String,
        scope: String,
        generation: u64,
        within: impl FnOnce(&mut dyn FnMut()) -> Result<(), RuntimeDriverError>,
    ) -> Result<(), RuntimeDriverError> {
        let mut input = Some(mm_dsl::MeerkatMachineInput::BindScopedContext {
            binding,
            scope,
            generation,
        });
        let mut applied = None;
        let decided = {
            let mut authority = self.dsl.lock();
            let mut commit = || {
                if let Some(input) = input.take() {
                    // The bound generation, read under the authority the
                    // transition is decided under.
                    let bound = authority.state().scoped_context_generation;
                    applied = Some((
                        bound,
                        crate::session_quiescence::doors::counted_apply(
                            &mut authority,
                            &self.dsl.quiescence,
                            input,
                        ),
                    ));
                }
            };
            within(&mut commit)
        };
        match (applied, decided) {
            (Some((bound, applied)), _) => {
                let transition = applied.map_err(|err| {
                    if generation <= bound {
                        RuntimeDriverError::ScopedContextGenerationNotAdvanced {
                            bound,
                            requested: generation,
                        }
                    } else {
                        RuntimeDriverError::Internal(format!(
                            "DSL rejected BindScopedContext: {err:?}"
                        ))
                    }
                })?;
                self.absorb_dsl_effects(transition.effects());
                Ok(())
            }
            (None, Err(refusal)) => Err(refusal),
            (None, Ok(())) => Err(RuntimeDriverError::ValidationFailed {
                reason: "the scoped context binder did not commit the binding".to_string(),
            }),
        }
    }

    /// Retire the current scoped destination of this session document.
    pub(crate) fn retire_scoped_context(
        &mut self,
        generation: u64,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RetireScopedContext { generation },
            "RetireScopedContext",
        )
    }

    pub(crate) fn with_dsl_state<R>(
        &self,
        body: impl FnOnce(&mm_dsl::MeerkatMachineState) -> R,
    ) -> R {
        let authority = self.dsl.lock();
        body(authority.state())
    }

    /// Read the current queue lane (FIFO) in admission order, as tracked by
    /// the driver-local DSL.
    fn dsl_queue_lane(&self) -> Vec<InputId> {
        self.lane_in_admission_order(mm_dsl::InputLane::Queue)
    }

    fn dsl_steer_lane(&self) -> Vec<InputId> {
        self.lane_in_admission_order(mm_dsl::InputLane::Steer)
    }

    fn lane_in_admission_order(&self, lane: mm_dsl::InputLane) -> Vec<InputId> {
        let mut candidates: Vec<(u64, String, InputId)> = self.with_dsl_state(|state| {
            self.admission_order
                .iter()
                .filter(|id| state.input_lane.get(&Self::dsl_key(id)).copied() == Some(lane))
                .cloned()
                .map(|id| {
                    let seq = state
                        .input_admission_seq
                        .get(&Self::dsl_key(&id))
                        .copied()
                        .unwrap_or(u64::MAX);
                    (seq, id.to_string(), id)
                })
                .collect()
        });
        candidates.sort_by(|(left_seq, left_id, _), (right_seq, right_id, _)| {
            left_seq.cmp(right_seq).then_with(|| left_id.cmp(right_id))
        });
        candidates.into_iter().map(|(_, _, id)| id).collect()
    }

    /// Read the tracked lifecycle phase for an input from the DSL.
    ///
    /// Authoritative: the DSL is the sole writer of `input_phases`. Returns
    /// `None` if the DSL has never seen this input (e.g. pre-admission or
    /// post-GC).
    pub fn input_phase(&self, input_id: &InputId) -> Option<InputLifecycleState> {
        let key = Self::dsl_key(input_id);
        let phase = self.with_dsl_state(|state| state.input_phases.get(&key).copied())?;
        Some(Self::input_phase_to_lifecycle(phase))
    }

    fn input_phase_required(
        &self,
        input_id: &InputId,
        context: &str,
    ) -> Result<InputLifecycleState, RuntimeDriverError> {
        self.input_phase(input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "generated input lifecycle phase missing {context} for input {input_id}"
            ))
        })
    }

    /// Project the DSL's typed [`mm_dsl::InputPhase`] onto the shell-side
    /// [`InputLifecycleState`]. The DSL never writes the pre-admission
    /// `Accepted` variant — admission always lands in `Queued` — so the
    /// projection is a total function over `InputPhase`.
    pub(crate) fn input_phase_to_lifecycle(phase: mm_dsl::InputPhase) -> InputLifecycleState {
        match phase {
            mm_dsl::InputPhase::Queued => InputLifecycleState::Queued,
            mm_dsl::InputPhase::Staged => InputLifecycleState::Staged,
            mm_dsl::InputPhase::Applied => InputLifecycleState::Applied,
            mm_dsl::InputPhase::AppliedPendingConsumption => {
                InputLifecycleState::AppliedPendingConsumption
            }
            mm_dsl::InputPhase::Consumed => InputLifecycleState::Consumed,
            mm_dsl::InputPhase::Superseded => InputLifecycleState::Superseded,
            mm_dsl::InputPhase::Coalesced => InputLifecycleState::Coalesced,
            mm_dsl::InputPhase::Abandoned => InputLifecycleState::Abandoned,
        }
    }

    fn terminal_lifecycle_to_input_phase(
        phase: InputLifecycleState,
    ) -> Result<mm_dsl::InputPhase, RuntimeDriverError> {
        match phase {
            InputLifecycleState::Consumed => Ok(mm_dsl::InputPhase::Consumed),
            InputLifecycleState::Superseded => Ok(mm_dsl::InputPhase::Superseded),
            InputLifecycleState::Coalesced => Ok(mm_dsl::InputPhase::Coalesced),
            InputLifecycleState::Abandoned => Ok(mm_dsl::InputPhase::Abandoned),
            other => Err(RuntimeDriverError::Internal(format!(
                "terminal input archive requires a terminal phase, got {other:?}"
            ))),
        }
    }

    /// Read the run association an input was last staged for, from the DSL.
    pub fn input_last_run_id(&self, input_id: &InputId) -> Option<RunId> {
        let key = Self::dsl_key(input_id);
        let raw = self.with_dsl_state(|state| state.input_run_associations.get(&key).cloned())?;
        raw.0.parse::<uuid::Uuid>().ok().map(RunId::from_uuid)
    }

    /// Read the committed boundary sequence for an input, from the DSL.
    pub fn input_last_boundary_sequence(&self, input_id: &InputId) -> Option<u64> {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| state.input_boundary_sequences.get(&key).copied())
    }

    /// Read the machine-owned per-run boundary counter for a run.
    ///
    /// This is the canonical committed run-boundary receipt frontier (dogma
    /// K10). Live checkpoints and the terminal boundary advance it through
    /// generated transitions; a run with no committed boundary has frontier
    /// 0 and its first durable receipt uses sequence 1.
    pub fn run_boundary_sequence(&self, run_id: &RunId) -> u64 {
        let key = mm_dsl::RunId::from_domain(run_id);
        self.with_dsl_state(|state| {
            state
                .live_boundary_context_sequence_by_run
                .get(&key)
                .copied()
                .unwrap_or(0)
        })
    }

    /// Derive the dense successor reserved for the run's terminal receipt.
    /// The generated machine validates and commits this candidate through
    /// `CommitTerminalBoundarySequence` before terminal realization.
    pub(crate) fn terminal_boundary_sequence(
        &self,
        run_id: &RunId,
    ) -> Result<u64, RuntimeDriverError> {
        self.run_boundary_sequence(run_id)
            .checked_add(1)
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "terminal boundary sequence overflow for run {run_id}"
                ))
            })
    }

    pub(crate) fn machine_commit_terminal_boundary_sequence(
        &mut self,
        run_id: &RunId,
        boundary_sequence: u64,
    ) -> Result<(), RuntimeDriverError> {
        let expected_run_id = mm_dsl::RunId::from_domain(run_id);
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::CommitTerminalBoundarySequence {
                run_id: expected_run_id.clone(),
                boundary_sequence,
            },
            "CommitTerminalBoundarySequence",
        )?;
        let mut committed = effects.into_iter().filter_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::TerminalBoundarySequenceCommitted {
                run_id,
                boundary_sequence,
            } => Some((run_id, boundary_sequence)),
            _ => None,
        });
        let Some((effect_run_id, effect_sequence)) = committed.next() else {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted no terminal boundary sequence for run {run_id}"
            )));
        };
        if committed.next().is_some()
            || effect_run_id != expected_run_id
            || effect_sequence != boundary_sequence
        {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted a mismatched terminal boundary sequence for run {run_id}"
            )));
        }
        Ok(())
    }

    /// Read the typed terminal outcome for an input, reconstructed from the
    /// DSL's typed terminal metadata maps.
    pub fn input_terminal_outcome(&self, input_id: &InputId) -> Option<InputTerminalOutcome> {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| Self::input_terminal_outcome_in_state(state, &key))
    }

    /// [`Self::input_terminal_outcome`] over one authority state the caller
    /// already holds: the typed terminal outcome of the input `key` names.
    pub(crate) fn input_terminal_outcome_in_state(
        state: &mm_dsl::MeerkatMachineState,
        key: &str,
    ) -> Option<InputTerminalOutcome> {
        let kind = state.input_terminal_kind.get(key).copied()?;
        match kind {
            mm_dsl::InputTerminalKind::Consumed => Some(InputTerminalOutcome::Consumed),
            mm_dsl::InputTerminalKind::Superseded => {
                let raw = state.input_superseded_by.get(key).cloned()?;
                let id = raw.parse::<uuid::Uuid>().ok().map(InputId::from_uuid)?;
                Some(InputTerminalOutcome::Superseded { superseded_by: id })
            }
            mm_dsl::InputTerminalKind::Coalesced => {
                let raw = state.input_aggregate_id.get(key).cloned()?;
                let id = raw.parse::<uuid::Uuid>().ok().map(InputId::from_uuid)?;
                Some(InputTerminalOutcome::Coalesced { aggregate_id: id })
            }
            mm_dsl::InputTerminalKind::Abandoned => {
                let reason = match state.input_abandon_reason.get(key).copied()? {
                    mm_dsl::InputAbandonReason::Retired => InputAbandonReason::Retired,
                    mm_dsl::InputAbandonReason::Reset => InputAbandonReason::Reset,
                    mm_dsl::InputAbandonReason::Stopped => InputAbandonReason::Stopped,
                    mm_dsl::InputAbandonReason::Destroyed => InputAbandonReason::Destroyed,
                    mm_dsl::InputAbandonReason::Cancelled => InputAbandonReason::Cancelled,
                    mm_dsl::InputAbandonReason::MaxAttemptsExhausted => {
                        let attempts = state
                            .input_abandon_attempt_count
                            .get(key)
                            .copied()
                            .unwrap_or(0) as u32;
                        InputAbandonReason::MaxAttemptsExhausted { attempts }
                    }
                    mm_dsl::InputAbandonReason::NeverExecuted => InputAbandonReason::NeverExecuted,
                    mm_dsl::InputAbandonReason::ToolProcessInterrupted => {
                        InputAbandonReason::ToolProcessInterrupted
                    }
                    mm_dsl::InputAbandonReason::RequeueExpired => {
                        InputAbandonReason::RequeueExpired
                    }
                    mm_dsl::InputAbandonReason::ResumeRefused => InputAbandonReason::ResumeRefused,
                    mm_dsl::InputAbandonReason::ResumedRunFailed => {
                        InputAbandonReason::ResumedRunFailed
                    }
                };
                Some(InputTerminalOutcome::Abandoned { reason })
            }
        }
    }

    pub(crate) fn input_is_terminal_by_authority(
        &self,
        input_id: &InputId,
    ) -> Result<bool, RuntimeDriverError> {
        let Some(phase) = self.input_phase(input_id) else {
            return Err(RuntimeDriverError::Internal(format!(
                "missing generated input lifecycle authority for '{input_id}'"
            )));
        };
        crate::meerkat_machine::input_phase_behavioral_terminality_via_authority(
            input_id,
            phase,
            self.input_terminal_outcome(input_id),
        )
        .map_err(RuntimeDriverError::Internal)
    }

    /// Whether a run has taken up an input of this driver that its boundary
    /// commit has not consumed yet: a generated input phase `Staged`,
    /// `Applied` or `AppliedPendingConsumption`.
    ///
    /// One complete, fallible observation of the phase authority. Every
    /// generated phase is read, and every ledger row must carry its
    /// generated phase: a row without one is an error, never "not pending".
    /// `Queued` input (and the compatibility `Accepted`) is not taken up by a
    /// run and does not count.
    pub(crate) fn run_input_awaits_boundary(&self) -> Result<bool, RuntimeDriverError> {
        let taken_up = self.with_dsl_state(|state| {
            state.input_phases.values().any(|phase| {
                matches!(
                    phase,
                    mm_dsl::InputPhase::Staged
                        | mm_dsl::InputPhase::Applied
                        | mm_dsl::InputPhase::AppliedPendingConsumption
                )
            })
        });
        if taken_up {
            return Ok(true);
        }
        for (input_id, _) in self.ledger.iter() {
            self.input_phase_required(input_id, "while reading run inputs awaiting a boundary")?;
        }
        Ok(false)
    }

    /// Drop `input_id`'s generated phase while keeping its ledger row: the
    /// incomplete phase authority a reader must refuse to answer from.
    #[cfg(test)]
    pub(crate) fn forget_input_phase_for_test(&self, input_id: &InputId) {
        let mut authority = self.dsl.lock();
        let mut state = authority.state().clone();
        state.input_phases.remove(&input_id.to_string());
        *authority = recover_ingress_dsl_authority(state);
    }

    fn input_is_non_terminal_by_authority(&self, input_id: &InputId) -> bool {
        match self.input_is_terminal_by_authority(input_id) {
            Ok(terminal) => !terminal,
            Err(err) => {
                tracing::error!(
                    input_id = %input_id,
                    error = %err,
                    "generated input terminality authority rejected non-terminal filter"
                );
                false
            }
        }
    }

    /// Read the attempt count for an input from the DSL.
    pub fn input_attempt_count(&self, input_id: &InputId) -> u32 {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| state.input_attempt_counts.get(&key).copied().unwrap_or(0))
            as u32
    }

    /// Read the machine-owned recovery lane for an input from the DSL.
    pub fn input_recovery_lane(&self, input_id: &InputId) -> Option<HandlingMode> {
        let key = Self::dsl_key(input_id);
        let lane = self.with_dsl_state(|state| state.input_recovery_lanes.get(&key).copied())?;
        Some(Self::handling_mode_from_admission_lane(lane))
    }

    // ---- Admission metadata accessors (read-only) ----

    /// The admission order as minted by the DSL's `input_admission_seq`.
    pub fn admission_order(&self) -> Vec<InputId> {
        let mut candidates: Vec<(u64, String, InputId)> = self.with_dsl_state(|state| {
            self.admission_order
                .iter()
                .map(|id| {
                    let seq = state
                        .input_admission_seq
                        .get(&Self::dsl_key(id))
                        .copied()
                        .unwrap_or(u64::MAX);
                    (seq, id.to_string(), id.clone())
                })
                .collect()
        });
        candidates.sort_by(|(left_seq, left_id, _), (right_seq, right_id, _)| {
            left_seq.cmp(right_seq).then_with(|| left_id.cmp(right_id))
        });
        candidates.into_iter().map(|(_, _, id)| id).collect()
    }

    /// Policy snapshot captured at admission time for a specific input.
    pub fn admitted_policy(&self, input_id: &InputId) -> Option<&PolicyDecision> {
        self.policy_snapshot.get(input_id)
    }

    /// Content shape captured at admission time.
    pub fn admitted_content_shape(&self, input_id: &InputId) -> Option<ContentShape> {
        self.content_shape.get(input_id).copied()
    }

    /// Request ID captured at admission time.
    pub fn admitted_request_id(&self, input_id: &InputId) -> Option<RequestId> {
        self.request_id.get(input_id).cloned().flatten()
    }

    /// Reservation key captured at admission time.
    pub fn admitted_reservation_key(&self, input_id: &InputId) -> Option<ReservationKey> {
        self.reservation_key.get(input_id).cloned().flatten()
    }

    /// Handling mode decided at admission time.
    pub fn admitted_handling_mode(&self, input_id: &InputId) -> Option<HandlingMode> {
        self.handling_mode.get(input_id).copied()
    }

    /// Runtime-loop semantics decided at admission time.
    pub fn admitted_runtime_semantics(&self, input_id: &InputId) -> Option<RuntimeInputSemantics> {
        self.runtime_semantics.get(input_id).copied()
    }
    pub fn input_admission_sequence(&self, input_id: &InputId) -> Option<u64> {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| state.input_admission_seq.get(&key).copied())
    }

    #[cfg(test)]
    pub(crate) fn input_runtime_boundary(
        &self,
        input_id: &InputId,
    ) -> Option<mm_dsl::RecoveredRunApplyBoundary> {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| state.input_runtime_boundary.get(&key).copied())
    }

    #[cfg(test)]
    pub(crate) fn input_runtime_execution_kind(
        &self,
        input_id: &InputId,
    ) -> Option<mm_dsl::RecoveredRuntimeExecutionKind> {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| state.input_runtime_execution_kind.get(&key).copied())
    }

    #[cfg(test)]
    pub(crate) fn input_peer_response_terminal_apply_intent(
        &self,
        input_id: &InputId,
    ) -> Option<mm_dsl::RecoveredPeerResponseTerminalApplyIntent> {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| {
            state
                .input_runtime_peer_response_terminal_apply_intent
                .get(&key)
                .copied()
        })
    }

    #[cfg(test)]
    pub(crate) fn input_is_prompt_for_batch(&self, input_id: &InputId) -> Option<bool> {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| state.input_is_prompt.get(&key).copied())
    }

    /// Conversation projection decided at admission time.
    pub fn admitted_primitive_projection(
        &self,
        input_id: &InputId,
    ) -> Option<RuntimeInputProjection> {
        self.primitive_projection.get(input_id).cloned()
    }

    /// Whether the input was classified as a prompt at admission.
    pub fn admitted_is_prompt(&self, input_id: &InputId) -> bool {
        self.is_prompt_set.contains(input_id)
    }

    /// Current DSL-tracked queue lane (FIFO in admission order).
    pub fn queue_lane(&self) -> Vec<InputId> {
        self.dsl_queue_lane()
    }

    /// Current DSL-tracked steer lane (FIFO in admission order).
    pub fn steer_lane(&self) -> Vec<InputId> {
        self.dsl_steer_lane()
    }

    /// The first input of the steer lane for which the machine holds a
    /// durable live-boundary delivery, when no live-boundary work runs for
    /// it. Such a steer still waits for a boundary of its run with nothing
    /// to register it there: the work its admission started did not outlive
    /// the process.
    pub(crate) fn durable_steer_waiting_without_work(&self) -> Option<InputId> {
        let lane = self.dsl_steer_lane();
        let head = self.with_dsl_state(|state| {
            lane.into_iter().find(|input_id| {
                state
                    .input_live_boundary_delivery
                    .get(&Self::dsl_key(input_id))
                    .copied()
                    == Some(mm_dsl::LiveBoundaryDelivery::DurableAppend)
            })
        })?;
        (!self.durable_steer_order.is_working(&head)).then_some(head)
    }

    /// DSL-tracked lifecycle phase for the given input, if known.
    pub fn ingress_lifecycle(&self, input_id: &InputId) -> Option<InputLifecycleState> {
        self.input_phase(input_id)
    }

    pub(crate) fn control_handle(&self) -> Arc<StdRwLock<RuntimeControlProjection>> {
        self.control.clone()
    }

    /// Clone of the session's staged -> executing window cell.
    ///
    /// The machine's session entry fetches this at registration (the same
    /// conduit as [`Self::control_handle`]) and the runtime loop fetches it
    /// under the brief driver lock at staging, so both ends observe the one
    /// cell this driver created.
    pub(crate) fn run_start_window_handle(&self) -> crate::run_progress::SharedRunStartWindowCell {
        self.run_start_window.clone()
    }

    fn control_snapshot(&self) -> RuntimeControlProjection {
        self.read_control_projection().clone()
    }

    pub fn silent_comms_intents(&self) -> Vec<String> {
        self.with_dsl_state(|state| state.silent_intent_overrides.iter().cloned().collect())
    }

    fn matches_silent_intent_authority(&self, input: &Input) -> bool {
        self.with_dsl_state(|state| {
            let intents = state
                .silent_intent_overrides
                .iter()
                .cloned()
                .collect::<Vec<_>>();
            crate::silent_intent::matches_silent_intent(input, &intents)
        })
    }

    pub(crate) fn validate_queue_payloads(&self, context: &str) -> Result<(), RuntimeDriverError> {
        for (lane, input_ids) in [
            ("queue", self.dsl_queue_lane()),
            ("steer", self.dsl_steer_lane()),
        ] {
            for input_id in input_ids {
                if self
                    .ledger
                    .get(&input_id)
                    .and_then(|state| state.persisted_input.as_ref())
                    .is_none()
                {
                    return Err(RuntimeDriverError::Internal(format!(
                        "{context}: machine-owned {lane} lane references input {input_id} without a persisted payload"
                    )));
                }
            }
        }
        Ok(())
    }

    fn hydrate_lane_prefix(
        &self,
        lane: &str,
        lane_ids: &[InputId],
        expected_prefix: &[InputId],
    ) -> Result<Vec<(InputId, Input)>, RuntimeDriverError> {
        if !lane_ids.starts_with(expected_prefix) {
            return Err(RuntimeDriverError::Internal(format!(
                "authorized runtime batch from {lane} did not match the machine-owned lane prefix exactly: expected {expected_prefix:?}, lane={lane_ids:?}"
            )));
        }
        expected_prefix
            .iter()
            .map(|input_id| {
                let input = self
                    .ledger
                    .get(input_id)
                    .and_then(|state| state.persisted_input.clone())
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "machine-owned {lane} lane references input {input_id} without a persisted payload"
                        ))
                    })?;
                Ok((input_id.clone(), input))
            })
            .collect()
    }

    /// Admit a store-recovered input into the driver's ingress tracking.
    /// Called by the persistent driver during crash recovery to ensure the
    /// driver knows about inputs loaded from the store before `Recover` fires.
    ///
    /// Important: this first submits a recovered-admission witness to
    /// MeerkatMachine. Mechanical metadata is re-materialized only after that
    /// generated authority accepts the persisted kind/lane/semantics tuple.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn admit_recovered_to_ingress(
        &mut self,
        work_id: InputId,
        runtime_semantics: RuntimeInputSemantics,
        recovered_state: &InputState,
        recovered_seed: &InputStateSeed,
        request_id: Option<RequestId>,
        reservation_key: Option<ReservationKey>,
        admission_sequence_recovery: Option<mm_dsl::RecoveredInputNormalizationReasonKind>,
    ) -> Result<(), RuntimeDriverError> {
        let persisted_input = recovered_state.persisted_input.as_ref().ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "store corruption: recovered input '{work_id}' has no persisted input; cannot validate recovered admission witness"
            ))
        })?;
        let input_kind = persisted_input.kind();
        let handling_mode = recovered_seed.recovery_lane.ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "store corruption: recovered input '{work_id}' missing generated recovery lane witness"
            ))
        })?;
        let content_shape = ContentShape::from_kind(input_kind);
        let primitive_projection = crate::input::runtime_input_projection(persisted_input);
        let is_prompt = matches!(persisted_input, Input::Prompt(_));

        self.apply_recovered_admission_witness(
            &work_id,
            input_kind,
            handling_mode,
            runtime_semantics,
        )?;
        let runtime_grouping = matches!(
            recovered_seed.phase,
            InputLifecycleState::Accepted | InputLifecycleState::Queued
        )
        .then_some((runtime_semantics, is_prompt));
        self.apply_recovered_lifecycle(
            &work_id,
            recovered_seed,
            admission_sequence_recovery,
            runtime_grouping,
        )?;
        self.recover_notice_and_acknowledgement(&work_id, recovered_state, recovered_seed)?;
        let own = recovered_state
            .authority_contributors
            .iter()
            .find(|item| item.input_id() == &work_id);
        match (own, persisted_input.header().authority_association.as_ref()) {
            (Some(original), Some(association)) if original.association() == association => {
                let (binding, batch) = crate::input_authority::generated_binding(persisted_input)?;
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::BindInputAuthority {
                        input_id: Self::dsl_key(&work_id),
                        authority_binding: binding
                            .ok_or_else(crate::input_authority::unavailable)?,
                        authority_batch_key: batch
                            .ok_or_else(crate::input_authority::unavailable)?,
                    },
                    "BindInputAuthority(recovered row)",
                )?;
                self.bind_input_context_target(&work_id, persisted_input)?;
                self.restore_admitted_context_target(
                    &work_id,
                    &recovered_state.scoped_destination,
                )?;
            }
            (None, None) if recovered_state.authority_contributors.is_empty() => {
                // An ungoverned row whose host supplied a requester keeps its
                // requester's batch key, so a recovered input still never
                // shares a run with another requester's.
                let requester = persisted_input.header().requester.as_ref();
                if requester != recovered_state.requester.as_ref() {
                    return Err(crate::input_authority::unavailable());
                }
                if let Some(requester) = requester {
                    self.dsl_apply(
                        mm_dsl::MeerkatMachineInput::BindInputRequesterBatchKey {
                            input_id: Self::dsl_key(&work_id),
                            authority_batch_key: crate::input_authority::requester_batch_key(
                                requester,
                            )?,
                        },
                        "BindInputRequesterBatchKey(recovered row)",
                    )?;
                }
            }
            // A recovered resume of retained work is bound under its canonical
            // original contributor, as at admission.
            (None, None)
                if recovered_state.retained_resume.is_some()
                    && !recovered_state.authority_contributors.is_empty() =>
            {
                let canonical = recovered_state
                    .authority_contributors
                    .first()
                    .ok_or_else(crate::input_authority::unavailable)?;
                let (binding, batch) =
                    crate::input_authority::association_binding(canonical.association())?;
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::BindInputAuthority {
                        input_id: Self::dsl_key(&work_id),
                        authority_binding: binding
                            .ok_or_else(crate::input_authority::unavailable)?,
                        authority_batch_key: batch
                            .ok_or_else(crate::input_authority::unavailable)?,
                    },
                    "BindInputAuthority(recovered retained resume)",
                )?;
                // The stored input carries no retained-resume grant (it does
                // not survive the store), so the destination is read from the
                // canonical original, as at admission: the recovered resume
                // then waits for its destination as a recovered prompt does.
                let target = crate::input_authority::context_target_binding(
                    &canonical.association().candidate().target,
                )?;
                self.bind_context_target(&work_id, target)?;
                self.restore_admitted_context_target(
                    &work_id,
                    &recovered_state.scoped_destination,
                )?;
            }
            _ => return Err(crate::input_authority::unavailable()),
        }
        self.register_accepted_idempotency(&work_id, recovered_state.idempotency_key.as_ref())?;
        self.record_admission_metadata(
            &work_id,
            &content_shape,
            handling_mode,
            runtime_semantics,
            primitive_projection,
            is_prompt,
            None,
            request_id.as_ref(),
            reservation_key.as_ref(),
        );
        Ok(())
    }

    fn apply_recovered_admission_witness(
        &mut self,
        work_id: &InputId,
        input_kind: crate::identifiers::InputKind,
        handling_mode: HandlingMode,
        runtime_semantics: RuntimeInputSemantics,
    ) -> Result<(), RuntimeDriverError> {
        let terminal_apply_intent = runtime_semantics
            .peer_response_terminal_apply_intent
            .map(mm_dsl::RecoveredPeerResponseTerminalApplyIntent::from);
        let runtime_boundary =
            mm_dsl::RecoveredRunApplyBoundary::try_from(runtime_semantics.boundary).map_err(
                |err| {
                    RuntimeDriverError::Internal(format!(
                        "store corruption: recovered input '{work_id}' has unsupported runtime boundary: {err}"
                    ))
                },
            )?;

        let runtime_execution_kind = mm_dsl::RecoveredRuntimeExecutionKind::try_from(
            runtime_semantics.execution_kind,
        )
        .map_err(|err| {
            RuntimeDriverError::Internal(format!(
                "store corruption: recovered input '{work_id}' has unsupported runtime execution kind: {err}"
            ))
        })?;
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RecoverAdmittedInput {
                input_id: Self::dsl_key(work_id),
                input_kind: mm_dsl::RecoveredInputKind::from(input_kind),
                runtime_boundary,
                runtime_execution_kind,
                runtime_peer_response_terminal_apply_intent: terminal_apply_intent,
                lane: mm_dsl::InputLane::from(handling_mode),
            },
            "RecoverAdmittedInput",
        )
        .map_err(|err| {
            RuntimeDriverError::Internal(format!(
                "store corruption: recovered input '{work_id}' rejected by generated recovered-admission authority: {err}"
            ))
        })
    }

    pub(crate) fn recover_terminal_input_lifecycle(
        &mut self,
        work_id: &InputId,
        recovered_seed: &InputStateSeed,
        idempotency_key: Option<&IdempotencyKey>,
    ) -> Result<(), RuntimeDriverError> {
        let terminal = crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
            work_id,
            recovered_seed,
        )
        .map_err(RuntimeDriverError::Internal)?;
        if !terminal {
            return Err(RuntimeDriverError::Internal(format!(
                "terminal recovery path received non-terminal input '{work_id}'"
            )));
        }
        self.apply_recovered_lifecycle(work_id, recovered_seed, None, None)?;
        self.register_accepted_idempotency(work_id, idempotency_key)
    }

    fn lifecycle_to_input_phase(lifecycle: InputLifecycleState) -> mm_dsl::InputPhase {
        match lifecycle {
            // The DSL never represents the pre-admission `Accepted` state —
            // admission lands directly in `Queued` so recovery normalizes
            // both shell variants onto the same DSL slot.
            InputLifecycleState::Accepted | InputLifecycleState::Queued => {
                mm_dsl::InputPhase::Queued
            }
            InputLifecycleState::Staged => mm_dsl::InputPhase::Staged,
            InputLifecycleState::Applied => mm_dsl::InputPhase::Applied,
            InputLifecycleState::AppliedPendingConsumption => {
                mm_dsl::InputPhase::AppliedPendingConsumption
            }
            InputLifecycleState::Consumed => mm_dsl::InputPhase::Consumed,
            InputLifecycleState::Superseded => mm_dsl::InputPhase::Superseded,
            InputLifecycleState::Coalesced => mm_dsl::InputPhase::Coalesced,
            InputLifecycleState::Abandoned => mm_dsl::InputPhase::Abandoned,
        }
    }

    fn apply_recovered_lifecycle(
        &mut self,
        work_id: &InputId,
        recovered_seed: &InputStateSeed,
        admission_sequence_recovery: Option<mm_dsl::RecoveredInputNormalizationReasonKind>,
        runtime_grouping: Option<(RuntimeInputSemantics, bool)>,
    ) -> Result<(), RuntimeDriverError> {
        let key = Self::dsl_key(work_id);
        let lifecycle_state = recovered_seed.phase;
        crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
            work_id,
            recovered_seed,
        )
        .map_err(RuntimeDriverError::Internal)?;
        let (terminal_kind, superseded_by, aggregate_id, abandon_reason, abandon_attempt_count) =
            match recovered_seed.terminal_outcome.clone() {
                Some(InputTerminalOutcome::Consumed) => (
                    Some(mm_dsl::InputTerminalKind::Consumed),
                    None,
                    None,
                    None,
                    0,
                ),
                Some(InputTerminalOutcome::Superseded { superseded_by }) => (
                    Some(mm_dsl::InputTerminalKind::Superseded),
                    Some(superseded_by.to_string()),
                    None,
                    None,
                    0,
                ),
                Some(InputTerminalOutcome::Coalesced { aggregate_id }) => (
                    Some(mm_dsl::InputTerminalKind::Coalesced),
                    None,
                    Some(aggregate_id.to_string()),
                    None,
                    0,
                ),
                Some(InputTerminalOutcome::Abandoned { reason }) => {
                    let abandon_attempt_count = match &reason {
                        InputAbandonReason::MaxAttemptsExhausted { attempts } => {
                            u64::from(*attempts)
                        }
                        _ => u64::from(recovered_seed.attempt_count),
                    };
                    (
                        Some(mm_dsl::InputTerminalKind::Abandoned),
                        None,
                        None,
                        Some(mm_dsl::InputAbandonReason::from(&reason)),
                        abandon_attempt_count,
                    )
                }
                None => (None, None, None, None, 0),
            };
        let recovery_lane = recovered_seed.recovery_lane.map(mm_dsl::InputLane::from);
        let lane = matches!(lifecycle_state, InputLifecycleState::Queued)
            .then_some(recovery_lane)
            .flatten();
        // The delivery class the machine stamped on the row at admission goes
        // back with the row's other admission stamps. The machine decides
        // whether the recovered input keeps it.
        let live_boundary_delivery = runtime_grouping
            .and_then(|(runtime_semantics, _)| runtime_semantics.live_boundary_delivery())
            .map(mm_dsl::LiveBoundaryDelivery::from);
        let (
            runtime_boundary,
            runtime_execution_kind,
            runtime_peer_response_terminal_apply_intent,
            is_prompt,
        ) = if let Some((runtime_semantics, is_prompt)) = runtime_grouping {
            let runtime_boundary = mm_dsl::RecoveredRunApplyBoundary::try_from(
                    runtime_semantics.boundary,
                )
                .map_err(|err| {
                    RuntimeDriverError::Internal(format!(
                        "input '{work_id}' has unsupported runtime boundary for recovered grouping: {err}"
                    ))
                })?;
            let runtime_execution_kind = mm_dsl::RecoveredRuntimeExecutionKind::try_from(
                runtime_semantics.execution_kind,
            )
            .map_err(|err| {
                RuntimeDriverError::Internal(format!(
                    "store corruption: input '{work_id}' has unsupported runtime execution kind for recovered grouping: {err}"
                ))
            })?;
            (
                Some(runtime_boundary),
                Some(runtime_execution_kind),
                runtime_semantics
                    .peer_response_terminal_apply_intent
                    .map(mm_dsl::RecoveredPeerResponseTerminalApplyIntent::from),
                is_prompt,
            )
        } else {
            (None, None, None, false)
        };
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RecoverInputLifecycle {
                input_id: key,
                phase: Self::lifecycle_to_input_phase(lifecycle_state),
                terminal_kind,
                superseded_by,
                aggregate_id,
                abandon_reason,
                abandon_attempt_count,
                attempt_count: u64::from(recovered_seed.attempt_count),
                run_id: recovered_seed
                    .last_run_id
                    .as_ref()
                    .map(mm_dsl::RunId::from_domain),
                boundary_sequence: recovered_seed.last_boundary_sequence,
                admission_sequence: recovered_seed.admission_sequence,
                admission_sequence_recovery,
                recovery_lane,
                lane,
                runtime_boundary,
                runtime_execution_kind,
                runtime_peer_response_terminal_apply_intent,
                is_prompt,
                live_boundary_delivery,
            },
            "RecoverInputLifecycle",
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn record_admission_metadata(
        &mut self,
        work_id: &InputId,
        content_shape: &ContentShape,
        handling_mode: HandlingMode,
        runtime_semantics: RuntimeInputSemantics,
        primitive_projection: RuntimeInputProjection,
        is_prompt: bool,
        policy: Option<&PolicyDecision>,
        request_id: Option<&RequestId>,
        reservation_key: Option<&ReservationKey>,
    ) {
        self.admission_order.insert(work_id.clone());
        self.content_shape.insert(work_id.clone(), *content_shape);
        self.handling_mode.insert(work_id.clone(), handling_mode);
        self.runtime_semantics
            .insert(work_id.clone(), runtime_semantics);
        if let Some(state) = self.ledger.get_mut(work_id) {
            state.runtime_semantics = Some(runtime_semantics);
        }
        self.primitive_projection
            .insert(work_id.clone(), primitive_projection);
        if is_prompt {
            self.is_prompt_set.insert(work_id.clone());
        } else {
            self.is_prompt_set.remove(work_id);
        }
        self.request_id.insert(work_id.clone(), request_id.cloned());
        self.reservation_key
            .insert(work_id.clone(), reservation_key.cloned());
        if let Some(policy) = policy {
            self.policy_snapshot.insert(work_id.clone(), policy.clone());
        } else {
            self.policy_snapshot.remove(work_id);
        }
    }

    fn sync_terminal_projection_from_machine(
        &mut self,
        input_id: &InputId,
        from_phase: InputLifecycleState,
        expected_phase: InputLifecycleState,
        reason: &'static str,
    ) -> Result<(), RuntimeDriverError> {
        let phase = self.input_phase(input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "machine terminal projection missing input phase for {input_id}"
            ))
        })?;
        if phase != expected_phase {
            return Err(RuntimeDriverError::Internal(format!(
                "machine terminal projection for {input_id} was {phase:?}, expected {expected_phase:?}"
            )));
        }

        let terminal_outcome = self.input_terminal_outcome(input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "machine terminal projection missing terminal outcome for {input_id}"
            ))
        })?;
        let terminal_matches_phase = matches!(
            (&phase, &terminal_outcome),
            (
                InputLifecycleState::Superseded,
                InputTerminalOutcome::Superseded { .. }
            ) | (
                InputLifecycleState::Coalesced,
                InputTerminalOutcome::Coalesced { .. }
            ) | (
                InputLifecycleState::Consumed,
                InputTerminalOutcome::Consumed
            ) | (
                InputLifecycleState::Abandoned,
                InputTerminalOutcome::Abandoned { .. }
            )
        );
        if !terminal_matches_phase {
            return Err(RuntimeDriverError::Internal(format!(
                "machine terminal projection for {input_id} had incoherent outcome {terminal_outcome:?}"
            )));
        }

        let Some(state) = self.ledger.get_mut(input_id) else {
            return Err(RuntimeDriverError::Internal(format!(
                "machine terminal projection missing ledger row for {input_id}"
            )));
        };
        let now = Utc::now();
        state.history.push(InputStateHistoryEntry {
            timestamp: now,
            from: from_phase,
            to: phase,
            reason: Some(reason.into()),
        });
        state.updated_at = now;
        // The terminal phases this driver realizes for an input it had
        // queued pass here, in the critical section of the end itself: the
        // end of a peer request's or a plain peer message's input is
        // reported to the machine, which holds what the end was. An abandon
        // may owe the peer an answer. A message whose input ended in any
        // other way (a run finished with it, a later input superseded it,
        // an aggregate absorbed it) owes nothing and its sender's record
        // ends. Two things do not pass here. A run that failed and whose
        // input went back to its lane is no end. An input consumed at its
        // accept ends there: no completion is made for it, and the comms
        // drain ends its sender's record itself.
        self.report_peer_input_end(input_id);
        Ok(())
    }

    /// Apply the already-decided "persist and queue" admission plan.
    ///
    /// Mirrors the deleted `RuntimeIngressEffect::PersistAndQueue` +
    /// `EnqueueTo/Front` + `Coalesce/Supersede` sequence — each step runs
    /// inline here, directly against the DSL and per-input state, without
    /// going through a helper authority.
    #[allow(clippy::too_many_arguments)]
    fn apply_persist_and_queue(
        &mut self,
        input_id: &InputId,
        input: &Input,
        content_shape: &ContentShape,
        handling_mode: HandlingMode,
        runtime_semantics: RuntimeInputSemantics,
        primitive_projection: RuntimeInputProjection,
        is_prompt: bool,
        policy: &PolicyDecision,
        mut state: InputState,
        queue_action: AdmissionQueueAction,
        existing_action: Option<&ExistingQueuedAdmissionAction>,
        operator_notice: Option<crate::input::OperatorNoticeMark>,
    ) -> Result<(), RuntimeDriverError> {
        // 1. DSL phase transition (authoritative). Admission lane mirrors
        //    the resolved handling_mode; the DSL owns lane membership from
        //    first touch.
        let admission_lane = mm_dsl::InputLane::from(handling_mode);
        let admission_key = Self::dsl_key(input_id);
        let (admission_input, admission_label) = match admission_lane {
            mm_dsl::InputLane::Queue => (
                mm_dsl::MeerkatMachineInput::QueueAccepted {
                    input_id: admission_key,
                },
                "QueueAccepted",
            ),
            mm_dsl::InputLane::Steer => (
                mm_dsl::MeerkatMachineInput::SteerAccepted {
                    input_id: admission_key,
                },
                "SteerAccepted",
            ),
        };
        // A planned supersede is the accept step's own: the machine applies
        // it in that step when the earlier input still waits, and drops the
        // plan there either way. The earlier input's phase is read before
        // the step for the ledger's history.
        let planned_supersede = match existing_action {
            Some(ExistingQueuedAdmissionAction::Supersede { existing_id }) => Some((
                existing_id,
                self.input_phase_required(existing_id, "before superseding")?,
            )),
            _ => None,
        };
        self.dsl_apply(admission_input, admission_label)?;

        // 2. Handle supersession / coalescing of an existing queued input.
        //    The new input is already present in the machine-owned lane. A
        //    coalesced one transitions to its terminal state here, and the
        //    DSL transition owns its lane removal. A superseded one ended in
        //    the accept step above: the ledger follows what the machine did.
        if let Some((existing_id, from_phase)) = planned_supersede
            && self.input_phase(existing_id) == Some(InputLifecycleState::Superseded)
        {
            self.sync_terminal_projection_from_machine(
                existing_id,
                from_phase,
                InputLifecycleState::Superseded,
                "Supersede",
            )?;
            // The accept step recorded the earlier input's terminal and
            // emits no lifecycle effect for it, so its end is published
            // here: a waiter for that input's next step is told now, not at
            // the end of its settle bound.
            self.publish_input_transition();
        }
        if let Some(action) = existing_action {
            match action {
                ExistingQueuedAdmissionAction::Coalesce { existing_id } => {
                    let existing = self
                        .ledger
                        .get(existing_id)
                        .ok_or_else(crate::input_authority::unavailable)?;
                    state
                        .authority_contributors
                        .extend(existing.authority_contributors.iter().cloned());
                    let existing_key = Self::dsl_key(existing_id);
                    let aggregate_key = Self::dsl_key(input_id);
                    let from_phase = self.input_phase_required(existing_id, "before coalescing")?;
                    self.dsl_apply(
                        mm_dsl::MeerkatMachineInput::CoalesceInput {
                            input_id: existing_key,
                            aggregate_id: aggregate_key,
                        },
                        "CoalesceInput",
                    )?;
                    self.sync_terminal_projection_from_machine(
                        existing_id,
                        from_phase,
                        InputLifecycleState::Coalesced,
                        "Coalesce",
                    )?;
                }
                // Applied by the accept step, read above.
                ExistingQueuedAdmissionAction::Supersede { .. } => {}
            }
        }

        // 3. Apply generated queue ordering/reroute facts. When the
        //    queue_action's target differs from the admission lane (e.g.
        //    priority reroute), the shell emits a `ChangeLane` transition
        //    rather than writing `input_lane` directly.
        match queue_action {
            AdmissionQueueAction::None => {}
            AdmissionQueueAction::EnqueueTo { target } => {
                let target_lane = mm_dsl::InputLane::from(target);
                if target_lane != admission_lane {
                    self.dsl_apply(
                        mm_dsl::MeerkatMachineInput::ChangeLane {
                            input_id: Self::dsl_key(input_id),
                            new_lane: target_lane,
                        },
                        "ChangeLane",
                    )?;
                }
            }
            AdmissionQueueAction::EnqueueFront { target } => {
                let key = Self::dsl_key(input_id);
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::PrioritizeInput {
                        input_id: key.clone(),
                    },
                    "PrioritizeInput",
                )?;
                let target_lane = mm_dsl::InputLane::from(target);
                if target_lane != admission_lane {
                    self.dsl_apply(
                        mm_dsl::MeerkatMachineInput::ChangeLane {
                            input_id: key,
                            new_lane: target_lane,
                        },
                        "ChangeLane",
                    )?;
                }
            }
        }

        // 4. An urgent operator notice, sent through a host notice entry.
        //    The machine admits it: its guards are the rule (a prompt of
        //    host origin, queued in the Queue lane), and it gives the notice
        //    the next notice sequence, ahead of every other queued input.
        if operator_notice.is_some() {
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::AdmitUrgentOperatorNotice {
                    input_id: Self::dsl_key(input_id),
                    input_origin: mm_dsl::AdmissionInputOriginKind::from(&input.header().source),
                },
                "AdmitUrgentOperatorNotice",
            )?;
            state.operator_notice = Some(crate::operator_notice::OperatorNoticeState::default());
        }

        self.register_accepted_idempotency(input_id, state.idempotency_key.as_ref())?;

        let now = Utc::now();
        state.persisted_input = Some(input.clone());
        state.policy = Some(PolicySnapshot {
            version: policy.policy_version,
            decision: policy.clone(),
        });
        state.history.push(InputStateHistoryEntry {
            timestamp: now,
            from: InputLifecycleState::Accepted,
            to: InputLifecycleState::Queued,
            reason: Some("QueueAccepted".into()),
        });
        state.updated_at = now;
        self.ledger.accept(state);
        self.record_admission_metadata(
            input_id,
            content_shape,
            handling_mode,
            runtime_semantics,
            primitive_projection,
            is_prompt,
            Some(policy),
            None,
            None,
        );

        self.emit_event(RuntimeEvent::InputLifecycle(
            InputLifecycleEvent::Accepted {
                input_id: input_id.clone(),
            },
        ));
        self.emit_event(RuntimeEvent::InputLifecycle(InputLifecycleEvent::Queued {
            input_id: input_id.clone(),
        }));

        Ok(())
    }

    pub fn is_idle(&self) -> bool {
        self.runtime_phase_snapshot() == RuntimeState::Idle
    }

    pub fn phase(&self) -> RuntimeState {
        self.runtime_phase_snapshot()
    }

    fn runtime_phase_snapshot(&self) -> RuntimeState {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::runtime_phase_from_authority(&authority)
    }

    pub fn current_run_id(&self) -> Option<RunId> {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::current_run_id_from_authority(&authority)
    }

    pub fn pre_run_phase(&self) -> Option<RuntimeState> {
        let authority = self.shared_dsl_authority();
        let authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::meerkat_machine::dsl_authority::pre_run_phase_from_authority(&authority)
    }

    fn contract_session_authority_id(&self) -> mm_dsl::SessionId {
        self.runtime_id
            .session_id()
            .map(|session_id| mm_dsl::SessionId::from_domain(&session_id))
            .unwrap_or_else(|| mm_dsl::SessionId::from(self.runtime_id.to_string()))
    }

    pub(crate) fn ensure_contract_session_authority(
        &mut self,
    ) -> Result<mm_dsl::SessionId, RuntimeDriverError> {
        let existing = {
            let authority = self.shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            authority.state().session_id.clone()
        };
        if let Some(session_id) = existing {
            return Ok(session_id);
        }

        let session_id = self.contract_session_authority_id();
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RegisterSession {
                session_id: session_id.clone(),
                // Contract-test authority: no runtime session entry exists, so
                // there is no entry epoch to register under.
                runtime_epoch_id: None,
                initial_run_start_holds: std::collections::BTreeSet::new(),
            },
            "ContractRegisterSession",
        )?;
        self.sync_control_projection_from_dsl_authority();
        Ok(session_id)
    }

    /// Contract helper for external tests that need to start a run through the
    /// same DSL authority used by the runtime loop.
    #[doc(hidden)]
    /// A held run start (#1500) establishes nothing; this path cannot park,
    /// so it refuses.
    fn refuse_held_run_start(
        effects: &[mm_dsl::MeerkatMachineEffect],
    ) -> Result<(), RuntimeDriverError> {
        if effects
            .iter()
            .any(|effect| matches!(effect, mm_dsl::MeerkatMachineEffect::RunStartHeld))
        {
            return Err(RuntimeDriverError::ValidationFailed {
                reason: "run starts are held: the member's mob is stopped".to_string(),
            });
        }
        Ok(())
    }

    pub fn contract_begin_run_authority(
        &mut self,
        run_id: RunId,
    ) -> Result<(), RuntimeDriverError> {
        let from = self.runtime_phase_snapshot();
        if from == RuntimeState::Running && self.current_run_id().as_ref() == Some(&run_id) {
            return Ok(());
        }

        let session_id = self.ensure_contract_session_authority()?;
        if from == RuntimeState::Retired {
            let authority = self.shared_dsl_authority();
            let mut authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let transition = crate::session_quiescence::doors::counted_apply_signal(
                &mut authority,
                &self.dsl.quiescence,
                mm_dsl::MeerkatMachineSignal::DrainQueuedRun {
                    run_id: mm_dsl::RunId::from_domain(&run_id),
                },
            )
            .map_err(|err| {
                RuntimeDriverError::Internal(crate::meerkat_machine::dsl_authority::map_error(
                    err,
                    "ContractDrainQueuedRun",
                ))
            })?;
            Self::refuse_held_run_start(transition.effects())?;
        } else {
            let effects = self.dsl_apply_effects(
                mm_dsl::MeerkatMachineInput::Prepare {
                    session_id,
                    run_id: mm_dsl::RunId::from_domain(&run_id),
                },
                "ContractPrepareRun",
            )?;
            Self::refuse_held_run_start(&effects)?;
        }
        self.sync_control_projection_from_dsl_authority();
        Ok(())
    }

    fn set_phase(&mut self, next_phase: RuntimeState) -> RuntimeState {
        let mut control = self.write_control_projection();
        let from_phase = control.phase;
        control.phase = next_phase;
        from_phase
    }

    fn transition_phase(&mut self, next_phase: RuntimeState) {
        let from_phase = self.set_phase(next_phase);
        self.emit_event(RuntimeEvent::RuntimeStateChange(RuntimeStateChangeEvent {
            from: from_phase,
            to: next_phase,
        }));
    }

    pub(crate) fn set_control_projection(
        &mut self,
        next_phase: RuntimeState,
        current_run_id: Option<RunId>,
        pre_run_phase: Option<RuntimeState>,
    ) {
        if self.control_snapshot().phase == next_phase {
            self.write_control_projection().phase = next_phase;
        } else {
            self.transition_phase(next_phase);
        }
        let mut control = self.write_control_projection();
        control.current_run_id = current_run_id;
        control.pre_run_phase = pre_run_phase;
    }

    pub(crate) fn sync_control_projection_from_dsl_authority(&mut self) {
        let (phase, current_run_id, pre_run_phase) = {
            let authority = self.shared_dsl_authority();
            let authority = authority
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                crate::meerkat_machine::dsl_authority::runtime_phase_from_authority(&authority),
                crate::meerkat_machine::dsl_authority::current_run_id_from_authority(&authority),
                crate::meerkat_machine::dsl_authority::pre_run_phase_from_authority(&authority),
            )
        };
        self.set_control_projection(phase, current_run_id, pre_run_phase);
    }

    pub(crate) fn apply_runtime_executor_exited_authority(
        &mut self,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RuntimeExecutorExited,
            "RuntimeExecutorExited",
        )
    }

    /// Drain and return the accumulated post-admission signal.
    ///
    /// Returns the strongest signal seen since the last drain and resets to `None`.
    pub fn take_post_admission_signal(&mut self) -> PostAdmissionSignal {
        std::mem::replace(&mut self.post_admission_signal, PostAdmissionSignal::None)
    }

    /// Inspect the current typed post-admission signal without draining it.
    pub fn post_admission_signal(&self) -> PostAdmissionSignal {
        self.post_admission_signal
    }

    /// Drain the typed signal and return whether wake is needed (backward-compat).
    ///
    /// **Deprecated**: prefer `take_post_admission_signal()` for typed semantics.
    /// This drains the signal and returns `should_wake()`.
    pub fn take_wake_requested(&mut self) -> bool {
        // Note: we DON'T drain here — take_process_requested is always
        // called immediately after and expects to see the same signal.
        self.post_admission_signal.should_wake()
    }

    /// Return whether immediate processing was requested and drain (backward-compat).
    ///
    /// **Deprecated**: prefer `take_post_admission_signal()` for typed semantics.
    /// Must be called after `take_wake_requested()`. Drains the signal.
    pub fn take_process_requested(&mut self) -> bool {
        let signal = std::mem::replace(&mut self.post_admission_signal, PostAdmissionSignal::None);
        signal.should_process_immediately()
    }

    /// Take the runtime events recorded since the last drain, oldest first.
    ///
    /// The driver keeps at most the newest 256 undrained events: an event
    /// recorded while 256 are undrained drops the oldest of them, so a
    /// caller that drains less often than that receives the newest 256 and
    /// not the ones before them. A drain empties the record.
    ///
    /// An operation of the driver that fails and rolls its state back
    /// removes the events it recorded. It does not put back an event the
    /// bound dropped while it ran.
    pub fn drain_events(&mut self) -> Vec<RuntimeEventEnvelope> {
        self.events.drain()
    }
    #[cfg(test)]
    pub(crate) fn increment_attempt_count_for_test(
        &mut self,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::IncrementAttemptCount {
                input_id: Self::dsl_key(input_id),
            },
            "IncrementAttemptCount(test)",
        )
    }

    #[cfg(test)]
    pub(crate) fn clear_admitted_runtime_semantics_for_test(&mut self, input_id: &InputId) {
        self.runtime_semantics.remove(input_id);
        if let Some(state) = self.ledger.get_mut(input_id) {
            state.runtime_semantics = None;
        }
    }

    pub fn has_queued_input(&self, input_id: &InputId) -> bool {
        let key = Self::dsl_key(input_id);
        self.with_dsl_state(|state| state.input_lane.contains_key(&key))
    }
    pub fn has_queued_input_outside(&self, excluded: &[InputId]) -> bool {
        let excluded_keys: std::collections::HashSet<String> =
            excluded.iter().map(Self::dsl_key).collect();
        self.with_dsl_state(|state| {
            state
                .input_lane
                .keys()
                .any(|queued_key| !excluded_keys.contains(queued_key))
        })
    }

    /// Whether machine-owned lane truth still holds any queued input.
    ///
    /// `input_lane` is the singular ordered-membership authority, so an empty
    /// lane is the only state in which no queued work can be selected. This is
    /// the total question the runtime loop must answer before it parks:
    /// parking with a non-empty lane is the "queued work exists, nobody is
    /// coming back for it" state that silently disarms a live member.
    pub(crate) fn has_queued_input_in_any_lane(&self) -> bool {
        self.with_dsl_state(|state| !state.input_lane.is_empty())
    }

    pub(crate) fn defer_queued_inputs_behind_backlog(
        &mut self,
        input_ids: &[InputId],
        cancelled_run_id: Option<&RunId>,
    ) -> Result<(), RuntimeDriverError> {
        for input_id in input_ids {
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::DeferInputBehindBacklog {
                    input_id: Self::dsl_key(input_id),
                    cancelled_run_id: cancelled_run_id.map(mm_dsl::RunId::from_domain),
                },
                "DeferInputBehindBacklog",
            )?;
        }
        Ok(())
    }

    fn existing_superseded_input(
        &self,
        input: &Input,
    ) -> Option<(InputId, crate::coalescing::CoalescingResult)> {
        let candidates: Vec<InputId> = self
            .dsl_queue_lane()
            .into_iter()
            .chain(self.dsl_steer_lane())
            .collect();
        candidates.into_iter().find_map(|queued_id| {
            let existing = self.ledger.get(&queued_id)?.persisted_input.as_ref()?;
            if crate::peer_brief::left_in_place(input, existing) {
                return None;
            }
            let result = crate::coalescing::check_supersession(input, existing, &self.runtime_id);
            match result {
                crate::coalescing::CoalescingResult::Supersedes { .. } => Some((queued_id, result)),
                crate::coalescing::CoalescingResult::Standalone => None,
            }
        })
    }
    pub fn ledger(&self) -> &InputLedger {
        &self.ledger
    }
    pub fn runtime_id(&self) -> &LogicalRuntimeId {
        &self.runtime_id
    }
    pub(crate) fn ledger_mut(&mut self) -> &mut InputLedger {
        &mut self.ledger
    }
    /// Build a `StoredInputState` bundle for a specific input, pairing the
    /// ledger-side shell with the DSL-owned seed (phase / run association /
    /// boundary sequence / recovery lane). Used by persistence callsites and
    /// test helpers.
    pub fn stored_input_state(&self, input_id: &InputId) -> Option<StoredInputState> {
        let mut state = self.ledger.get(input_id)?.clone();
        if state.runtime_semantics.is_none() {
            state.runtime_semantics = self.admitted_runtime_semantics(input_id);
        }
        let phase = self.input_phase(input_id)?;
        let seed = InputStateSeed {
            phase,
            last_run_id: self.input_last_run_id(input_id),
            last_boundary_sequence: self.input_last_boundary_sequence(input_id),
            admission_sequence: self.input_admission_sequence(input_id),
            terminal_outcome: self.input_terminal_outcome(input_id),
            attempt_count: self.input_attempt_count(input_id),
            recovery_lane: self.input_recovery_lane(input_id),
        };
        Some(StoredInputState { state, seed })
    }

    /// Resolve the machine-owned idempotency-key binding to its input id.
    ///
    /// Authoritative map, mechanical mirror: the generated machine's
    /// `admission_idempotency_inputs` is the sole owner of idempotency
    /// bindings (registered on accepted admission, re-entered on recovery).
    /// This read decides nothing and never registers a binding — the
    /// accept-path `ResolveAdmissionIdempotency` input remains the only
    /// dedup authority. Hosts use it to reconcile interrupted work after a
    /// restart ("did the input I submitted under this key reach a terminal
    /// state, and which?").
    pub fn input_id_for_idempotency_key(&self, idempotency_key: &str) -> Option<InputId> {
        let raw = self.with_dsl_state(|state| {
            state
                .admission_idempotency_inputs
                .get(idempotency_key)
                .cloned()
        })?;
        raw.parse::<uuid::Uuid>().ok().map(InputId::from_uuid)
    }

    /// Snapshot of every ledger entry paired with its DSL seed.
    pub fn stored_input_states_snapshot(
        &self,
    ) -> Result<Vec<StoredInputState>, RuntimeDriverError> {
        self.ledger
            .iter()
            .map(|(input_id, state)| {
                let mut state = state.clone();
                if state.runtime_semantics.is_none() {
                    state.runtime_semantics = self.admitted_runtime_semantics(input_id);
                }
                let phase = self.input_phase(input_id).ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "generated input lifecycle phase missing for persisted input {input_id}"
                    ))
                })?;
                let seed = InputStateSeed {
                    phase,
                    last_run_id: self.input_last_run_id(input_id),
                    last_boundary_sequence: self.input_last_boundary_sequence(input_id),
                    admission_sequence: self.input_admission_sequence(input_id),
                    terminal_outcome: self.input_terminal_outcome(input_id),
                    attempt_count: self.input_attempt_count(input_id),
                    recovery_lane: self.input_recovery_lane(input_id),
                };
                Ok(StoredInputState { state, seed })
            })
            .collect()
    }

    pub(crate) fn pending_terminal_owner_ids(&self) -> Vec<InputId> {
        self.ledger.pending_terminal_owner_ids()
    }

    /// Snapshot of every ledger entry paired with generated persistence
    /// authority for the DSL-owned seed facts.
    pub fn authorized_stored_input_states_snapshot(
        &self,
    ) -> Result<Vec<InputStatePersistenceRecord>, RuntimeDriverError> {
        self.stored_input_states_snapshot()?
            .into_iter()
            .map(|bundle| {
                InputStatePersistenceRecord::from_machine_snapshot(bundle)
                    .map_err(RuntimeDriverError::Internal)
            })
            .collect()
    }

    /// Materialize generated persistence authority for exactly the inputs a
    /// prepared transition changed.
    ///
    /// Ordinary commits must not turn a bounded transition into an
    /// accumulated-history snapshot. The caller supplies the machine-owned
    /// change set; duplicate or missing ids are rejected instead of silently
    /// weakening that set.
    pub fn authorized_stored_input_states_for_ids(
        &self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputStatePersistenceRecord>, RuntimeDriverError> {
        let mut seen = std::collections::HashSet::with_capacity(input_ids.len());
        let mut records = Vec::with_capacity(input_ids.len());
        for input_id in input_ids {
            if !seen.insert(input_id.clone()) {
                return Err(RuntimeDriverError::Internal(format!(
                    "input-state persistence change set contains duplicate input {input_id}"
                )));
            }
            let record = self
                .authorized_stored_input_state(input_id)?
                .ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "input-state persistence change set references missing input {input_id}"
                    ))
                })?;
            records.push(record);
        }
        Ok(records)
    }

    /// Release one exact terminal input from live machine and shell state after
    /// its complete terminal row has committed durably.
    ///
    /// The generated transition compares every persisted seed carrier before
    /// erasing it. Shell mirrors are removed only after that transition
    /// succeeds, so a mismatched witness fails closed without creating split
    /// authority.
    fn archive_terminal_input_after_durable_commit(
        &mut self,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        let bundle = self.stored_input_state(input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "terminal input archive references missing live input {input_id}"
            ))
        })?;
        let phase = Self::terminal_lifecycle_to_input_phase(bundle.seed.phase)?;
        let (terminal_kind, superseded_by, aggregate_id, abandon_reason, abandon_attempt_count) =
            match bundle.seed.terminal_outcome.as_ref() {
                Some(InputTerminalOutcome::Consumed) => {
                    (mm_dsl::InputTerminalKind::Consumed, None, None, None, None)
                }
                Some(InputTerminalOutcome::Superseded { superseded_by }) => (
                    mm_dsl::InputTerminalKind::Superseded,
                    Some(superseded_by.to_string()),
                    None,
                    None,
                    None,
                ),
                Some(InputTerminalOutcome::Coalesced { aggregate_id }) => (
                    mm_dsl::InputTerminalKind::Coalesced,
                    None,
                    Some(aggregate_id.to_string()),
                    None,
                    None,
                ),
                Some(InputTerminalOutcome::Abandoned { reason }) => (
                    mm_dsl::InputTerminalKind::Abandoned,
                    None,
                    None,
                    Some(mm_dsl::InputAbandonReason::from(reason)),
                    Some(u64::from(bundle.seed.attempt_count)),
                ),
                None => {
                    return Err(RuntimeDriverError::Internal(format!(
                        "terminal input archive references input {input_id} without a terminal outcome"
                    )));
                }
            };
        let archive = mm_dsl::MeerkatMachineInput::ArchiveTerminalInput {
            input_id: Self::dsl_key(input_id),
            phase,
            terminal_kind,
            superseded_by,
            aggregate_id,
            abandon_reason,
            abandon_attempt_count,
            attempt_count: u64::from(bundle.seed.attempt_count),
            run_id: bundle
                .seed
                .last_run_id
                .as_ref()
                .map(mm_dsl::RunId::from_domain),
            boundary_sequence: bundle.seed.last_boundary_sequence,
            admission_sequence: bundle.seed.admission_sequence,
            idempotency_key: bundle
                .state
                .idempotency_key
                .as_ref()
                .map(|key| key.0.clone()),
        };
        let transition = {
            let mut authority = self.dsl.lock();
            match crate::session_quiescence::doors::counted_apply(
                &mut authority,
                &self.dsl.quiescence,
                archive,
            ) {
                Ok(transition) => transition,
                Err(mm_dsl::MeerkatMachineTransitionError::GuardRejected { .. })
                    if {
                        let state = authority.state();
                        let run = bundle
                            .seed
                            .last_run_id
                            .as_ref()
                            .map(mm_dsl::RunId::from_domain);
                        state
                            .input_authority_bindings
                            .contains_key(&Self::dsl_key(input_id))
                            && run.is_some()
                            && state.lifecycle_phase == mm_dsl::MeerkatPhase::Running
                            && state.current_run_id == run
                            && state.turn_terminal_run_id != run
                    } =>
                {
                    // Only post-commit cleanup interprets this generated
                    // refusal as deferral. Direct generated callers retain
                    // GuardRejected. The existing run terminal commit calls
                    // cleanup again for its exact contributing input rows.
                    return Ok(());
                }
                Err(error) => {
                    return Err(RuntimeDriverError::Internal(format!(
                        "DSL rejected ArchiveTerminalInput(durable): {error:?}"
                    )));
                }
            }
        };
        self.absorb_dsl_effects(transition.effects());

        let removed = self.ledger.remove(input_id);
        if removed.is_none() {
            return Err(RuntimeDriverError::Internal(format!(
                "terminal input archive lost shell ledger row for {input_id}"
            )));
        }
        self.handling_mode.remove(input_id);
        self.runtime_semantics.remove(input_id);
        self.primitive_projection.remove(input_id);
        self.is_prompt_set.remove(input_id);
        self.content_shape.remove(input_id);
        self.request_id.remove(input_id);
        self.reservation_key.remove(input_id);
        self.policy_snapshot.remove(input_id);
        self.admission_order.remove(input_id);
        Ok(())
    }

    fn archive_terminal_inputs_after_durable_commit(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        let mut seen = std::collections::HashSet::with_capacity(input_ids.len());
        for input_id in input_ids {
            if !seen.insert(input_id.clone()) {
                return Err(RuntimeDriverError::Internal(format!(
                    "terminal input archive batch contains duplicate input {input_id}"
                )));
            }
            self.archive_terminal_input_after_durable_commit(input_id)?;
        }
        Ok(())
    }

    /// Archive only terminal rows whose durable completion/publication sagas
    /// are already closed. A terminal lifecycle row with a pending completion
    /// or unpublished interaction outbox remains active authority even though
    /// its terminal phase itself is durable. The persistent driver archives
    /// through [`Self::archive_terminal_inputs_with_committed_audit`] instead,
    /// once the rows' staged audit records are durable.
    #[cfg(test)]
    pub(crate) fn archive_archivable_terminal_inputs_after_durable_commit(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        let archivable = self.archivable_terminal_input_ids_in(input_ids)?;
        self.archive_terminal_inputs_after_durable_commit(&archivable)
    }

    /// Archive the terminal rows of `committed`, which the caller classified
    /// as archivable, once their stored rows hold every authorization audit
    /// record. `committed` names each row with the records its stored row
    /// holds (frozen). In one synchronous
    /// step, every row's live audit buffer is held under its lock, its
    /// records are compared with the committed ones, the generated archive
    /// runs, and the buffer of each row it removed is closed: no record can be
    /// appended between that last check and the archive, and none after it.
    /// When a row's live records ran ahead of the committed ones nothing is
    /// archived, and the caller commits them first. A row the generated
    /// archive defers keeps its buffer open.
    pub(crate) fn archive_terminal_inputs_with_committed_audit(
        &mut self,
        committed: &[(InputId, crate::input_audit::InputAuthorizationAudit)],
    ) -> Result<CommittedAuditArchive, RuntimeDriverError> {
        let audit_corruption = |error: meerkat_core::authorization::OperationObservationError| {
            RuntimeDriverError::RecoveryCorruption {
                reason: error.to_string(),
            }
        };
        let live = committed
            .iter()
            .map(|(input_id, _)| {
                self.ledger
                    .get(input_id)
                    .map(|state| state.authorization_audit.clone())
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "terminal input archive references missing live input {input_id}"
                        ))
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut held = live
            .iter()
            .map(crate::input_audit::InputAuthorizationAudit::hold_for_archive)
            .collect::<Result<Vec<_>, _>>()
            .map_err(audit_corruption)?;
        for (held, (_, committed)) in held.iter().zip(committed) {
            if !held.holds_only(committed).map_err(audit_corruption)? {
                return Ok(CommittedAuditArchive::AuditAhead);
            }
        }
        let input_ids = committed
            .iter()
            .map(|(input_id, _)| input_id.clone())
            .collect::<Vec<_>>();
        let archived = self.archive_terminal_inputs_after_durable_commit(&input_ids);
        // Close exactly the rows the generated archive removed, failure or
        // not: a deferred row, or one after a failing row, stays live.
        for (held, input_id) in held.iter_mut().zip(&input_ids) {
            if self.ledger.get(input_id).is_none() {
                held.close();
            }
        }
        archived.map(|()| CommittedAuditArchive::Archived)
    }

    pub(crate) fn archivable_terminal_input_ids_in(
        &self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let mut seen = std::collections::HashSet::with_capacity(input_ids.len());
        let mut terminal = Vec::new();
        for input_id in input_ids {
            if !seen.insert(input_id.clone()) {
                return Err(RuntimeDriverError::Internal(format!(
                    "terminal input selection contains duplicate input {input_id}"
                )));
            }
            let stored = self.stored_input_state(input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "terminal input selection references missing input {input_id}"
                ))
            })?;
            if crate::store::input_state_payload_is_retirable(&stored) {
                terminal.push(input_id.clone());
            }
        }
        Ok(terminal)
    }

    /// Retire ingress payloads whose exact generated terminal state has no
    /// remaining durable completion/publication obligation.
    ///
    /// Persistent callers invoke this only after taking their rollback
    /// checkpoint and immediately before materializing the store transaction.
    /// This keeps shell bytes and committed bytes convergent and lets a failed
    /// commit restore (compatibility drivers) or fail-stop for cold reload
    /// (shared production drivers).
    pub(crate) fn retire_durably_quiescent_terminal_payloads_in(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        let mut seen = std::collections::HashSet::with_capacity(input_ids.len());
        for input_id in input_ids {
            if !seen.insert(input_id.clone()) {
                return Err(RuntimeDriverError::Internal(format!(
                    "terminal payload retirement contains duplicate input {input_id}"
                )));
            }
            let stored = self.stored_input_state(input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "terminal payload retirement references missing input {input_id}"
                ))
            })?;
            if crate::store::input_state_payload_is_retirable(&stored) {
                let state = self.ledger.get_mut(input_id).ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "terminal payload retirement lost shell input {input_id}"
                    ))
                })?;
                state.persisted_input = None;
                state.admitted_turn_context = None;
            }
        }
        Ok(())
    }

    /// The request-only contexts the admissions of `input_ids` handed the
    /// runtime beside them, each distinct value once, in the order given
    /// (a batch's is admission order). A row without one, or one this
    /// driver no longer holds, adds nothing.
    pub(crate) fn batch_admitted_turn_contexts(
        &self,
        input_ids: &[InputId],
    ) -> Vec<meerkat_core::lifecycle::run_primitive::TurnRequestContext> {
        let mut contexts = Vec::new();
        for input_id in input_ids {
            if let Some(context) = self
                .ledger
                .get(input_id)
                .and_then(|row| row.admitted_turn_context.as_ref())
                && !contexts.contains(context)
            {
                contexts.push(context.clone());
            }
        }
        contexts
    }

    /// Store-write record for one input's generated seed snapshot.
    pub fn authorized_stored_input_state(
        &self,
        input_id: &InputId,
    ) -> Result<Option<InputStatePersistenceRecord>, RuntimeDriverError> {
        self.stored_input_state(input_id)
            .map(InputStatePersistenceRecord::from_machine_snapshot)
            .transpose()
            .map_err(RuntimeDriverError::Internal)
    }

    /// Replay a recovered store bundle through generated recovery authority and
    /// return the machine-owned persistence snapshot. This is for migration and
    /// recovery tests that must seed a store before a persistent driver exists;
    /// direct store writes still cannot mint records from raw seed facts.
    pub fn recover_input_state_persistence_record(
        &mut self,
        mut bundle: StoredInputState,
    ) -> Result<InputStatePersistenceRecord, RuntimeDriverError> {
        let delta = crate::meerkat_machine::driver::machine_apply_recovered_input_normalization(
            &mut bundle,
            None,
            false,
        )?;
        let input_id = bundle.state.input_id.clone();
        if self.ledger.get(&input_id).is_some() {
            return Err(RuntimeDriverError::Internal(format!(
                "input-state persistence recovery record requested for duplicate input {input_id}"
            )));
        }

        let terminal = crate::meerkat_machine::input_seed_behavioral_terminality_via_authority(
            &input_id,
            &bundle.seed,
        )
        .map_err(RuntimeDriverError::Internal)?;

        if terminal {
            self.recover_terminal_input_lifecycle(
                &input_id,
                &bundle.seed,
                bundle.state.idempotency_key.as_ref(),
            )?;
        } else {
            let Some(entry) = crate::meerkat_machine::driver::machine_build_recovered_ingress_entry(
                &bundle.state,
                &bundle.seed,
            ) else {
                return Err(RuntimeDriverError::Internal(format!(
                    "input-state persistence recovery record for '{input_id}' missing recovered admission witness"
                )));
            };
            self.admit_recovered_to_ingress(
                input_id.clone(),
                entry.runtime_semantics,
                &bundle.state,
                &bundle.seed,
                None,
                None,
                delta.admission_sequence_recovery,
            )?;
        }

        if !terminal
            && let Some(crate::retained_work::RetainedClientReacquisition::Pinned(client)) =
                self.reacquire_kept_input_client(&bundle.state)
        {
            bundle.state.controller_client = Some(client);
        }
        bundle.state.authorization_audit = bundle
            .state
            .authorization_audit
            .restore_observations_for_owner()
            .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                reason: error.to_string(),
            })?;
        self.ledger.recover(bundle.state);
        self.validate_queue_payloads("after stored input recovery")?;
        self.authorized_stored_input_state(&input_id)?
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated input-state persistence recovery emitted no record for {input_id}"
                ))
            })
    }
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub(crate) fn peek_next_queued_input_for_test(&self) -> Option<(InputId, Input)> {
        let input_id = self
            .dsl_steer_lane()
            .into_iter()
            .next()
            .or_else(|| self.dsl_queue_lane().into_iter().next())?;
        let input = self.ledger.get(&input_id)?.persisted_input.clone()?;
        Some((input_id, input))
    }

    /// Contract helper for recovery tests. Production runtime execution must
    /// hydrate payloads through generated batch authority.
    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    #[doc(hidden)]
    pub fn contract_peek_next_for_recovery_tests(&self) -> Option<(InputId, Input)> {
        self.peek_next_queued_input_for_test()
    }

    pub(crate) fn hydrate_authorized_batch(
        &self,
        batch: &crate::meerkat_machine::driver::AuthorizedRuntimeLoopBatch,
    ) -> Result<Vec<(InputId, Input)>, RuntimeDriverError> {
        let (source_name, lane_ids) = match batch.source() {
            crate::meerkat_machine::driver::RuntimeLoopBatchSource::Queue => {
                ("queue", self.dsl_queue_lane())
            }
            crate::meerkat_machine::driver::RuntimeLoopBatchSource::Steer => {
                ("steer", self.dsl_steer_lane())
            }
        };
        self.hydrate_lane_prefix(source_name, &lane_ids, batch.input_ids())
    }

    /// Whether `input_id` is still bound to `run_id` in a phase a resumed run
    /// continues from: staged for the run, or applied by one of its committed
    /// rounds.
    pub(crate) fn input_bound_to_open_run(&self, input_id: &InputId, run_id: &RunId) -> bool {
        matches!(
            self.input_phase(input_id),
            Some(
                InputLifecycleState::Staged
                    | InputLifecycleState::Applied
                    | InputLifecycleState::AppliedPendingConsumption
            )
        ) && self.input_last_run_id(input_id).as_ref() == Some(run_id)
    }

    /// The inputs still bound to the open `run_id`, in admission order: the
    /// batch a resumed run continues with.
    pub(crate) fn resumed_run_bound_input_ids(&self, run_id: &RunId) -> Vec<InputId> {
        self.admission_order()
            .into_iter()
            .filter(|input_id| self.input_bound_to_open_run(input_id, run_id))
            .collect()
    }

    /// Whether any of `input_ids` carries a graceful stop's requeue mark.
    pub(crate) fn any_stop_requeue_mark(&self, input_ids: &[InputId]) -> bool {
        input_ids.iter().any(|input_id| {
            self.ledger
                .get(input_id)
                .is_some_and(|state| state.stop_requeue.is_some())
        })
    }

    /// Clear the requeue marks a graceful stop left on `input_ids`, the
    /// inputs of a run as it starts (a batch as it is staged for its run, or
    /// a resumed run's bound inputs): the run runs now, so a later crash of
    /// it is never read as an expired stop. Returns the inputs whose mark was
    /// cleared.
    pub(crate) fn clear_stop_requeue_marks(&mut self, input_ids: &[InputId]) -> Vec<InputId> {
        let now = Utc::now();
        let mut cleared = Vec::new();
        for input_id in input_ids {
            if let Some(state) = self.ledger.get_mut(input_id)
                && state.stop_requeue.take().is_some()
            {
                state.updated_at = now;
                cleared.push(input_id.clone());
            }
        }
        cleared
    }

    /// Whether a graceful stop that kept the open `run_id` has outlived its
    /// max age at `now`: any input still bound to the run carries the stop's
    /// mark and is over it (`crate::input_state::input_stop_requeue_expired`).
    pub(crate) fn resumable_run_stop_requeue_expired(
        &self,
        run_id: &RunId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> bool {
        self.resumed_run_bound_input_ids(run_id)
            .iter()
            .any(|input_id| {
                self.ledger
                    .get(input_id)
                    .is_some_and(|state| crate::input_state::input_stop_requeue_expired(state, now))
            })
    }

    /// Hydrate the payloads of a resumed run's bound inputs from the ledger.
    ///
    /// Every input must still be bound to the run: a resumed batch is the
    /// run's own inputs, never queued work, so it is not read from a lane.
    pub(crate) fn hydrate_resumed_run_inputs(
        &self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> Result<Vec<(InputId, Input)>, RuntimeDriverError> {
        input_ids
            .iter()
            .map(|input_id| {
                if !self.input_bound_to_open_run(input_id, run_id) {
                    return Err(RuntimeDriverError::Internal(format!(
                        "resumed run {run_id} names input {input_id}, which is {:?} and not bound to it",
                        self.input_phase(input_id)
                    )));
                }
                let input = self
                    .ledger
                    .get(input_id)
                    .and_then(|state| state.persisted_input.clone())
                    .ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "resumed run {run_id} input {input_id} has no persisted payload"
                        ))
                    })?;
                Ok((input_id.clone(), input))
            })
            .collect()
    }

    /// Machine-owned realization for a validated staged contributor batch.
    fn machine_realize_stage_batch(
        &mut self,
        input_ids: &[InputId],
        run_id: &RunId,
    ) -> Result<(), RuntimeDriverError> {
        for input_id in input_ids {
            let key = Self::dsl_key(input_id);
            // Snapshot the pre-transition phase off the DSL for history
            // bookkeeping before the StageForRun apply flips it to Staged.
            let from_phase = self.input_phase_required(input_id, "before staging")?;
            // `StageForRun` is the sole writer of `input_lane` on stage.
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::StageForRun {
                    input_id: key,
                    run_id: mm_dsl::RunId(run_id.to_string()),
                },
                "StageForRun",
            )?;

            let now = Utc::now();
            if let Some(state) = self.ledger.get_mut(input_id) {
                state.history.push(InputStateHistoryEntry {
                    timestamp: now,
                    from: from_phase,
                    to: InputLifecycleState::Staged,
                    reason: Some(format!("StageForRun({run_id})")),
                });
                state.updated_at = now;
            }
            self.emit_event(RuntimeEvent::InputLifecycle(InputLifecycleEvent::Staged {
                input_id: input_id.clone(),
                run_id: run_id.clone(),
            }));
        }
        // The batch runs now, as a resumed run does once it starts: a mark a
        // graceful stop left on one of its inputs goes with the staging, so a
        // later crash of this run is never read as an expired stop. A
        // persistent driver's staged-binding persist writes the cleared rows.
        self.clear_stop_requeue_marks(input_ids);
        Ok(())
    }

    pub(crate) fn machine_realize_authorized_stage_batch(
        &mut self,
        authority: crate::meerkat_machine::driver::AuthorizedStageForRun,
    ) -> Result<(), RuntimeDriverError> {
        let (input_ids, run_id, _source) = authority.into_parts();
        self.machine_realize_stage_batch(&input_ids, &run_id)
    }

    pub fn apply_input(
        &mut self,
        input_id: &InputId,
        run_id: &RunId,
    ) -> Result<(), RuntimeDriverError> {
        let key = Self::dsl_key(input_id);
        // Snapshot the phase the input is coming from (typically Staged) off
        // the DSL before MarkApplied flips it to Applied.
        let from_phase = self.input_phase_required(input_id, "before applying")?;
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::MarkApplied {
                input_id: key.clone(),
            },
            "MarkApplied",
        )?;
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::MarkAppliedPendingConsumption { input_id: key },
            "MarkAppliedPendingConsumption",
        )?;

        let now = Utc::now();
        if let Some(state) = self.ledger.get_mut(input_id) {
            state.history.push(InputStateHistoryEntry {
                timestamp: now,
                from: from_phase,
                to: InputLifecycleState::Applied,
                reason: Some(format!("MarkApplied({run_id})")),
            });
            state.history.push(InputStateHistoryEntry {
                timestamp: now,
                from: InputLifecycleState::Applied,
                to: InputLifecycleState::AppliedPendingConsumption,
                reason: Some("MarkAppliedPendingConsumption(boundary_sequence=0)".into()),
            });
            state.updated_at = now;
        }
        self.stamp_operator_notice_told(input_id, now);

        self.emit_event(RuntimeEvent::InputLifecycle(InputLifecycleEvent::Applied {
            input_id: input_id.clone(),
            run_id: run_id.clone(),
        }));
        Ok(())
    }

    /// Stamp the clock reading of an urgent operator notice the machine
    /// just made `Told`: a run applied it (`MarkApplied`) or its member
    /// acknowledged it inside its turn (`AcknowledgeInput`). The first
    /// reading stays: told means a turn showed the notice at least once.
    fn stamp_operator_notice_told(&mut self, input_id: &InputId, now: chrono::DateTime<Utc>) {
        let key = Self::dsl_key(input_id);
        let told = self.with_dsl_state(|state| {
            state.input_operator_notice.get(&key).copied()
                == Some(mm_dsl::OperatorNoticePhase::Told)
        });
        if !told {
            return;
        }
        if let Some(state) = self.ledger.get_mut(input_id) {
            let notice = state.operator_notice.get_or_insert_with(Default::default);
            if notice.told_at.is_none() {
                notice.told_at = Some(now);
            }
        }
    }

    /// Re-enter the notice standing and the acknowledgement a recovered row
    /// carries, after `RecoverInputLifecycle` restored the input.
    fn recover_notice_and_acknowledgement(
        &mut self,
        input_id: &InputId,
        recovered_state: &InputState,
        recovered_seed: &InputStateSeed,
    ) -> Result<(), RuntimeDriverError> {
        let key = Self::dsl_key(input_id);
        if let Some(notice) = recovered_state.operator_notice {
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::RecoverOperatorNotice {
                    input_id: key.clone(),
                    phase: if notice.told_at.is_some() {
                        mm_dsl::OperatorNoticePhase::Told
                    } else {
                        mm_dsl::OperatorNoticePhase::Pending
                    },
                    admission_sequence: recovered_seed.admission_sequence,
                },
                "RecoverOperatorNotice",
            )?;
        }
        if recovered_state.acknowledged_at.is_some() {
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::RecoverInputAcknowledgement { input_id: key },
                "RecoverInputAcknowledgement",
            )?;
        }
        Ok(())
    }

    /// Apply the machine's `AcknowledgeInput` for `input_id` and realize its
    /// answer: for the acknowledging arm the row's clock reading; nothing
    /// for the other arms. `None` when the machine does not hold the input
    /// (never admitted here, or archived after its durable terminal): the
    /// caller reads the durable row.
    pub(crate) fn acknowledge_input(
        &mut self,
        input_id: &InputId,
        now: chrono::DateTime<Utc>,
    ) -> Result<Option<crate::input_acknowledgement::InputAcknowledgement>, RuntimeDriverError>
    {
        use crate::input_acknowledgement::InputAcknowledgement;
        let key = Self::dsl_key(input_id);
        // A row that carries the time is the durable witness of the fact:
        // re-enter it when this machine holds the input without it (a
        // terminal row a recovery kept live), so the machine answers the
        // first acknowledgement.
        let stored_time = self
            .ledger
            .get(input_id)
            .and_then(|state| state.acknowledged_at);
        if stored_time.is_some()
            && self.with_dsl_state(|state| {
                state.input_phases.contains_key(&key) && !state.input_acknowledged.contains(&key)
            })
        {
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::RecoverInputAcknowledgement {
                    input_id: key.clone(),
                },
                "RecoverInputAcknowledgement(stored row)",
            )?;
        }
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::AcknowledgeInput {
                input_id: key.clone(),
            },
            "AcknowledgeInput",
        )?;
        let disposition = effects
            .iter()
            .find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::InputAcknowledgeResolved {
                    input_id,
                    disposition,
                } if *input_id == key => Some(*disposition),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "AcknowledgeInput committed without InputAcknowledgeResolved for input {input_id}"
                ))
            })?;
        Ok(match disposition {
            mm_dsl::InputAcknowledgeDisposition::Acknowledged => {
                let state = self.ledger.get_mut(input_id).ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "acknowledged input {input_id} has no row in the live ledger"
                    ))
                })?;
                state.acknowledged_at = Some(now);
                state.updated_at = now;
                // An acknowledgement made inside the input's turn can come
                // before the run's boundary is applied: the member answers
                // what its turn showed it, and the machine made a notice
                // `Told` in the same transition. The row takes the reading.
                self.stamp_operator_notice_told(input_id, now);
                Some(InputAcknowledgement::Acknowledged {
                    input_id: input_id.clone(),
                    acknowledged_at: now,
                })
            }
            mm_dsl::InputAcknowledgeDisposition::AlreadyAcknowledged => {
                let acknowledged_at = stored_time.ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "acknowledged input {input_id} holds no acknowledgement time in the live ledger"
                    ))
                })?;
                Some(InputAcknowledgement::AlreadyAcknowledged {
                    input_id: input_id.clone(),
                    acknowledged_at,
                })
            }
            mm_dsl::InputAcknowledgeDisposition::NotTold => Some(InputAcknowledgement::NotTold {
                input_id: input_id.clone(),
            }),
            mm_dsl::InputAcknowledgeDisposition::Closed => Some(InputAcknowledgement::Closed {
                input_id: input_id.clone(),
            }),
            mm_dsl::InputAcknowledgeDisposition::Untracked => None,
        })
    }

    /// Realize an input that the generated turn machine already handled to a
    /// hard-failure terminal before any successful runtime boundary existed.
    ///
    /// `RecordBoundarySeq` reads the canonical per-run counter from generated
    /// authority (zero for a pre-boundary terminal).  Persisting that value is
    /// required provenance for directed-turn observers; callers must never
    /// synthesize or hard-code the sequence in shell state.
    pub(crate) fn machine_realize_terminal_failure_applied(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        for input_id in input_ids {
            // A resumed run's contributor can already be applied by one of
            // the run's committed rounds: an `Applied` one only becomes
            // pending consumption at this terminal, and one already pending
            // consumption has nothing left to apply.
            match self.input_phase(input_id) {
                Some(InputLifecycleState::AppliedPendingConsumption)
                    if self.input_bound_to_open_run(input_id, run_id) =>
                {
                    continue;
                }
                Some(InputLifecycleState::Applied)
                    if self.input_bound_to_open_run(input_id, run_id) =>
                {
                    self.mark_applied_contributor_pending_consumption(input_id, run_id)?;
                }
                _ => self.apply_input(input_id, run_id)?,
            }
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::RecordBoundarySeq {
                    input_id: Self::dsl_key(input_id),
                    run_id: mm_dsl::RunId::from_domain(run_id),
                    boundary: None,
                },
                "RecordBoundarySeq(MachineTerminalFailure)",
            )?;
        }
        Ok(())
    }

    pub(crate) fn consume_inputs(
        &mut self,
        input_ids: &[InputId],
        run_id: &RunId,
    ) -> Result<(), RuntimeDriverError> {
        for input_id in input_ids {
            let phase = self.input_phase(input_id);
            if phase != Some(InputLifecycleState::AppliedPendingConsumption) {
                continue;
            }
            let from_phase = phase.ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated input lifecycle phase missing before consuming input {input_id}"
                ))
            })?;

            let key = Self::dsl_key(input_id);
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::ConsumeInput { input_id: key },
                "ConsumeInput",
            )?;

            self.sync_terminal_projection_from_machine(
                input_id,
                from_phase,
                InputLifecycleState::Consumed,
                "Consume",
            )?;
            self.events
                .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Consumed {
                        input_id: input_id.clone(),
                        run_id: run_id.clone(),
                    },
                )));
        }
        Ok(())
    }

    /// Adopt the terminal of `stored`, a durable row this driver still holds
    /// as non-terminal: a writer outside this driver (a store-owned
    /// durable-tail recovery) ended the input in the store. The generated
    /// authority ends the input in memory exactly as the store holds it, and
    /// its payload follows the stored row; nothing is persisted, because the
    /// store already holds the terminal.
    /// - `Consumed`: consumed with the run whose tail the recovery committed.
    /// - `Abandoned`: abandoned with the reason the row holds.
    ///
    /// Returns whether the input was adopted: a row that is not terminal, or
    /// an input this driver does not hold as non-terminal, is left alone.
    ///
    /// # Errors
    /// A `Superseded` or `Coalesced` row for an input this driver holds as
    /// non-terminal: no writer outside this driver ends an input that way, so
    /// the driver cannot reconcile it, and its caller requires a reload.
    pub(crate) fn adopt_durable_terminal_input(
        &mut self,
        stored: &StoredInputState,
    ) -> Result<bool, RuntimeDriverError> {
        let input_id = &stored.state.input_id;
        let Some(from_phase) = self.input_phase(input_id) else {
            return Ok(false);
        };
        if matches!(
            from_phase,
            InputLifecycleState::Consumed
                | InputLifecycleState::Superseded
                | InputLifecycleState::Coalesced
                | InputLifecycleState::Abandoned
        ) {
            return Ok(false);
        }
        match stored.seed.phase {
            InputLifecycleState::Consumed => {
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::ConsumeInput {
                        input_id: Self::dsl_key(input_id),
                    },
                    "ConsumeInput(DurableRecovery)",
                )?;
                self.sync_terminal_projection_from_machine(
                    input_id,
                    from_phase,
                    InputLifecycleState::Consumed,
                    "ConsumeDurableRecovery",
                )?;
                if let Some(state) = self.ledger.get_mut(input_id) {
                    state.persisted_input = stored.state.persisted_input.clone();
                }
                self.adopt_durable_terminal_carriers(stored)?;
                if let Some(run_id) = stored.seed.last_run_id.clone() {
                    self.events
                        .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                            InputLifecycleEvent::Consumed {
                                input_id: input_id.clone(),
                                run_id,
                            },
                        )));
                }
                Ok(true)
            }
            InputLifecycleState::Abandoned => {
                let Some(crate::input_state::InputTerminalOutcome::Abandoned { reason }) =
                    stored.seed.terminal_outcome.clone()
                else {
                    return Err(RuntimeDriverError::Internal(format!(
                        "input {input_id} is abandoned in the store without its abandon reason"
                    )));
                };
                let attempt_count = u64::from(self.input_attempt_count(input_id));
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::AbandonInput {
                        input_id: Self::dsl_key(input_id),
                        reason: mm_dsl::InputAbandonReason::from(&reason),
                        attempt_count,
                    },
                    "AbandonInput(DurableRecovery)",
                )?;
                self.sync_terminal_projection_from_machine(
                    input_id,
                    from_phase,
                    InputLifecycleState::Abandoned,
                    "AbandonDurableRecovery",
                )?;
                if let Some(state) = self.ledger.get_mut(input_id) {
                    state.persisted_input = stored.state.persisted_input.clone();
                }
                self.adopt_durable_terminal_carriers(stored)?;
                self.events
                    .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                        InputLifecycleEvent::Abandoned {
                            input_id: input_id.clone(),
                            reason,
                        },
                    )));
                Ok(true)
            }
            InputLifecycleState::Superseded | InputLifecycleState::Coalesced => {
                Err(RuntimeDriverError::Internal(format!(
                    "input {input_id} ended {:?} outside this driver, which no outside writer \
                     does; the driver cannot adopt it",
                    stored.seed.phase
                )))
            }
            _ => Ok(false),
        }
    }

    /// Carry the terminal work the outside writer staged with an adopted
    /// terminal (a recovered boundary stages its contributors' completion
    /// batch and directed outboxes in its own commit) into this driver, so a
    /// later write of the row keeps it and the pending-terminal index names
    /// it. The row then takes the stored row exactly: its lifecycle facts
    /// (the run that consumed it, its boundary, its attempts and admission
    /// order) through the machine's recovered-lifecycle authority, as a
    /// registration recovers a terminal row, and its state as stored. The
    /// batch belongs to the run that consumed the input, not to the run this
    /// driver last bound it to, and the drain that finalizes the batch reads
    /// that run and compares the row's exact bytes. A row that already holds
    /// terminal work keeps its own, and a stored row without terminal work
    /// changes nothing more.
    fn adopt_durable_terminal_carriers(
        &mut self,
        stored: &StoredInputState,
    ) -> Result<(), RuntimeDriverError> {
        let input_id = &stored.state.input_id;
        if stored.state.terminal_completion.is_none()
            && stored.state.interaction_terminal_outbox.is_none()
        {
            return Ok(());
        }
        let Some(state) = self.ledger.get(input_id) else {
            return Ok(());
        };
        if state.terminal_completion.is_some() || state.interaction_terminal_outbox.is_some() {
            return Ok(());
        }
        self.apply_recovered_lifecycle(input_id, &stored.seed, None, None)?;
        let mut adopted = stored.state.clone();
        adopted.authorization_audit = adopted
            .authorization_audit
            .restore_observations_for_owner()
            .map_err(|error| RuntimeDriverError::RecoveryCorruption {
                reason: error.to_string(),
            })?;
        self.ledger.recover(adopted);
        Ok(())
    }

    pub(crate) fn machine_normalize_live_boundary_unavailable(
        &mut self,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        if !self.runtime_semantics.contains_key(input_id) {
            return Err(RuntimeDriverError::Internal(format!(
                "unavailable live-boundary input {input_id} lost admitted runtime semantics"
            )));
        }
        if self.ledger.get(input_id).is_none() {
            return Err(RuntimeDriverError::Internal(format!(
                "unavailable live-boundary input {input_id} disappeared from the input ledger"
            )));
        }
        let input_key = Self::dsl_key(input_id);
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::LiveBoundaryUnavailable {
                input_id: input_key.clone(),
            },
            "LiveBoundaryUnavailable",
        )?;
        let mut normalized = effects.into_iter().filter_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::LiveBoundaryUnavailableNormalized {
                input_id,
                execution_handling_mode,
                live_interrupt_required,
                live_boundary_delivery,
            } => Some((
                input_id,
                execution_handling_mode,
                live_interrupt_required,
                live_boundary_delivery,
            )),
            _ => None,
        });
        let Some((
            effect_input_id,
            execution_handling_mode,
            live_interrupt_required,
            live_boundary_delivery,
        )) = normalized.next()
        else {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted no unavailable-boundary normalization for input \
                 {input_id}"
            )));
        };
        if normalized.next().is_some() {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted duplicate unavailable-boundary normalizations for \
                 input {input_id}"
            )));
        }
        if effect_input_id != input_key
            || execution_handling_mode != mm_dsl::InputLane::Queue
            || live_interrupt_required
            || live_boundary_delivery.is_some()
        {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted mismatched unavailable-boundary normalization for \
                 input {input_id}"
            )));
        }

        let Some(semantics) = self.runtime_semantics.get_mut(input_id) else {
            return Err(RuntimeDriverError::Internal(format!(
                "unavailable live-boundary input {input_id} lost admitted runtime semantics \
                 during generated normalization"
            )));
        };
        semantics.execution_handling_mode = Some(HandlingMode::Queue);
        semantics.live_interrupt_required = false;
        semantics.live_boundary_delivery = None;
        let normalized_semantics = *semantics;
        let Some(state) = self.ledger.get_mut(input_id) else {
            return Err(RuntimeDriverError::Internal(format!(
                "unavailable live-boundary input {input_id} disappeared from the input ledger \
                 during generated normalization"
            )));
        };
        state.runtime_semantics = Some(normalized_semantics);
        Ok(())
    }

    fn machine_resolve_live_boundary_context_receipt(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<RunBoundaryReceipt, RuntimeDriverError> {
        let input_key = Self::dsl_key(input_id);
        let expected_run_id = mm_dsl::RunId::from_domain(run_id);
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::ResolveLiveBoundaryContextReceipt {
                run_id: expected_run_id.clone(),
                input_id: input_key.clone(),
            },
            "ResolveLiveBoundaryContextReceipt",
        )?;

        let Some((effect_run_id, effect_input_id, boundary, boundary_sequence)) =
            effects.into_iter().find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::LiveBoundaryContextReceiptResolved {
                    run_id,
                    input_id,
                    boundary,
                    boundary_sequence,
                } => Some((run_id, input_id, boundary, boundary_sequence)),
                _ => None,
            })
        else {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted no live-boundary receipt for input {input_id}"
            )));
        };

        if effect_run_id != expected_run_id || effect_input_id != input_key {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted mismatched live-boundary receipt for input {input_id}"
            )));
        }

        Ok(RunBoundaryReceipt {
            run_id: run_id.clone(),
            boundary: boundary.into(),
            contributing_input_ids: vec![input_id.clone()],
            conversation_digest: None,
            message_count: 0,
            sequence: boundary_sequence,
            owner_contributions: Vec::new(),
        })
    }

    /// Stamp one owner request-only contribution (not a runtime input) onto
    /// the run's next checkpoint receipt (`ResolveLiveBoundaryOwnerContextReceipt`),
    /// in the same dense per-run sequence as input-owned receipts.
    pub(crate) fn machine_resolve_live_boundary_owner_context_receipt(
        &mut self,
        run_id: &RunId,
        contribution_id: &str,
    ) -> Result<RunBoundaryReceipt, RuntimeDriverError> {
        let expected_run_id = mm_dsl::RunId::from_domain(run_id);
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::ResolveLiveBoundaryOwnerContextReceipt {
                run_id: expected_run_id.clone(),
                contribution_id: contribution_id.to_owned(),
            },
            "ResolveLiveBoundaryOwnerContextReceipt",
        )?;
        let Some((effect_run_id, effect_contribution, boundary, boundary_sequence)) =
            effects.into_iter().find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::LiveBoundaryOwnerContextReceiptResolved {
                    run_id,
                    contribution_id,
                    boundary,
                    boundary_sequence,
                } => Some((run_id, contribution_id, boundary, boundary_sequence)),
                _ => None,
            })
        else {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted no owner boundary receipt for {contribution_id}"
            )));
        };
        if effect_run_id != expected_run_id || effect_contribution != contribution_id {
            return Err(RuntimeDriverError::Internal(format!(
                "generated machine emitted a mismatched owner boundary receipt for {contribution_id}"
            )));
        }
        Ok(RunBoundaryReceipt {
            run_id: run_id.clone(),
            boundary: boundary.into(),
            contributing_input_ids: Vec::new(),
            conversation_digest: None,
            message_count: 0,
            sequence: boundary_sequence,
            owner_contributions: vec![contribution_id.to_owned()],
        })
    }

    pub(crate) fn machine_realize_live_boundary_context_injected(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
        stage_authority: crate::meerkat_machine::driver::AuthorizedStageForRun,
    ) -> Result<RunBoundaryReceipt, RuntimeDriverError> {
        let [input_id] = input_ids else {
            return Err(RuntimeDriverError::Internal(format!(
                "generated live-boundary receipt authority requires exactly one input, got {}",
                input_ids.len()
            )));
        };
        let checkpoint = self.rollback_snapshot();
        let result = self
            .machine_resolve_live_boundary_context_receipt(run_id, input_id)
            .and_then(|receipt| {
                self.machine_realize_authorized_stage_batch(stage_authority)
                    .and_then(|()| self.machine_realize_boundary_applied(run_id, &receipt))
                    .and_then(|()| self.machine_realize_run_completed(run_id, input_ids))
                    .map(|()| receipt)
            });
        match result {
            Ok(receipt) => Ok(receipt),
            Err(err) => {
                self.restore_rollback_snapshot(checkpoint);
                Err(err)
            }
        }
    }

    /// Join one durable-class Steer input to the current run at its exact
    /// parked model boundary (`JoinLiveBoundaryDurableAppend`) and retain the
    /// core delivery witness for the run terminal. Atomic: a generated guard
    /// refusal leaves the driver exactly as it was.
    pub(crate) fn machine_join_live_boundary_durable_append(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
        witness: meerkat_core::CoreBoundaryDeliveryWitness,
    ) -> Result<(), RuntimeDriverError> {
        let checkpoint = self.rollback_snapshot();
        let result = self
            .input_phase_required(input_id, "before durable live-boundary join")
            .and_then(|from_phase| {
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::JoinLiveBoundaryDurableAppend {
                        run_id: mm_dsl::RunId::from_domain(run_id),
                        input_id: Self::dsl_key(input_id),
                    },
                    "JoinLiveBoundaryDurableAppend",
                )
                .map(|()| from_phase)
            });
        let from_phase = match result {
            Ok(from_phase) => from_phase,
            Err(error) => {
                self.restore_rollback_snapshot(checkpoint);
                return Err(error);
            }
        };
        self.live_boundary_join_witnesses
            .insert(input_id.clone(), witness);
        let now = Utc::now();
        if let Some(state) = self.ledger.get_mut(input_id) {
            state.history.push(InputStateHistoryEntry {
                timestamp: now,
                from: from_phase,
                to: InputLifecycleState::Staged,
                reason: Some(format!("JoinLiveBoundaryDurableAppend({run_id})")),
            });
            state.updated_at = now;
        }
        self.emit_event(RuntimeEvent::InputLifecycle(InputLifecycleEvent::Staged {
            input_id: input_id.clone(),
            run_id: run_id.clone(),
        }));
        Ok(())
    }

    /// Durable joins of `run_id` still awaiting terminal resolution, in
    /// admission (ledger) order.
    pub(crate) fn published_live_boundary_joins(&self, run_id: &RunId) -> Vec<InputId> {
        let dsl_run_id = mm_dsl::RunId::from_domain(run_id);
        self.with_dsl_state(|state| {
            self.ledger
                .iter()
                .filter(|(input_id, _)| {
                    let key = Self::dsl_key(input_id);
                    state.input_live_boundary_join_run.get(&key) == Some(&dsl_run_id)
                        && state.input_live_boundary_join_phase.get(&key)
                            == Some(&mm_dsl::LiveBoundaryJoinPhase::Published)
                })
                .map(|(input_id, _)| input_id.clone())
                .collect()
        })
    }

    /// Resolve every durable join of `run_id` from its core delivery witness
    /// (`ResolveLiveBoundaryDurableAppendJoin`) before the run's terminal
    /// realization. Applied appends that survive in the run's image become
    /// `Retained` contributors; unapplied or discarded ones return to their
    /// recovery lane at the head of the queue for exactly one follow-up turn.
    /// A missing or still-pending witness fails closed: after the run guard
    /// closed the run, every delivery is final. Atomic on failure.
    pub(crate) fn machine_resolve_live_boundary_joins(
        &mut self,
        run_id: &RunId,
    ) -> Result<crate::meerkat_machine::driver::LiveBoundaryJoinResolution, RuntimeDriverError>
    {
        let joined = self.published_live_boundary_joins(run_id);
        let mut resolution = crate::meerkat_machine::driver::LiveBoundaryJoinResolution::default();
        if joined.is_empty() {
            self.prune_resolved_live_boundary_join_witnesses();
            return Ok(resolution);
        }
        let checkpoint = self.rollback_snapshot();
        let run_stopped = self.run_stop_requested_for(run_id);
        for input_id in joined {
            if run_stopped {
                match self.live_boundary_join_observation(run_id, &input_id) {
                    Ok(mm_dsl::LiveBoundaryJoinObservation::AppliedRetained) => {}
                    Ok(_) => {
                        // Terminalized by the caller with its own completion
                        // batch through the generated `RunStopped` arm.
                        resolution.stopped.push(input_id);
                        continue;
                    }
                    Err(error) => {
                        self.restore_rollback_snapshot(checkpoint);
                        return Err(error);
                    }
                }
            }
            match self.resolve_one_live_boundary_join(run_id, &input_id) {
                Ok(mm_dsl::LiveBoundaryJoinObservation::AppliedRetained) => {
                    resolution.retained.push(input_id);
                }
                Ok(observation) => {
                    if observation == mm_dsl::LiveBoundaryJoinObservation::AppliedDiscarded {
                        resolution.discarded.push(input_id.clone());
                    }
                    resolution.requeued.push(input_id);
                }
                Err(error) => {
                    self.restore_rollback_snapshot(checkpoint);
                    return Err(error);
                }
            }
        }
        self.prune_resolved_live_boundary_join_witnesses();
        Ok(resolution)
    }

    /// Whether generated authority holds a run-fenced Stop for `run_id`.
    pub(crate) fn run_stop_requested_for(&self, run_id: &RunId) -> bool {
        let dsl_run_id = mm_dsl::RunId::from_domain(run_id);
        self.with_dsl_state(|state| state.run_stop_requested.as_ref() == Some(&dsl_run_id))
    }

    /// Typed observation of one joined durable append, read from its final
    /// core delivery witness.
    fn live_boundary_join_observation(
        &self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<mm_dsl::LiveBoundaryJoinObservation, RuntimeDriverError> {
        let outcome = self
            .live_boundary_join_witnesses
            .get(input_id)
            .map(meerkat_core::CoreBoundaryDeliveryWitness::outcome)
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "durable live-boundary input {input_id} joined run {run_id} without a core delivery witness"
                ))
            })?;
        match outcome {
            meerkat_core::CoreBoundaryDeliveryOutcome::Applied => {
                Ok(mm_dsl::LiveBoundaryJoinObservation::AppliedRetained)
            }
            meerkat_core::CoreBoundaryDeliveryOutcome::Discarded => {
                Ok(mm_dsl::LiveBoundaryJoinObservation::AppliedDiscarded)
            }
            meerkat_core::CoreBoundaryDeliveryOutcome::Withdrawn => {
                Ok(mm_dsl::LiveBoundaryJoinObservation::NotApplied)
            }
            meerkat_core::CoreBoundaryDeliveryOutcome::Pending => {
                Err(RuntimeDriverError::Internal(format!(
                    "durable live-boundary input {input_id} still has a pending core delivery witness after run {run_id} ended"
                )))
            }
        }
    }

    /// Terminalize one unretained join of a stopped run as `Cancelled`
    /// through the generated `ResolveLiveBoundaryDurableAppendJoinRunStopped`
    /// arm. The caller stages the input's completion batch first. Atomic on
    /// failure.
    pub(crate) fn machine_cancel_stopped_live_boundary_join(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        let checkpoint = self.rollback_snapshot();
        let result = self.cancel_stopped_live_boundary_join_inner(run_id, input_id);
        if result.is_err() {
            self.restore_rollback_snapshot(checkpoint);
        }
        result
    }

    fn cancel_stopped_live_boundary_join_inner(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<(), RuntimeDriverError> {
        let observation = self.live_boundary_join_observation(run_id, input_id)?;
        let lane = self.input_recovery_lane(input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "generated recovery lane missing for stopped durable live-boundary input {input_id}"
            ))
        })?;
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::ResolveLiveBoundaryDurableAppendJoin {
                run_id: mm_dsl::RunId::from_domain(run_id),
                input_id: Self::dsl_key(input_id),
                lane: mm_dsl::InputLane::from(lane),
                observation,
            },
            "ResolveLiveBoundaryDurableAppendJoin(RunStopped)",
        )?;
        self.live_boundary_join_witnesses.remove(input_id);
        self.sync_terminal_projection_from_machine(
            input_id,
            InputLifecycleState::Staged,
            InputLifecycleState::Abandoned,
            "ResolveLiveBoundaryDurableAppendJoin(RunStopped)",
        )?;
        self.events
            .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                InputLifecycleEvent::Abandoned {
                    input_id: input_id.clone(),
                    reason: InputAbandonReason::Cancelled,
                },
            )));
        Ok(())
    }

    fn resolve_one_live_boundary_join(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<mm_dsl::LiveBoundaryJoinObservation, RuntimeDriverError> {
        let observation = self.live_boundary_join_observation(run_id, input_id)?;
        let lane = self.input_recovery_lane(input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "generated recovery lane missing for durable live-boundary input {input_id}"
            ))
        })?;
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::ResolveLiveBoundaryDurableAppendJoin {
                run_id: mm_dsl::RunId::from_domain(run_id),
                input_id: Self::dsl_key(input_id),
                lane: mm_dsl::InputLane::from(lane),
                observation,
            },
            "ResolveLiveBoundaryDurableAppendJoin",
        )?;
        self.live_boundary_join_witnesses.remove(input_id);
        let retained = observation == mm_dsl::LiveBoundaryJoinObservation::AppliedRetained;
        if !retained {
            let now = Utc::now();
            if let Some(state) = self.ledger.get_mut(input_id) {
                state.history.push(InputStateHistoryEntry {
                    timestamp: now,
                    from: InputLifecycleState::Staged,
                    to: InputLifecycleState::Queued,
                    reason: Some(format!(
                        "ResolveLiveBoundaryDurableAppendJoin({observation:?})"
                    )),
                });
                state.updated_at = now;
            }
            self.emit_event(RuntimeEvent::InputLifecycle(InputLifecycleEvent::Queued {
                input_id: input_id.clone(),
            }));
        }
        Ok(observation)
    }

    /// Drop witnesses whose join the machine no longer holds (resolved, or
    /// cleared by an abnormal run end that leaves the input Staged for
    /// recovery).
    fn prune_resolved_live_boundary_join_witnesses(&mut self) {
        let joined = self.with_dsl_state(|state| {
            state
                .input_live_boundary_join_run
                .keys()
                .cloned()
                .collect::<std::collections::HashSet<_>>()
        });
        self.live_boundary_join_witnesses
            .retain(|input_id, _| joined.contains(&Self::dsl_key(input_id)));
    }

    /// Consume one Retained durable join under its still-current run with a
    /// live-boundary checkpoint receipt. Used when the run ends without a
    /// committed boundary but the image that carries the append is retained
    /// (an ephemeral session keeps the failed or cancelled run's transcript):
    /// the input is consumed exactly once and never replayed with its batch.
    pub(crate) fn machine_consume_retained_live_boundary_join(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> Result<RunBoundaryReceipt, RuntimeDriverError> {
        let checkpoint = self.rollback_snapshot();
        let result = self
            .machine_resolve_live_boundary_context_receipt(run_id, input_id)
            .and_then(|receipt| {
                self.machine_realize_boundary_applied(run_id, &receipt)
                    .and_then(|()| {
                        self.machine_realize_run_completed(run_id, std::slice::from_ref(input_id))
                    })
                    .map(|()| receipt)
            });
        match result {
            Ok(receipt) => Ok(receipt),
            Err(error) => {
                self.restore_rollback_snapshot(checkpoint);
                Err(error)
            }
        }
    }

    pub fn rollback_staged(&mut self, input_ids: &[InputId]) -> Result<(), RuntimeDriverError> {
        for input_id in input_ids {
            // Skip inputs that are no longer in Staged (terminal or never-staged).
            if self.input_phase(input_id) != Some(InputLifecycleState::Staged) {
                continue;
            }
            let Some(_state) = self.ledger.get(input_id) else {
                continue;
            };

            let lane = self.input_recovery_lane(input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated recovery lane missing for rollback of staged input '{input_id}'"
                ))
            })?;
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::ResolveStagedRollback {
                    input_id: Self::dsl_key(input_id),
                    lane: mm_dsl::InputLane::from(lane),
                },
                "ResolveStagedRollback",
            )?;

            match self.input_phase_required(input_id, "after staged rollback resolution")? {
                InputLifecycleState::Queued => {
                    let now = Utc::now();
                    if let Some(state) = self.ledger.get_mut(input_id) {
                        state.history.push(InputStateHistoryEntry {
                            timestamp: now,
                            from: InputLifecycleState::Staged,
                            to: InputLifecycleState::Queued,
                            reason: Some("ResolveStagedRollback".into()),
                        });
                        state.updated_at = now;
                    }
                }
                InputLifecycleState::Abandoned => {
                    self.sync_terminal_projection_from_machine(
                        input_id,
                        InputLifecycleState::Staged,
                        InputLifecycleState::Abandoned,
                        "ResolveStagedRollback->Abandon",
                    )?;
                    // The generated arm chose the reason: the retry cap, or a
                    // run-fenced Stop of the run this input contributed to.
                    let reason = match self.input_terminal_outcome(input_id) {
                        Some(InputTerminalOutcome::Abandoned { reason }) => reason,
                        other => {
                            return Err(RuntimeDriverError::Internal(format!(
                                "generated staged rollback abandoned input {input_id} with terminal outcome {other:?}"
                            )));
                        }
                    };
                    tracing::warn!(
                        input_id = %input_id,
                        ?reason,
                        "input abandoned by generated staged rollback resolution"
                    );
                    self.events
                        .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                            InputLifecycleEvent::Abandoned {
                                input_id: input_id.clone(),
                                reason,
                            },
                        )));
                }
                other => {
                    return Err(RuntimeDriverError::Internal(format!(
                        "generated staged rollback resolution for input {input_id} produced unexpected phase {other:?}"
                    )));
                }
            }
        }

        Ok(())
    }

    /// Resolve queued inputs the generated staging authority REFUSED.
    ///
    /// `StageForRun` only increments the attempt count when every guard passes,
    /// so a refused input accrued nothing and could never reach the
    /// max-attempts valve - it starved, and under fifo it starved the whole
    /// lane behind it (field 0.8.22). The machine owns the disposition exactly
    /// as it does for a staged-then-failed input: another attempt at the back
    /// of the backlog, or a typed terminal outcome at the retry cap. The shell
    /// supplies only the generated recovery-lane witness.
    ///
    /// Returns the inputs the machine terminalized, so the caller can fail
    /// exactly their completion waiters and leave deferred ones pending.
    pub(crate) fn resolve_unstageable_queued_inputs(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        // ALL-OR-NOTHING PRECONDITION.
        //
        // The disposition below is applied to the WHOLE batch, and one member
        // can be unresolvable while its siblings are perfectly healthy. Applied
        // member-by-member, a batch of [healthy-at-cap, corrupt] abandons the
        // HEALTHY input and only then errors on the corrupt one - so a corrupt
        // sibling costs a legitimate input its work, and the loss is durable
        // while the error is not.
        //
        // A healthy row really can sit at the cap: `RecoverInputLifecycle`
        // restores `input_attempt_counts` absolutely from the persisted seed
        // with no cap bound on a Queued row, so a restart can hand this loop a
        // member one refusal away from terminalization.
        //
        // So every member is verified BEFORE any member is applied. If any
        // member fails, nothing is applied and the existing typed error stands.
        // The failure mode becomes a stuck member with an explicit error naming
        // the input - visible, and clearable by an operator - instead of a
        // silent abandonment of work nobody asked to lose.
        let mut resolvable = Vec::with_capacity(input_ids.len());
        for input_id in input_ids {
            // Skip anything the machine already resolved out of the queued
            // world (terminalized, or staged by a concurrent path). This is a
            // resolved-member skip, not an "already resolved" judgement the
            // shell is making on the machine's behalf: a row still claiming
            // InputPhase::Queued always reaches the machine, and if it lost its
            // lane the DSL's own `input_lane_bound` guard rejects loudly (same
            // split `DeferInputBehindBacklogAlreadyResolved` draws).
            if self.input_phase(input_id) != Some(InputLifecycleState::Queued) {
                continue;
            }
            // A Queued row with no recovery lane is projection corruption, not
            // a reachable refusal cause: `recovered_current_lane_matches_phase`
            // forces lane == recovery_lane with both Some for any recovered
            // Queued row, and every producer of a Queued row
            // (QueueAccepted, SteerAccepted, ChangeLane, RollbackStaged,
            // ResolveStagedRollbackQueued) inserts both together. Fail loudly
            // rather than inventing a lane: both `ResolveUnstageableQueuedInput`
            // transitions guard `recovery_lane_matches`, so a fabricated
            // witness would be refused anyway and the refusal would be silent.
            let lane = self.input_recovery_lane(input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated recovery lane missing for unstageable queued input '{input_id}'"
                ))
            })?;
            resolvable.push((input_id, lane));
        }

        let mut abandoned = Vec::new();
        for (input_id, lane) in resolvable {
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::ResolveUnstageableQueuedInput {
                    input_id: Self::dsl_key(input_id),
                    lane: mm_dsl::InputLane::from(lane),
                },
                "ResolveUnstageableQueuedInput",
            )?;

            match self.input_phase_required(input_id, "after unstageable queued resolution")? {
                InputLifecycleState::Queued => {
                    let attempts = self.input_attempt_count(input_id);
                    tracing::warn!(
                        input_id = %input_id,
                        attempts,
                        "queued input refused by generated staging authority; deferred behind the backlog for another attempt"
                    );
                }
                InputLifecycleState::Abandoned => {
                    let attempts = self.input_attempt_count(input_id);
                    // ERROR, not WARN: this is durable work loss, and the log
                    // is the only channel that carries it. The typed
                    // `InputLifecycleEvent::Abandoned` pushed below goes into
                    // `self.events`, whose only `drain_events` caller in the
                    // workspace is a unit test, and the waiter receives a
                    // stringly `AuthorityUnavailable` that consumers correctly
                    // read as plumbing noise rather than a terminal fact.
                    tracing::error!(
                        input_id = %input_id,
                        attempts,
                        "queued input abandoned after generated max stage attempts of refused staging"
                    );
                    self.sync_terminal_projection_from_machine(
                        input_id,
                        InputLifecycleState::Queued,
                        InputLifecycleState::Abandoned,
                        "ResolveUnstageableQueuedInput->Abandon",
                    )?;
                    self.events
                        .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                            InputLifecycleEvent::Abandoned {
                                input_id: input_id.clone(),
                                reason: InputAbandonReason::MaxAttemptsExhausted { attempts },
                            },
                        )));
                    abandoned.push(input_id.clone());
                }
                other => {
                    return Err(RuntimeDriverError::Internal(format!(
                        "generated unstageable queued resolution for input {input_id} produced unexpected phase {other:?}"
                    )));
                }
            }
        }

        Ok(abandoned)
    }

    /// End the session, for the records the machine holds marked, ahead of
    /// its retire: for a caller that ends the session and takes the wire to
    /// its peers away before the retire itself runs. A marked record's
    /// answer becomes owed only when the session ends, and a retire that
    /// runs after the wire is gone would make it owed too late to be sent.
    /// The machine decides as it does at a retire
    /// ([`Self::report_session_end_for_marked_peer_inputs`]); the retire
    /// that follows ([`Self::finalize_retire`]) finds no mark left.
    pub(crate) fn end_session_for_marked_peer_inputs_ahead_of_retire(&mut self) {
        self.report_session_end_for_marked_peer_inputs(&InputAbandonReason::Retired);
    }

    pub(crate) fn finalize_retire(&mut self) -> RetireReport {
        // A retire that sweeps nothing still ends the session for the
        // records the machine holds marked.
        self.report_session_end_for_marked_peer_inputs(&InputAbandonReason::Retired);
        let inputs_pending_drain = self
            .ledger
            .iter()
            .filter(|(id, _)| self.input_is_non_terminal_by_authority(id))
            .count();
        RetireReport {
            inputs_abandoned: 0,
            inputs_pending_drain,
        }
    }

    pub(crate) fn reset_cleanup(&mut self) -> Result<ResetReport, RuntimeDriverError> {
        let abandoned = self.abandon_all_non_terminal(InputAbandonReason::Reset)?;
        self.post_admission_signal = PostAdmissionSignal::None;
        Ok(ResetReport {
            inputs_abandoned: abandoned,
        })
    }

    pub(crate) fn destroy_cleanup(&mut self) -> Result<usize, RuntimeDriverError> {
        let abandoned = self.abandon_all_non_terminal(InputAbandonReason::Destroyed)?;
        self.post_admission_signal = PostAdmissionSignal::None;
        Ok(abandoned)
    }

    pub(crate) fn stop_runtime_cleanup(
        &mut self,
        retained_before_exit: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.stop_non_terminal_inputs(retained_before_exit)?;
        Ok(())
    }

    /// The inputs among `input_ids` that the generated stop classifier
    /// retains or keeps now. The stop terminalization asks before the
    /// executor's exit, to stage the runless carriers for the other inputs
    /// only; the exit does not change a verdict, and the stop checks that it
    /// gives the same one ([`Self::stop_non_terminal_inputs`]).
    pub(crate) fn stop_retained_input_ids(
        &mut self,
        input_ids: &[InputId],
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let mut retained = Vec::new();
        for id in input_ids {
            if !self.input_is_non_terminal_by_authority(id) {
                continue;
            }
            if matches!(
                self.classify_stop_input(id)?,
                (
                    mm_dsl::StopInputDisposition::Retain | mm_dsl::StopInputDisposition::Keep,
                    _
                )
            ) {
                retained.push(id.clone());
            }
        }
        Ok(retained)
    }

    /// End the non-terminal inputs of a runtime stop. The generated stop
    /// classifier decides each one: an input it retains (the unregister
    /// began with the requeue disposition, and the input is an eligible
    /// queued prompt, or an input of a run marked resumable and not resumed
    /// yet, which stays Staged or Applied and bound to its run) keeps its
    /// phase and payload and is durably marked with the stop's time and max
    /// age, which replace a mark an earlier stop left: its requeue age counts
    /// from this stop. An input it keeps (the rollback of a materialization
    /// that never served keeps every input its registration recovered, but
    /// the inputs bound to a run marked resumable whose stop was asked) stays
    /// exactly as the store holds it: this stop adds no mark, and a mark an
    /// earlier stop left stays. Every other input ends as stopped. Returns
    /// the retained and kept inputs.
    ///
    /// `retained_before_exit` is the set the classifier retained before the
    /// executor's exit, for which no runless carrier was staged. The stop
    /// refuses before it changes any input if its own verdicts differ.
    pub(crate) fn stop_non_terminal_inputs(
        &mut self,
        retained_before_exit: &[InputId],
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let non_terminal_ids: Vec<InputId> = self
            .ledger
            .iter()
            .filter(|&(id, _)| self.input_is_non_terminal_by_authority(id))
            .map(|(id, _)| id.clone())
            .collect();
        let mut verdicts = Vec::with_capacity(non_terminal_ids.len());
        for id in non_terminal_ids {
            let verdict = self.classify_stop_input(&id)?;
            verdicts.push((id, verdict));
        }
        let retained_now: std::collections::HashSet<&InputId> = verdicts
            .iter()
            .filter(|(_, (disposition, _))| {
                matches!(
                    disposition,
                    mm_dsl::StopInputDisposition::Retain | mm_dsl::StopInputDisposition::Keep
                )
            })
            .map(|(id, _)| id)
            .collect();
        let retained_before: std::collections::HashSet<&InputId> =
            retained_before_exit.iter().collect();
        if retained_now != retained_before {
            return Err(RuntimeDriverError::Internal(format!(
                "the stop classifier retained {retained_now:?} after the executor exit but \
                 {retained_before:?} before it, whose complement got the runless carriers"
            )));
        }
        let stopped_at = Utc::now();
        let mut retained = Vec::new();
        let mut stopped = Vec::new();
        for (id, verdict) in verdicts {
            match verdict {
                (mm_dsl::StopInputDisposition::Retain, max_age_ms) => {
                    let state = self.ledger.get_mut(&id).ok_or_else(|| {
                        RuntimeDriverError::Internal(format!(
                            "input {id} vanished from the ledger while its stop was classified"
                        ))
                    })?;
                    state.stop_requeue = Some(crate::input_state::StopRequeueMark {
                        stopped_at,
                        max_age_ms,
                    });
                    state.updated_at = stopped_at;
                    retained.push(id);
                }
                // Kept exactly as the store holds it: the next registration
                // recovers it as an earlier process left it.
                (mm_dsl::StopInputDisposition::Keep, _) => retained.push(id),
                (mm_dsl::StopInputDisposition::Abandon, _) => stopped.push(id),
            }
        }
        self.abandon_non_terminal_inputs(&stopped, &InputAbandonReason::Stopped)?;
        Ok(retained)
    }

    /// Ask the generated stop classifier about one non-terminal input. The
    /// shell supplies only the facts the machine does not hold: the row's
    /// durability (a row without its payload cannot run again, so it is
    /// observed as missing), whether the input is a directed one, and
    /// whether its own turn metadata binds it to an objective.
    fn classify_stop_input(
        &mut self,
        input_id: &InputId,
    ) -> Result<(mm_dsl::StopInputDisposition, u64), RuntimeDriverError> {
        let (durability, directed, objective_bound) = {
            let state = self.ledger.get(input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "input {input_id} is not in the ledger its stop classification reads"
                ))
            })?;
            match state.persisted_input.as_ref() {
                Some(input) => (
                    mm_dsl::InputDurabilityKind::from(state.durability),
                    // A payload whose directed correlation does not validate
                    // is never kept.
                    !matches!(
                        crate::input::validated_directed_interaction_id(input),
                        Ok(None)
                    ),
                    crate::runtime_loop::input_own_turn_metadata(input)
                        .transcript_identity
                        .objective_id
                        .is_some(),
                ),
                None => (mm_dsl::InputDurabilityKind::Missing, false, false),
            }
        };
        let key = Self::dsl_key(input_id);
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::ClassifyStopInputDisposition {
                input_id: key.clone(),
                durability,
                directed,
                objective_bound,
            },
            "ClassifyStopInputDisposition",
        )?;
        effects
            .into_iter()
            .find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::StopInputDispositionClassified {
                    input_id,
                    disposition,
                    requeue_max_age_ms,
                } if input_id == key => Some((disposition, requeue_max_age_ms)),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "ClassifyStopInputDisposition emitted no verdict for input {input_id}"
                ))
            })
    }

    pub(crate) fn finalize_stop_runtime(
        &mut self,
        retained_before_exit: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.stop_runtime_cleanup(retained_before_exit)
    }

    pub fn recover_ephemeral(&mut self) -> Result<RecoveryReport, RuntimeDriverError> {
        crate::meerkat_machine::machine_recover_ephemeral_driver(self)
    }

    pub(crate) fn recycle_preserving_work(&mut self) -> Result<usize, RuntimeDriverError> {
        let transferred = self
            .ledger
            .iter()
            .filter(|(id, _)| self.input_is_non_terminal_by_authority(id))
            .count();
        let runtime_id = self.runtime_id.clone();
        let ledger = self.ledger.clone();
        let preserved_dsl = self.dsl.clone();
        let preserved_admission_order = std::mem::take(&mut self.admission_order);
        let preserved_handling_mode = std::mem::take(&mut self.handling_mode);
        let preserved_is_prompt = std::mem::take(&mut self.is_prompt_set);
        let preserved_content_shape = std::mem::take(&mut self.content_shape);
        let preserved_request_id = std::mem::take(&mut self.request_id);
        let preserved_reservation_key = std::mem::take(&mut self.reservation_key);
        let preserved_policy_snapshot = std::mem::take(&mut self.policy_snapshot);
        let control = self.control.clone();
        let work_host = self.work_authorization_host.clone();
        let work_supported = self.executor_supports_work_authorization;
        let work_health = self.work_durability_health.clone();
        let durable_replay_authority = self.durable_replay_authority;
        let consent_scope_domain = self.consent_scope_domain.clone();
        let consent_hosting = self.consent_hosting.clone();
        // The machine keeps its controller holds across a recycle, and their
        // budgets keep running from their first answer.
        let controller_hold_clock = std::mem::take(&mut self.controller_hold_clock);
        // The machine keeps its mark of a resumable run and its admission
        // hold across a recycle: the run has waited since that mark, and the
        // hold's undecided rounds stay those this registration noted.
        let resumable_mark_clock = self.resumable_mark_clock.take();
        let resumed_run_admission_note = self.resumed_run_admission_note.take();

        *self = Self::new_with_control(runtime_id, control);
        self.work_authorization_host = work_host;
        self.executor_supports_work_authorization = work_supported;
        self.work_durability_health = work_health;
        self.durable_replay_authority = durable_replay_authority;
        self.consent_scope_domain = consent_scope_domain;
        self.consent_hosting = consent_hosting;
        self.ledger = ledger;
        self.dsl = preserved_dsl;
        self.admission_order = preserved_admission_order;
        self.handling_mode = preserved_handling_mode;
        self.is_prompt_set = preserved_is_prompt;
        self.content_shape = preserved_content_shape;
        self.request_id = preserved_request_id;
        self.reservation_key = preserved_reservation_key;
        self.policy_snapshot = preserved_policy_snapshot;
        self.controller_hold_clock = controller_hold_clock;
        self.resumable_mark_clock = resumable_mark_clock;
        self.resumed_run_admission_note = resumed_run_admission_note;

        self.recover_ephemeral()?;

        Ok(transferred)
    }

    fn emit_event(&mut self, event: RuntimeEvent) {
        let admitted = matches!(
            event,
            RuntimeEvent::InputLifecycle(InputLifecycleEvent::Accepted { .. })
        );
        self.events.push(self.make_envelope(event));
        if admitted {
            self.admissions
                .send_modify(|admissions| *admissions = admissions.wrapping_add(1));
        }
    }

    /// Subscribe to input admissions. Subscribe while holding the driver
    /// before checking the ledger, so an admission after the check is a
    /// change on this receiver.
    pub(crate) fn subscribe_admissions(&self) -> crate::tokio::sync::watch::Receiver<u64> {
        self.admissions.subscribe()
    }

    /// The machine's idempotency verdict for a resubmission the persistent
    /// store deduplicated, taken under the same driver lock as the
    /// in-memory admission's ([`Self::resolve_idempotency`]). A key the
    /// machine still holds names an input this registration tracks, so the
    /// resubmission waits on it: the duplicate verdict records live work,
    /// after which the registration's unregister keeps nothing
    /// (`registration_live_input_seen`). A key the machine no longer holds
    /// (its input ended and was archived) changes nothing.
    pub(crate) fn resolve_durable_idempotency_duplicate(
        &mut self,
        input: &Input,
    ) -> Result<(), RuntimeDriverError> {
        let key = crate::input_authority::qualified_idempotency_key(input)?;
        self.resolve_idempotency(
            input.id(),
            key.as_ref().map(std::string::ToString::to_string),
        )?;
        Ok(())
    }

    pub(crate) fn record_durable_idempotency_deduplication(
        &mut self,
        input_id: InputId,
        existing_id: InputId,
    ) {
        self.emit_event(RuntimeEvent::InputLifecycle(
            InputLifecycleEvent::Deduplicated {
                input_id,
                existing_id,
            },
        ));
    }

    fn make_envelope(&self, event: RuntimeEvent) -> RuntimeEventEnvelope {
        RuntimeEventEnvelope {
            id: crate::identifiers::RuntimeEventId::new(),
            timestamp: chrono::Utc::now(),
            runtime_id: self.runtime_id.clone(),
            event,
            causation_id: None,
            correlation_id: None,
        }
    }

    fn resolve_admission_plan_input(
        authority: &MachineAdmissionAuthority,
    ) -> mm_dsl::MeerkatMachineInput {
        authority.to_dsl_input()
    }

    fn handling_mode_from_admission_lane(lane: mm_dsl::InputLane) -> HandlingMode {
        match lane {
            mm_dsl::InputLane::Queue => HandlingMode::Queue,
            mm_dsl::InputLane::Steer => HandlingMode::Steer,
        }
    }

    fn admission_plan_from_machine_effect(
        plan: mm_dsl::AdmissionPlanKind,
        queue_action: mm_dsl::AdmissionQueueActionKind,
        lane: mm_dsl::InputLane,
        existing_action: mm_dsl::AdmissionExistingQueuedActionKind,
        existing_input_id: Option<String>,
    ) -> Result<AdmissionPlan, RuntimeDriverError> {
        if matches!(plan, mm_dsl::AdmissionPlanKind::ConsumedOnAccept) {
            return Ok(AdmissionPlan::ConsumedOnAccept);
        }

        let target = Self::handling_mode_from_admission_lane(lane);
        let queue_action = match queue_action {
            mm_dsl::AdmissionQueueActionKind::None => AdmissionQueueAction::None,
            mm_dsl::AdmissionQueueActionKind::EnqueueTo => {
                AdmissionQueueAction::EnqueueTo { target }
            }
            mm_dsl::AdmissionQueueActionKind::EnqueueFront => {
                AdmissionQueueAction::EnqueueFront { target }
            }
        };
        let existing_action = match (existing_action, existing_input_id) {
            (mm_dsl::AdmissionExistingQueuedActionKind::None, None) => None,
            (mm_dsl::AdmissionExistingQueuedActionKind::None, Some(existing_id)) => {
                return Err(RuntimeDriverError::Internal(format!(
                    "ResolveAdmissionPlan emitted existing input '{existing_id}' without existing action"
                )));
            }
            (mm_dsl::AdmissionExistingQueuedActionKind::Coalesce, Some(existing_id)) => {
                let existing_id = existing_id
                    .parse::<uuid::Uuid>()
                    .map(InputId::from_uuid)
                    .map_err(|err| {
                        RuntimeDriverError::Internal(format!(
                            "ResolveAdmissionPlan emitted invalid coalesce target id: {err}"
                        ))
                    })?;
                Some(ExistingQueuedAdmissionAction::Coalesce { existing_id })
            }
            (mm_dsl::AdmissionExistingQueuedActionKind::Supersede, Some(existing_id)) => {
                let existing_id = existing_id
                    .parse::<uuid::Uuid>()
                    .map(InputId::from_uuid)
                    .map_err(|err| {
                        RuntimeDriverError::Internal(format!(
                            "ResolveAdmissionPlan emitted invalid supersede target id: {err}"
                        ))
                    })?;
                Some(ExistingQueuedAdmissionAction::Supersede { existing_id })
            }
            (action, None) => {
                return Err(RuntimeDriverError::Internal(format!(
                    "ResolveAdmissionPlan emitted {action:?} without an existing input target"
                )));
            }
        };

        Ok(AdmissionPlan::Queued {
            persist_and_queue: true,
            queue_action,
            existing_action,
        })
    }

    fn resolved_idempotency_from_machine_effects(
        input_id: &InputId,
        effects: Vec<mm_dsl::MeerkatMachineEffect>,
    ) -> Result<Option<InputId>, RuntimeDriverError> {
        let Some((effect_input_id, result, existing_input_id)) =
            effects.into_iter().find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::AdmissionIdempotencyResolved {
                    input_id,
                    result,
                    existing_input_id,
                } => Some((input_id, result, existing_input_id)),
                _ => None,
            })
        else {
            return Err(RuntimeDriverError::Internal(
                "ResolveAdmissionIdempotency emitted no AdmissionIdempotencyResolved effect".into(),
            ));
        };

        if effect_input_id != input_id.to_string() {
            return Err(RuntimeDriverError::Internal(format!(
                "ResolveAdmissionIdempotency returned input id '{effect_input_id}' for '{input_id}'"
            )));
        }

        match (result, existing_input_id) {
            (mm_dsl::AdmissionIdempotencyResultKind::Accept, None) => Ok(None),
            (mm_dsl::AdmissionIdempotencyResultKind::Accept, Some(existing_id)) => {
                Err(RuntimeDriverError::Internal(format!(
                    "ResolveAdmissionIdempotency accepted '{input_id}' but emitted existing input '{existing_id}'"
                )))
            }
            (mm_dsl::AdmissionIdempotencyResultKind::Deduplicated, Some(existing_id)) => {
                let existing_id = existing_id
                    .parse::<uuid::Uuid>()
                    .map(InputId::from_uuid)
                    .map_err(|err| {
                        RuntimeDriverError::Internal(format!(
                            "ResolveAdmissionIdempotency emitted invalid existing input id: {err}"
                        ))
                    })?;
                Ok(Some(existing_id))
            }
            (mm_dsl::AdmissionIdempotencyResultKind::Deduplicated, None) => {
                Err(RuntimeDriverError::Internal(format!(
                    "ResolveAdmissionIdempotency deduplicated '{input_id}' without an existing input"
                )))
            }
        }
    }

    fn admission_validation_from_machine_effects(
        input_id: &InputId,
        effects: Vec<mm_dsl::MeerkatMachineEffect>,
    ) -> Result<Option<mm_dsl::AdmissionRejectReasonKind>, RuntimeDriverError> {
        let Some((effect_input_id, result, reject_reason)) =
            effects.into_iter().find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::AdmissionValidationResolved {
                    input_id,
                    result,
                    reject_reason,
                } => Some((input_id, result, reject_reason)),
                _ => None,
            })
        else {
            return Err(RuntimeDriverError::Internal(
                "ResolveAdmissionValidation emitted no AdmissionValidationResolved effect".into(),
            ));
        };

        if effect_input_id != input_id.to_string() {
            return Err(RuntimeDriverError::Internal(format!(
                "ResolveAdmissionValidation returned input id '{effect_input_id}' for '{input_id}'"
            )));
        }

        match (result, reject_reason) {
            (mm_dsl::AdmissionValidationResultKind::Accept, None) => Ok(None),
            (mm_dsl::AdmissionValidationResultKind::Accept, Some(reason)) => {
                Err(RuntimeDriverError::Internal(format!(
                    "ResolveAdmissionValidation accepted '{input_id}' but emitted rejection reason {reason:?}"
                )))
            }
            (mm_dsl::AdmissionValidationResultKind::Reject, Some(reason)) => Ok(Some(reason)),
            (mm_dsl::AdmissionValidationResultKind::Reject, None) => {
                Err(RuntimeDriverError::Internal(format!(
                    "ResolveAdmissionValidation rejected '{input_id}' without a typed reason"
                )))
            }
        }
    }

    fn resolve_admission_validation(
        &self,
        input_id: &InputId,
        facts: AdmissionValidationFacts<'_>,
    ) -> Result<Option<mm_dsl::AdmissionRejectReasonKind>, RuntimeDriverError> {
        let effects = self.dsl_preview(
            mm_dsl::MeerkatMachineInput::ResolveAdmissionValidation {
                input_id: Self::dsl_key(input_id),
                input_kind: mm_dsl::AdmissionInputKind::from(facts.input_kind),
                input_origin: mm_dsl::AdmissionInputOriginKind::from(facts.input_origin),
                durability: mm_dsl::InputDurabilityKind::from(facts.durability),
                peer_handling_mode_valid: facts.peer_handling_mode_valid,
                peer_response_terminal_structurally_valid: facts
                    .peer_response_terminal_structurally_valid,
                peer_response_terminal_observed_status: facts
                    .peer_response_terminal_observed_status,
            },
            "ResolveAdmissionValidation",
        )?;
        Self::admission_validation_from_machine_effects(input_id, effects)
    }

    fn peer_response_terminal_observed_status(
        input: &Input,
    ) -> mm_dsl::PeerResponseTerminalObservedStatus {
        let Input::Peer(peer) = input else {
            return mm_dsl::PeerResponseTerminalObservedStatus::NotPeerTerminal;
        };
        let Some(crate::input::PeerConvention::ResponseTerminal { status, .. }) = &peer.convention
        else {
            return mm_dsl::PeerResponseTerminalObservedStatus::NotPeerTerminal;
        };

        match status {
            meerkat_core::handles::PeerResponseTerminalProjectionStatus::Completed => {
                mm_dsl::PeerResponseTerminalObservedStatus::Completed
            }
            meerkat_core::handles::PeerResponseTerminalProjectionStatus::Failed => {
                mm_dsl::PeerResponseTerminalObservedStatus::Failed
            }
            meerkat_core::handles::PeerResponseTerminalProjectionStatus::Cancelled => {
                mm_dsl::PeerResponseTerminalObservedStatus::Cancelled
            }
        }
    }

    fn peer_response_terminal_generated_rejection_detail(input: &Input) -> Option<String> {
        let Input::Peer(peer) = input else {
            return None;
        };
        let Some(crate::input::PeerConvention::ResponseTerminal { status, .. }) = &peer.convention
        else {
            return None;
        };

        Some(format!(
            "peer response terminal status rejected by generated authority: {}",
            status.label()
        ))
    }

    /// Render the machine-emitted typed rejection reason into the domain
    /// `RejectReason`. Durability rejection text is pure rendering of the
    /// typed reason the generated authority emitted — the shell does not
    /// re-evaluate any durability rule here.
    fn reject_reason_from_machine_validation(
        reason: mm_dsl::AdmissionRejectReasonKind,
        input_kind: crate::identifiers::InputKind,
        peer_handling_mode_detail: Option<&str>,
        peer_response_terminal_detail: Option<&str>,
    ) -> Result<RejectReason, RuntimeDriverError> {
        let missing_detail = || {
            RuntimeDriverError::Internal(format!(
                "ResolveAdmissionValidation emitted {reason:?} without matching validation detail"
            ))
        };
        match reason {
            mm_dsl::AdmissionRejectReasonKind::DurabilityMissing => {
                Ok(RejectReason::DurabilityViolation {
                    detail: "input durability observation missing".to_owned(),
                })
            }
            mm_dsl::AdmissionRejectReasonKind::ExternalDerivedDurabilityForbidden => {
                Ok(RejectReason::DurabilityViolation {
                    detail: "External ingress cannot submit derived inputs".to_owned(),
                })
            }
            mm_dsl::AdmissionRejectReasonKind::DerivedDurabilityForbiddenForInputKind => {
                Ok(RejectReason::DurabilityViolation {
                    detail: format!("Derived durability forbidden for {input_kind}"),
                })
            }
            mm_dsl::AdmissionRejectReasonKind::PeerHandlingModeInvalid => {
                Ok(RejectReason::PeerHandlingModeInvalid {
                    detail: peer_handling_mode_detail
                        .ok_or_else(missing_detail)?
                        .to_owned(),
                })
            }
            mm_dsl::AdmissionRejectReasonKind::PeerResponseTerminalInvalid => {
                Ok(RejectReason::PeerResponseTerminalInvalid {
                    detail: peer_response_terminal_detail
                        .ok_or_else(missing_detail)?
                        .to_owned(),
                })
            }
        }
    }

    fn reject_peer_response_terminal_observation_if_present(
        &mut self,
        input: &Input,
        detail: &str,
    ) {
        let Input::Peer(peer) = input else {
            return;
        };
        let Some(crate::input::PeerConvention::ResponseTerminal { request_id, .. }) =
            &peer.convention
        else {
            return;
        };
        let Ok(corr_id) = uuid::Uuid::parse_str(request_id) else {
            return;
        };
        // The observation's signer, as ingress admitted it. Only the peer
        // the request was sent to can cancel it: the generated rejection is
        // guarded on the recorded addressee, and an observation without a
        // canonical signer cancels nothing.
        let crate::input::InputOrigin::Peer { peer_id, .. } = &peer.header.source else {
            return;
        };
        let Ok(responder) = meerkat_core::comms::PeerId::parse(peer_id) else {
            return;
        };

        if let Err(error) = self.dsl_apply(
            mm_dsl::MeerkatMachineInput::PeerResponseRejected {
                corr_id: corr_id.into(),
                responder: mm_dsl::PeerId(responder.to_string()),
            },
            "PeerResponseRejected(invalid peer terminal observation)",
        ) {
            tracing::debug!(
                request_id,
                detail,
                error = ?error,
                "generated peer response rejection did not match pending request"
            );
        }
    }

    fn resolve_idempotency(
        &mut self,
        input_id: &InputId,
        idempotency_key: Option<String>,
    ) -> Result<Option<InputId>, RuntimeDriverError> {
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::ResolveAdmissionIdempotency {
                input_id: Self::dsl_key(input_id),
                idempotency_key,
            },
            "ResolveAdmissionIdempotency",
        )?;
        Self::resolved_idempotency_from_machine_effects(input_id, effects)
    }

    /// Refuse an existing-only admission of `input` unless an input was
    /// admitted earlier under its idempotency key. The lookup is the
    /// read-only preview of the machine's idempotency resolution, so a
    /// refusal changes nothing.
    pub(crate) fn require_existing_admission(
        &self,
        input: &Input,
    ) -> Result<(), RuntimeDriverError> {
        let Some(key) = crate::input_authority::qualified_idempotency_key(input)? else {
            return Err(crate::accept::no_existing_admission(input));
        };
        match self.preview_idempotency(input.id(), Some(key.to_string()))? {
            Some(_) => Ok(()),
            None => Err(crate::accept::no_existing_admission(input)),
        }
    }

    fn preview_idempotency(
        &self,
        input_id: &InputId,
        idempotency_key: Option<String>,
    ) -> Result<Option<InputId>, RuntimeDriverError> {
        let effects = self.dsl_preview(
            mm_dsl::MeerkatMachineInput::ResolveAdmissionIdempotency {
                input_id: Self::dsl_key(input_id),
                idempotency_key,
            },
            "ResolveAdmissionIdempotency(preview)",
        )?;
        Self::resolved_idempotency_from_machine_effects(input_id, effects)
    }

    pub(crate) fn register_accepted_idempotency(
        &mut self,
        input_id: &InputId,
        idempotency_key: Option<&IdempotencyKey>,
    ) -> Result<(), RuntimeDriverError> {
        let Some(idempotency_key) = idempotency_key else {
            return Ok(());
        };
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RegisterAcceptedIdempotency {
                input_id: Self::dsl_key(input_id),
                idempotency_key: idempotency_key.to_string(),
            },
            "RegisterAcceptedIdempotency",
        )
    }

    fn resolved_admission_from_machine_effects(
        &self,
        input: &Input,
        authority: MachineAdmissionAuthority,
        effects: Vec<mm_dsl::MeerkatMachineEffect>,
        mint_execution_capability: bool,
    ) -> Result<ResolvedAdmission, RuntimeDriverError> {
        let Some(effect) = effects.into_iter().find_map(|effect| match effect {
            mm_dsl::MeerkatMachineEffect::AdmissionResolved {
                input_id,
                policy_version,
                policy_apply_mode,
                policy_wake_mode,
                policy_queue_mode,
                policy_consume_point,
                policy_drain_policy,
                policy_routing_disposition,
                lane,
                plan,
                queue_action,
                existing_action,
                existing_input_id,
                requires_active_pre_admission,
                runtime_boundary,
                runtime_execution_kind,
                runtime_peer_response_terminal_apply_intent,
                record_transcript,
                request_immediate_processing,
                interrupt_yielding,
                wake_if_idle,
                execution_handling_mode,
                live_interrupt_required,
                live_boundary_delivery,
            } => Some((
                input_id,
                policy_version,
                policy_apply_mode,
                policy_wake_mode,
                policy_queue_mode,
                policy_consume_point,
                policy_drain_policy,
                policy_routing_disposition,
                lane,
                plan,
                queue_action,
                existing_action,
                existing_input_id,
                requires_active_pre_admission,
                runtime_boundary,
                runtime_execution_kind,
                runtime_peer_response_terminal_apply_intent,
                record_transcript,
                request_immediate_processing,
                interrupt_yielding,
                wake_if_idle,
                execution_handling_mode,
                live_interrupt_required,
                live_boundary_delivery,
            )),
            _ => None,
        }) else {
            return Err(RuntimeDriverError::Internal(
                "ResolveAdmissionPlan emitted no AdmissionResolved effect".into(),
            ));
        };

        let (
            input_id,
            policy_version,
            policy_apply_mode,
            policy_wake_mode,
            policy_queue_mode,
            policy_consume_point,
            policy_drain_policy,
            policy_routing_disposition,
            lane,
            plan,
            queue_action,
            existing_action,
            existing_input_id,
            requires_active_pre_admission,
            runtime_boundary,
            runtime_execution_kind,
            runtime_peer_response_terminal_apply_intent,
            record_transcript,
            request_immediate_processing,
            interrupt_yielding,
            wake_if_idle,
            execution_handling_mode,
            live_interrupt_required,
            live_boundary_delivery,
        ) = effect;

        if input_id != authority.input_id() {
            return Err(RuntimeDriverError::Internal(format!(
                "ResolveAdmissionPlan returned input id '{input_id}' for '{}'",
                authority.input_id()
            )));
        }

        let policy = PolicyDecision {
            apply_mode: policy_apply_mode.into(),
            wake_mode: policy_wake_mode.into(),
            queue_mode: policy_queue_mode.into(),
            consume_point: policy_consume_point.into(),
            drain_policy: policy_drain_policy.into(),
            routing_disposition: policy_routing_disposition.into(),
            record_transcript,
            emit_operator_content: record_transcript,
            policy_version: PolicyVersion(policy_version),
        };
        let runtime_semantics = RuntimeInputSemantics {
            boundary: runtime_boundary.into(),
            execution_kind: runtime_execution_kind.into(),
            // #24: the machine emits the idle-steer normalization directly as a
            // typed `Option<InputLane>`; project to `HandlingMode` via the
            // existing lane mapping. The shell normalizer is deleted.
            execution_handling_mode: execution_handling_mode
                .map(Self::handling_mode_from_admission_lane),
            peer_response_terminal_apply_intent: runtime_peer_response_terminal_apply_intent
                .map(Into::into),
            live_interrupt_required,
            live_boundary_delivery: live_boundary_delivery.map(Into::into),
        };
        let handling_mode = Self::handling_mode_from_admission_lane(lane);
        let admission_plan = Self::admission_plan_from_machine_effect(
            plan,
            queue_action,
            lane,
            existing_action,
            existing_input_id,
        )?;

        Ok(ResolvedAdmission::from_machine_resolution(
            policy,
            handling_mode,
            runtime_semantics,
            crate::input::runtime_input_projection(input),
            admission_plan,
            CoarseAdmissionFlags {
                request_immediate_processing,
                interrupt_yielding,
                wake_if_idle,
            },
            requires_active_pre_admission,
            authority,
            mint_execution_capability.then_some((input_id, lane, plan)),
        ))
    }

    fn resolve_admission_with_wake_policy(
        &self,
        input: &Input,
        without_wake: bool,
        active_turn_boundary_available: bool,
    ) -> Result<ResolvedAdmission, RuntimeDriverError> {
        self.authenticate_work(input)?;
        crate::input::refuse_reserved_json_key(input)?;
        crate::input::validated_directed_interaction_id(input)
            .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let existing_superseded_id = self.existing_superseded_input(input).map(|(id, _)| id);
        let authority = MachineAdmissionAuthority::new(
            input.id().to_string(),
            mm_dsl::AdmissionInputKind::from(input.kind()),
            input.handling_mode().map(mm_dsl::InputLane::from),
            mm_dsl::AdmissionContinuationKind::from(input.continuation_kind()),
            crate::input::admission_turn_append_shape(input),
            self.matches_silent_intent_authority(input),
            existing_superseded_id,
            self.runtime_phase_snapshot() == RuntimeState::Running,
            active_turn_boundary_available,
            without_wake,
        )
        .for_starter_job_end(input.is_starter_job_end())
        .with_authority_binding(crate::input_authority::generated_binding(input)?);
        let effects = self.dsl_preview(
            Self::resolve_admission_plan_input(&authority),
            "ResolveAdmissionPlan",
        )?;
        self.resolved_admission_from_machine_effects(input, authority, effects, false)
    }

    pub(crate) fn resolve_admission(
        &self,
        input: &Input,
    ) -> Result<ResolvedAdmission, RuntimeDriverError> {
        self.resolve_admission_with_wake_policy(input, false, false)
    }

    /// Reserve a job-end turn that the retained-work carrier delivers
    /// (`ReserveStarterJobEndedTurn`): the machine applies the job-end
    /// continuation arm's bound and refuses while a run is in flight; the
    /// caller, the feed wake, asks only after it found the driver quiescent
    /// (in an earlier hold of the driver's lock). `Some`: the
    /// turn's place is reserved and the end may be handed over; the value
    /// is the reservation's serial, which its settle names (a reservation
    /// left open by a wake that never settled stays counted and can no
    /// longer be settled). `None`: the chain is at its bound and nothing is
    /// handed over. An error: a turn is active (no arm answers); the caller
    /// keeps the completion and asks again.
    pub(crate) fn reserve_starter_job_ended_turn(
        &mut self,
    ) -> Result<Option<u64>, RuntimeDriverError> {
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::ReserveStarterJobEndedTurn {
                runtime_running: self.runtime_phase_snapshot() == RuntimeState::Running,
            },
            "ReserveStarterJobEndedTurn",
        )?;
        effects
            .into_iter()
            .find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::StarterJobEndedTurnReservation {
                    reserved,
                    reservation,
                } => Some(reserved.then_some(reservation)),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(
                    "ReserveStarterJobEndedTurn emitted no StarterJobEndedTurnReservation effect"
                        .into(),
                )
            })
    }

    /// Settle the open reservation of a job-end turn
    /// (`SettleStarterJobEndedTurnReservation`): `reservation` is the serial
    /// its reserve answered, `committed` says whether the wake that
    /// reserved it committed a new delivery. Committed, the place stays
    /// counted; not committed, it is given back. With no reservation open,
    /// or for another serial than the open one's, the machine refuses the
    /// settle.
    pub(crate) fn settle_starter_job_ended_turn_reservation(
        &mut self,
        reservation: u64,
        committed: bool,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::SettleStarterJobEndedTurnReservation {
                reservation,
                committed,
            },
            "SettleStarterJobEndedTurnReservation",
        )
        .map(drop)
    }

    pub(crate) fn resolve_admission_with_active_turn_boundary(
        &self,
        input: &Input,
        active_turn_boundary_available: bool,
    ) -> Result<ResolvedAdmission, RuntimeDriverError> {
        self.resolve_admission_with_wake_policy(input, false, active_turn_boundary_available)
    }

    pub(crate) fn resolve_admission_without_wake_with_active_turn_boundary(
        &self,
        input: &Input,
        active_turn_boundary_available: bool,
    ) -> Result<ResolvedAdmission, RuntimeDriverError> {
        self.resolve_admission_with_wake_policy(input, true, active_turn_boundary_available)
    }

    pub(crate) fn machine_apply_accept_with_completion_signal(
        &mut self,
        input_id: &InputId,
        flags: crate::accept::CoarseAdmissionFlags,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::AcceptWithCompletion {
                input_id: mm_dsl::InputId::from_domain(input_id),
                request_immediate_processing: flags.request_immediate_processing,
                interrupt_yielding: flags.interrupt_yielding,
                wake_if_idle: flags.wake_if_idle,
            },
            "AcceptWithCompletion(RuntimeDriver)",
        )
    }

    pub(crate) fn try_credential_custody(
        &self,
        input: &Input,
    ) -> Result<
        crate::meerkat_machine::credential_custody::NativeCredentialCustody,
        RuntimeDriverError,
    > {
        crate::meerkat_machine::credential_custody::NativeCredentialCustody::try_acquire(
            &self.work_authorization_host,
            input,
        )
    }

    pub(crate) fn authenticate_work_with_credential(
        &self,
        input: &Input,
        custody: &crate::meerkat_machine::credential_custody::NativeCredentialCustody,
    ) -> Result<(), RuntimeDriverError> {
        self.authenticate_work_with_credential_replay(input, custody, None)
    }

    pub(crate) fn authenticate_work_with_credential_replay(
        &self,
        input: &Input,
        custody: &crate::meerkat_machine::credential_custody::NativeCredentialCustody,
        resolved: Option<crate::input_authority::NativeReplayLookup>,
    ) -> Result<(), RuntimeDriverError> {
        self.authenticate_work_with_replay(input, resolved)?;
        custody.validate(&self.work_authorization_host, input)
    }

    /// A persistent owner's durable store also holds idempotency: the live
    /// lookup alone cannot rule out a retained replay.
    pub(crate) fn set_durable_replay_authority(&mut self) {
        self.durable_replay_authority = true;
    }

    #[cfg(test)]
    pub(crate) async fn accept_resolved_input(
        &mut self,
        input: Input,
        resolved: crate::accept::ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        let custody = self.try_credential_custody(&input)?;
        self.accept_resolved_input_with_credential(input, resolved, &custody)
    }

    pub(crate) fn accept_resolved_input_with_credential(
        &mut self,
        input: Input,
        resolved: crate::accept::ResolvedAdmission,
        custody: &crate::meerkat_machine::credential_custody::NativeCredentialCustody,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.authenticate_work_with_credential(&input, custody)?;
        self.accept_authenticated_resolved_input(input, resolved)
    }

    /// Same-owner continuation of the immediately preceding authentication.
    /// The persistent caller retains driver and exact credential custody and
    /// performs no await or external effect between that check and this apply.
    pub(super) fn accept_authenticated_resolved_input(
        &mut self,
        input: Input,
        resolved: crate::accept::ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        let runtime_phase = self.runtime_phase_snapshot();
        let lifecycle_facts = crate::meerkat_machine::classify_runtime_lifecycle_state(
            runtime_phase,
        )
        .map_err(|err| {
            RuntimeDriverError::Internal(format!(
                "generated runtime lifecycle admission classification failed: {err}"
            ))
        })?;
        if !lifecycle_facts.can_accept_input() {
            return match lifecycle_facts.ingress_admission {
                mm_dsl::RuntimeIngressAdmission::Destroyed => Err(RuntimeDriverError::Destroyed),
                mm_dsl::RuntimeIngressAdmission::Open
                | mm_dsl::RuntimeIngressAdmission::NotReady => Err(RuntimeDriverError::NotReady {
                    state: runtime_phase,
                }),
            };
        }

        let input_id = input.id().clone();
        let peer_handling_mode_error =
            crate::peer_handling_mode::validate_peer_handling_mode(&input)
                .err()
                .map(|error| error.to_string());
        let peer_response_terminal_structural_error =
            crate::input::validate_peer_response_terminal_fact(&input)
                .err()
                .map(|error| error.to_string());
        let peer_response_terminal_observed_status =
            Self::peer_response_terminal_observed_status(&input);
        let peer_response_terminal_detail = peer_response_terminal_structural_error
            .clone()
            .or_else(|| Self::peer_response_terminal_generated_rejection_detail(&input));
        if let Some(reason) = self.resolve_admission_validation(
            &input_id,
            AdmissionValidationFacts {
                input_kind: input.kind(),
                input_origin: &input.header().source,
                durability: input.header().durability,
                peer_handling_mode_valid: peer_handling_mode_error.is_none(),
                peer_response_terminal_structurally_valid: peer_response_terminal_structural_error
                    .is_none(),
                peer_response_terminal_observed_status,
            },
        )? {
            if matches!(
                reason,
                mm_dsl::AdmissionRejectReasonKind::PeerResponseTerminalInvalid
            ) && let Some(detail) = peer_response_terminal_detail.as_deref()
            {
                self.reject_peer_response_terminal_observation_if_present(&input, detail);
            }
            let reason = Self::reject_reason_from_machine_validation(
                reason,
                input.kind(),
                peer_handling_mode_error.as_deref(),
                peer_response_terminal_detail.as_deref(),
            )?;
            return Ok(AcceptOutcome::Rejected { reason });
        }

        if resolved.authority().input_id() != input_id.to_string() {
            return Err(RuntimeDriverError::Internal(format!(
                "resolved admission authority id '{}' did not match accepted input '{input_id}'",
                resolved.authority().input_id()
            )));
        }

        // An existing-only admission only deduplicates. Decided here, where
        // deduplication is decided, under the driver lock and before any
        // state changes: an input admitted earlier under the same key whose
        // binding an archive released is gone here, never half-seen.
        if resolved.admission_requirement() == crate::accept::AdmissionRequirement::ExistingOnly {
            self.require_existing_admission(&input)?;
        }

        if let Some(existing_id) = self.resolve_idempotency(
            &input_id,
            crate::input_authority::qualified_idempotency_key(&input)?
                .as_ref()
                .map(std::string::ToString::to_string),
        )? {
            let existing = self.stored_input_state(&existing_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated idempotency authority references missing input {existing_id}"
                ))
            })?;
            crate::input_authority::verify_retained_replay(&existing.state, &input)?;
            crate::input_state::PromptReplayIdentity::verify_admission_replay(
                &existing.state,
                &input,
                resolved.operator_notice(),
                resolved.replay_policy(),
            )?;
            tracing::debug!(
                work_id = ?input_id,
                existing_id = ?existing_id,
                "input deduplicated"
            );
            self.emit_event(RuntimeEvent::InputLifecycle(
                InputLifecycleEvent::Deduplicated {
                    input_id: input_id.clone(),
                    existing_id: existing_id.clone(),
                },
            ));
            return Ok(AcceptOutcome::Deduplicated {
                input_id,
                existing_id,
                existing_seed: existing.seed,
            });
        }

        let mut state = InputState::new_accepted(input_id.clone());
        state.durability = Some(input.header().durability);
        state.idempotency_key = crate::input_authority::qualified_idempotency_key(&input)?;
        let admitted = crate::retained_work::admitted_authority(&input)?;
        state.authority_contributors = admitted.contributors;
        state.controller_client = admitted.controller_client;
        state.retained_resume = admitted.retained_resume;
        // The host-supplied requester is a row fact: it outlives the
        // retired payload (see `InputState::requester`).
        state.requester = input.header().requester.clone();
        // The delivery marks of a peer message are a row fact too: the
        // drain took them from the claim it accepted the message under.
        state.message_marks = resolved.peer_message_marks().clone();
        state.prompt_replay_identity = crate::input_state::PromptReplayIdentity::from_admission(
            &input,
            resolved.operator_notice(),
        )?;
        state.external_event_replay_identity =
            crate::input_state::ExternalEventReplayIdentity::from_input(&input)?;
        // What the admission handed the runtime beside the input, kept on
        // the row for the turn that takes it. It is read after the replay
        // decision above, so a duplicate never changes the first row's.
        state.admitted_turn_context = resolved.admitted_turn_context().cloned();
        state.directed_run_started_attribution =
            crate::input_state::DirectedRunStartedAttribution::from_input(&input)
                .map_err(|reason| RuntimeDriverError::ValidationFailed { reason })?;
        let existing_superseded_id = self.existing_superseded_input(&input).map(|(id, _)| id);
        let authority = MachineAdmissionAuthority::new(
            input_id.to_string(),
            mm_dsl::AdmissionInputKind::from(input.kind()),
            input.handling_mode().map(mm_dsl::InputLane::from),
            mm_dsl::AdmissionContinuationKind::from(input.continuation_kind()),
            crate::input::admission_turn_append_shape(&input),
            self.matches_silent_intent_authority(&input),
            existing_superseded_id,
            self.runtime_phase_snapshot() == RuntimeState::Running,
            resolved.authority().active_turn_boundary_available(),
            resolved.authority().without_wake(),
        )
        .for_starter_job_end(input.is_starter_job_end())
        .with_authority_binding(crate::input_authority::generated_binding(&input)?);
        let effects = self.dsl_apply_effects(
            Self::resolve_admission_plan_input(&authority),
            "ResolveAdmissionPlan",
        )?;
        // Whether this admitted input lets the chain of job-end turns start
        // again is the machine's rule: the driver hands it the input's kind
        // and origin as the input carries them, for every admitted input.
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::ResetStarterContinuationChain {
                input_id: Self::dsl_key(&input_id),
                input_kind: mm_dsl::AdmissionInputKind::from(input.kind()),
                input_origin: mm_dsl::AdmissionInputOriginKind::from(&input.header().source),
            },
            "ResetStarterContinuationChain",
        )?;
        self.bind_input_context_target(&input_id, &input)?;
        // The original destination witness, kept on the row for result
        // disclosure after the machine forgets the input.
        let posture = crate::meerkat_machine::scoped_context::scoped_host_posture(
            &self.work_authorization_host,
        );
        state.scoped_destination = self.with_dsl_state(|dsl_state| {
            crate::meerkat_machine::scoped_context::admitted_destination_witness(
                dsl_state,
                &Self::dsl_key(&input_id),
                posture,
            )
        });
        let committed_resolved =
            self.resolved_admission_from_machine_effects(&input, authority, effects, true)?;
        if !resolved.semantically_equivalent_to(&committed_resolved) {
            return Err(RuntimeDriverError::Internal(format!(
                "committed admission resolution diverged from preview: preview={resolved:?}, committed={committed_resolved:?}"
            )));
        }
        let (policy, handling_mode, runtime_semantics, primitive_projection, admission_plan) =
            committed_resolved
                .consume_execution_capability(&input_id)
                .map_err(RuntimeDriverError::Internal)?;

        let content_shape = ContentShape::from_kind(input.kind());
        let is_prompt = matches!(input, Input::Prompt(_));
        match admission_plan {
            AdmissionPlan::ConsumedOnAccept => {
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::QueueAccepted {
                        input_id: Self::dsl_key(&input_id),
                    },
                    "QueueAccepted(consumed_on_accept)",
                )?;
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::ConsumeOnAccept {
                        input_id: Self::dsl_key(&input_id),
                    },
                    "ConsumeOnAccept",
                )?;
                self.register_accepted_idempotency(
                    &input_id,
                    crate::input_authority::qualified_idempotency_key(&input)?.as_ref(),
                )?;
                let terminal_outcome = self.input_terminal_outcome(&input_id).ok_or_else(|| {
                    RuntimeDriverError::Internal(format!(
                        "machine terminal projection missing consume-on-accept outcome for {input_id}"
                    ))
                })?;
                if terminal_outcome != InputTerminalOutcome::Consumed {
                    return Err(RuntimeDriverError::Internal(format!(
                        "machine terminal projection for consume-on-accept {input_id} was {terminal_outcome:?}"
                    )));
                }
                let now = Utc::now();
                // No turn takes an input consumed on accept: its row holds
                // no turn context.
                state.admitted_turn_context = None;
                state.policy = Some(PolicySnapshot {
                    version: policy.policy_version,
                    decision: policy.clone(),
                });
                state.history.push(InputStateHistoryEntry {
                    timestamp: now,
                    from: InputLifecycleState::Accepted,
                    to: InputLifecycleState::Consumed,
                    reason: Some("ConsumeOnAccept (Ignore+OnAccept)".into()),
                });
                state.updated_at = now;
                self.ledger.accept(state);
                self.record_admission_metadata(
                    &input_id,
                    &content_shape,
                    handling_mode,
                    runtime_semantics,
                    primitive_projection,
                    is_prompt,
                    Some(&policy),
                    None,
                    None,
                );
                self.emit_event(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Accepted {
                        input_id: input_id.clone(),
                    },
                ));
                tracing::debug!(work_id = ?input_id, "input consumed on accept");
            }
            AdmissionPlan::Queued {
                persist_and_queue,
                queue_action,
                existing_action,
            } => {
                if persist_and_queue {
                    // An urgent operator notice is stored, and shown, as the
                    // prompt with its notice line first: one stored input,
                    // and every projection of it shows the line.
                    let operator_notice = resolved.operator_notice();
                    let notice_input = operator_notice
                        .map(|_| crate::operator_notice::stored_notice_input(&input));
                    let (queued_input, primitive_projection) = match notice_input.as_ref() {
                        Some(stored) => (stored, crate::input::runtime_input_projection(stored)),
                        None => (&input, primitive_projection),
                    };
                    self.apply_persist_and_queue(
                        &input_id,
                        queued_input,
                        &content_shape,
                        handling_mode,
                        runtime_semantics,
                        primitive_projection,
                        is_prompt,
                        &policy,
                        state,
                        queue_action,
                        existing_action.as_ref(),
                        operator_notice,
                    )?;
                }
            }
        }
        let final_bundle = self.stored_input_state(&input_id).ok_or_else(|| {
            RuntimeDriverError::Internal(format!(
                "accepted input {input_id} missing generated lifecycle seed"
            ))
        })?;
        Ok(AcceptOutcome::Accepted {
            input_id,
            policy,
            state: final_bundle.state,
            seed: final_bundle.seed,
        })
    }

    /// Resolve only the public admission disposition without cloning or
    /// mutating the accumulated runtime state.
    ///
    /// The control plane uses this before staging `AcceptWithCompletion`.
    /// Only the outcome variant and input identities are consumed from an
    /// accepted preview; its state/seed payload is deliberately a provisional
    /// shell image. The committed call returns the exact machine projection.
    pub(crate) fn preview_accept_resolved_input_bounded(
        &self,
        input: &Input,
        resolved: &crate::accept::ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.authenticate_work(input)?;
        let runtime_phase = self.runtime_phase_snapshot();
        let lifecycle_facts = crate::meerkat_machine::classify_runtime_lifecycle_state(
            runtime_phase,
        )
        .map_err(|err| {
            RuntimeDriverError::Internal(format!(
                "generated runtime lifecycle admission classification failed: {err}"
            ))
        })?;
        if !lifecycle_facts.can_accept_input() {
            return match lifecycle_facts.ingress_admission {
                mm_dsl::RuntimeIngressAdmission::Destroyed => Err(RuntimeDriverError::Destroyed),
                mm_dsl::RuntimeIngressAdmission::Open
                | mm_dsl::RuntimeIngressAdmission::NotReady => Err(RuntimeDriverError::NotReady {
                    state: runtime_phase,
                }),
            };
        }

        let input_id = input.id().clone();
        let peer_handling_mode_error =
            crate::peer_handling_mode::validate_peer_handling_mode(input)
                .err()
                .map(|error| error.to_string());
        let peer_response_terminal_structural_error =
            crate::input::validate_peer_response_terminal_fact(input)
                .err()
                .map(|error| error.to_string());
        let peer_response_terminal_observed_status =
            Self::peer_response_terminal_observed_status(input);
        let peer_response_terminal_detail = peer_response_terminal_structural_error
            .clone()
            .or_else(|| Self::peer_response_terminal_generated_rejection_detail(input));
        if let Some(reason) = self.resolve_admission_validation(
            &input_id,
            AdmissionValidationFacts {
                input_kind: input.kind(),
                input_origin: &input.header().source,
                durability: input.header().durability,
                peer_handling_mode_valid: peer_handling_mode_error.is_none(),
                peer_response_terminal_structurally_valid: peer_response_terminal_structural_error
                    .is_none(),
                peer_response_terminal_observed_status,
            },
        )? {
            return Ok(AcceptOutcome::Rejected {
                reason: Self::reject_reason_from_machine_validation(
                    reason,
                    input.kind(),
                    peer_handling_mode_error.as_deref(),
                    peer_response_terminal_detail.as_deref(),
                )?,
            });
        }

        if resolved.authority().input_id() != input_id.to_string() {
            return Err(RuntimeDriverError::Internal(format!(
                "resolved admission authority id '{}' did not match previewed input '{input_id}'",
                resolved.authority().input_id()
            )));
        }

        if let Some(existing_id) = self.preview_idempotency(
            &input_id,
            crate::input_authority::qualified_idempotency_key(input)?
                .as_ref()
                .map(std::string::ToString::to_string),
        )? {
            let existing = self.stored_input_state(&existing_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated idempotency authority references missing input {existing_id}"
                ))
            })?;
            crate::input_authority::verify_retained_replay(&existing.state, input)?;
            crate::input_state::PromptReplayIdentity::verify_admission_replay(
                &existing.state,
                input,
                resolved.operator_notice(),
                resolved.replay_policy(),
            )?;
            return Ok(AcceptOutcome::Deduplicated {
                input_id,
                existing_id,
                existing_seed: existing.seed,
            });
        }

        let existing_superseded_id = self.existing_superseded_input(input).map(|(id, _)| id);
        let authority = MachineAdmissionAuthority::new(
            input_id.to_string(),
            mm_dsl::AdmissionInputKind::from(input.kind()),
            input.handling_mode().map(mm_dsl::InputLane::from),
            mm_dsl::AdmissionContinuationKind::from(input.continuation_kind()),
            crate::input::admission_turn_append_shape(input),
            self.matches_silent_intent_authority(input),
            existing_superseded_id,
            self.runtime_phase_snapshot() == RuntimeState::Running,
            resolved.authority().active_turn_boundary_available(),
            resolved.authority().without_wake(),
        )
        .for_starter_job_end(input.is_starter_job_end())
        .with_authority_binding(crate::input_authority::generated_binding(input)?);
        let effects = self.dsl_preview(
            Self::resolve_admission_plan_input(&authority),
            "ResolveAdmissionPlan(accept preview)",
        )?;
        let previewed =
            self.resolved_admission_from_machine_effects(input, authority, effects, false)?;
        if !resolved.semantically_equivalent_to(&previewed) {
            return Err(RuntimeDriverError::Internal(format!(
                "admission preview diverged from caller resolution: caller={resolved:?}, preview={previewed:?}"
            )));
        }

        let mut state = InputState::new_accepted(input_id.clone());
        state.durability = Some(input.header().durability);
        state.idempotency_key = crate::input_authority::qualified_idempotency_key(input)?;
        let admitted = crate::retained_work::admitted_authority(input)?;
        state.authority_contributors = admitted.contributors;
        state.controller_client = admitted.controller_client;
        state.retained_resume = admitted.retained_resume;
        // The host-supplied requester is a row fact: it outlives the
        // retired payload (see `InputState::requester`).
        state.requester = input.header().requester.clone();
        // The delivery marks of a peer message are a row fact too: the
        // drain took them from the claim it accepted the message under.
        state.message_marks = resolved.peer_message_marks().clone();
        state.policy = Some(PolicySnapshot {
            version: resolved.policy().policy_version,
            decision: resolved.policy().clone(),
        });
        Ok(AcceptOutcome::Accepted {
            input_id,
            policy: resolved.policy().clone(),
            state,
            seed: InputStateSeed::new_accepted(),
        })
    }

    pub(crate) async fn preview_accept_resolved_input(
        &self,
        input: Input,
        resolved: &crate::accept::ResolvedAdmission,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.preview_accept_resolved_input_bounded(&input, resolved)
    }

    pub fn abandon_all_non_terminal(
        &mut self,
        reason: InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        let non_terminal_ids: Vec<InputId> = self
            .ledger
            .iter()
            .filter_map(|(id, _)| {
                if self.input_is_non_terminal_by_authority(id) {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect();
        self.abandon_non_terminal_inputs(&non_terminal_ids, &reason)
    }

    /// Abandon each of `non_terminal_ids` with `reason` through the generated
    /// `AbandonInput`.
    fn abandon_non_terminal_inputs(
        &mut self,
        non_terminal_ids: &[InputId],
        reason: &InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        let dsl_reason = mm_dsl::InputAbandonReason::from(reason);
        let mut count = 0;
        for id in non_terminal_ids {
            let key = Self::dsl_key(id);
            let attempt_count = u64::from(self.input_attempt_count(id));
            let from_phase = self.input_phase(id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated input lifecycle phase missing before abandoning input {id}"
                ))
            })?;
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::AbandonInput {
                    input_id: key.clone(),
                    reason: dsl_reason,
                    attempt_count,
                },
                "AbandonInput",
            )?;

            self.sync_terminal_projection_from_machine(
                id,
                from_phase,
                InputLifecycleState::Abandoned,
                "Abandon",
            )?;
            count += 1;
            self.events
                .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Abandoned {
                        input_id: id.clone(),
                        reason: reason.clone(),
                    },
                )));
        }
        // Every sweep of the runtime's inputs (a retire's, a destroy's, a
        // stop's, a reset's) ends here, whether or not it found an input.
        self.report_session_end_for_marked_peer_inputs(reason);
        Ok(count)
    }

    /// The peer interaction a peer request's or plain peer message's input
    /// answers for: the id its sender's envelope carries, which the comms
    /// bridge stamps on the input's header and under which the machine
    /// records the request's requester or the message's sender; the
    /// canonical id of the peer the input came from, as the bridge stamped
    /// it on the input's origin; and whether the input is a request.
    /// `None` for every other input, a peer response or lifecycle notice
    /// included, and for a peer input whose origin names no peer.
    fn peer_input_interaction(&self, input_id: &InputId) -> Option<PeerInputInteraction> {
        let Input::Peer(peer) = self.ledger.get(input_id)?.persisted_input.as_ref()? else {
            return None;
        };
        let is_request = match peer.convention.as_ref() {
            None | Some(crate::input::PeerConvention::Message) => false,
            Some(crate::input::PeerConvention::Request { .. }) => true,
            Some(_) => return None,
        };
        let crate::input::InputOrigin::Peer { peer_id, .. } = &peer.header.source else {
            return None;
        };
        let correlation = peer.header.correlation_id.as_ref()?;
        Some(PeerInputInteraction {
            corr_id: mm_dsl::PeerCorrelationId::from(correlation.0),
            sender: mm_dsl::PeerId(peer_id.clone()),
            is_request,
        })
    }

    /// Tell the machine that the input of a peer request or plain peer
    /// message ended (it was abandoned, consumed, superseded or coalesced),
    /// in the same critical section as that end: which input, the peer it
    /// came from and its kind. The driver names
    /// the input and decides nothing, and it hands the machine no phase,
    /// attempt count or reason: the machine holds all three for the input
    /// (the abandoning transition recorded the phase it abandoned from) and
    /// decides from them whether an answer is owed, to whom and for which
    /// of the two ends, or whether the record stands marked because the
    /// session can still act on the input (`PeerInputEnded`). An owed answer
    /// is held (`peer_end_answers_owed`) until the comms drain claims and
    /// sends it.
    ///
    /// The end itself never fails for this. A report that enables no arm
    /// changes nothing and owes no answer: the machine holds no record of
    /// that peer and kind under the id (a request already replied to, a
    /// request whose input a run finished with, a message recorded by no
    /// one, an input another peer sent under an id that is not its own).
    fn report_peer_input_end(&mut self, input_id: &InputId) {
        let Some(PeerInputInteraction {
            corr_id,
            sender,
            is_request,
        }) = self.peer_input_interaction(input_id)
        else {
            return;
        };
        if let Err(error) = self.dsl_apply(
            mm_dsl::MeerkatMachineInput::PeerInputEnded {
                corr_id,
                sender,
                is_request,
                input_id: Self::dsl_key(input_id),
            },
            "PeerInputEnded",
        ) {
            tracing::debug!(
                %input_id,
                %error,
                "the machine recorded nothing for the end of a peer input; its sender is owed no answer"
            );
        }
    }

    /// Tell the machine, for every record it holds marked (an input
    /// abandoned with its effect in the session's history while the session
    /// lived on), that the runtime has now swept its inputs or retired for
    /// `reason`. The driver lists the marks and passes the reason of its own
    /// sweep; the machine decides (`PeerMarkedInputSessionEnded`): under a
    /// reason by which the session cannot act any more the marked record
    /// becomes the owed unfinished answer, under any other the mark stands.
    /// A report that enables no arm changes nothing.
    fn report_session_end_for_marked_peer_inputs(&mut self, reason: &InputAbandonReason) {
        let marked: Vec<mm_dsl::PeerCorrelationId> = self
            .with_dsl_state(|state| state.peer_inputs_ended_in_history.iter().cloned().collect());
        for corr_id in marked {
            if let Err(error) = self.dsl_apply(
                mm_dsl::MeerkatMachineInput::PeerMarkedInputSessionEnded {
                    corr_id,
                    reason: mm_dsl::InputAbandonReason::from(reason),
                },
                "PeerMarkedInputSessionEnded",
            ) {
                tracing::debug!(
                    ?reason,
                    %error,
                    "the machine kept a marked peer record at a sweep; nothing is owed for it yet"
                );
            }
        }
    }

    pub(crate) fn abandon_staged_inputs(
        &mut self,
        input_ids: &[InputId],
        reason: InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        let dsl_reason = mm_dsl::InputAbandonReason::from(&reason);
        let mut count = 0;
        for input_id in input_ids {
            if self.input_phase(input_id) != Some(InputLifecycleState::Staged) {
                continue;
            }
            let from_phase =
                self.input_phase_required(input_id, "before abandoning staged input")?;
            let attempt_count = u64::from(self.input_attempt_count(input_id));
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::AbandonInput {
                    input_id: Self::dsl_key(input_id),
                    reason: dsl_reason,
                    attempt_count,
                },
                // Every caller of this helper abandons inputs still owned by a
                // staged run; the reason says which kind of abandonment it is.
                // Naming a cancellation here would misdescribe the callers that
                // are not one.
                "AbandonInput(StagedRun)",
            )?;

            self.sync_terminal_projection_from_machine(
                input_id,
                from_phase,
                InputLifecycleState::Abandoned,
                "Abandon",
            )?;
            count += 1;
            self.events
                .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Abandoned {
                        input_id: input_id.clone(),
                        reason: reason.clone(),
                    },
                )));
        }

        Ok(count)
    }

    /// Atomically abandon one exact queued input. Staged/applied work is not
    /// touched here because its run owns cancellation; callers use the
    /// run-fenced interrupt path for those phases.
    ///
    /// The machine decides (`AbandonQueuedInput`, guarded on the input being
    /// queued): `true` only for its abandoning arm. An input a run holds, a
    /// terminal one and one the machine does not hold answer `false` with
    /// nothing changed.
    pub(crate) fn abandon_queued_input(
        &mut self,
        input_id: &InputId,
        reason: InputAbandonReason,
    ) -> Result<bool, RuntimeDriverError> {
        Ok(matches!(
            self.resolve_queued_input_abandon(input_id, reason)?,
            QueuedInputAbandon::Abandoned { .. }
        ))
    }

    /// Apply the machine's `AbandonQueuedInput` for `input_id` and realize
    /// its answer: for the abandoning arm the terminal projection and the
    /// abandoned lifecycle event; nothing for the other arms.
    pub(crate) fn resolve_queued_input_abandon(
        &mut self,
        input_id: &InputId,
        reason: InputAbandonReason,
    ) -> Result<QueuedInputAbandon, RuntimeDriverError> {
        let from_phase = self.input_phase(input_id);
        let effects = self.dsl_apply_effects(
            mm_dsl::MeerkatMachineInput::AbandonQueuedInput {
                input_id: Self::dsl_key(input_id),
                reason: mm_dsl::InputAbandonReason::from(&reason),
            },
            "AbandonQueuedInput",
        )?;
        let answer = self.queued_input_abandon_answer(input_id, &effects)?;
        if let QueuedInputAbandon::Abandoned { .. } = answer {
            let from_phase = from_phase.ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated input lifecycle phase missing before the queued abandon of input {input_id}"
                ))
            })?;
            self.sync_terminal_projection_from_machine(
                input_id,
                from_phase,
                InputLifecycleState::Abandoned,
                "TrackedCancel",
            )?;
            self.events
                .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Abandoned {
                        input_id: input_id.clone(),
                        reason,
                    },
                )));
        }
        Ok(answer)
    }

    /// What the machine's `AbandonQueuedInput` would answer for `input_id`,
    /// asked on a fork of the authority: nothing changes. A caller that
    /// holds this driver from the preview to the apply gets the same arm
    /// from both, and may stage what only the abandoning arm needs (the
    /// input's terminal receipt) in between.
    ///
    /// The fork copies the whole machine state. That is fine for one input
    /// per call; a path that abandons many inputs should not preview each.
    pub(crate) fn preview_queued_input_abandon(
        &self,
        input_id: &InputId,
        reason: InputAbandonReason,
    ) -> Result<QueuedInputAbandon, RuntimeDriverError> {
        let effects = self.dsl_preview(
            mm_dsl::MeerkatMachineInput::AbandonQueuedInput {
                input_id: Self::dsl_key(input_id),
                reason: mm_dsl::InputAbandonReason::from(&reason),
            },
            "AbandonQueuedInput(preview)",
        )?;
        self.queued_input_abandon_answer(input_id, &effects)
    }

    /// Read the machine's `QueuedInputAbandonResolved` for `input_id` out of
    /// the effects of one `AbandonQueuedInput`. The attempt count of the
    /// abandoning arm is the machine's own (`input_attempt_counts`, which
    /// the transition records as the abandon's and does not change).
    fn queued_input_abandon_answer(
        &self,
        input_id: &InputId,
        effects: &[mm_dsl::MeerkatMachineEffect],
    ) -> Result<QueuedInputAbandon, RuntimeDriverError> {
        let key = Self::dsl_key(input_id);
        let (disposition, phase) = effects
            .iter()
            .find_map(|effect| match effect {
                mm_dsl::MeerkatMachineEffect::QueuedInputAbandonResolved {
                    input_id,
                    disposition,
                    phase,
                } if *input_id == key => Some((*disposition, *phase)),
                _ => None,
            })
            .ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "AbandonQueuedInput committed without QueuedInputAbandonResolved for input {input_id}"
                ))
            })?;
        let held_phase = || {
            phase.map(Self::input_phase_to_lifecycle).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "QueuedInputAbandonResolved({disposition:?}) carries no phase for input {input_id}"
                ))
            })
        };
        Ok(match disposition {
            mm_dsl::QueuedInputAbandonDisposition::Abandoned => QueuedInputAbandon::Abandoned {
                attempt_count: self.input_attempt_count(input_id),
            },
            mm_dsl::QueuedInputAbandonDisposition::NotQueued => QueuedInputAbandon::NotQueued {
                phase: held_phase()?,
            },
            mm_dsl::QueuedInputAbandonDisposition::AlreadyTerminal => {
                QueuedInputAbandon::AlreadyTerminal {
                    phase: held_phase()?,
                }
            }
            mm_dsl::QueuedInputAbandonDisposition::Untracked => QueuedInputAbandon::Untracked,
        })
    }

    /// Mark `run_id` resumable (`MarkRunResumable`). False, with nothing
    /// changed, when the machine refuses it: no Initializing, Idle or
    /// Attached phase, a current run, or another run already marked.
    pub(crate) fn mark_run_resumable(&mut self, run_id: &RunId) -> bool {
        let marked = self
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::MarkRunResumable {
                    run_id: mm_dsl::RunId::from_domain(run_id),
                },
                "MarkRunResumable",
            )
            .is_ok();
        if marked {
            self.note_resumable_mark(run_id);
        }
        marked
    }

    /// Record that this registration's input recovery discarded `input_id`,
    /// an input the stored cursor of the run it marked resumable (`run_id`)
    /// names (`RecordRecoveryDiscardedCursorInput`). False, with nothing
    /// changed, when the machine refuses it: a run it has not marked, or an
    /// input it tracks. The recovery drive then reads the cursor as naming
    /// an input that is not bound, and the run is committed as interrupted.
    pub(crate) fn record_recovery_discarded_cursor_input(
        &mut self,
        run_id: &RunId,
        input_id: &InputId,
    ) -> bool {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::RecordRecoveryDiscardedCursorInput {
                run_id: mm_dsl::RunId::from_domain(run_id),
                input_id: Self::dsl_key(input_id),
            },
            "RecordRecoveryDiscardedCursorInput",
        )
        .is_ok()
    }

    /// The machine has just marked `run_id` resumable in this registration
    /// (see `resumable_mark_clock`). A run the stamp already names keeps its
    /// stamp: a mark restored after a reset or a destroy that failed is the
    /// mark the run had all along. Any other run waits from now.
    pub(crate) fn note_resumable_mark(&mut self, run_id: &RunId) {
        if self
            .resumable_mark_clock
            .as_ref()
            .is_some_and(|(marked, _)| marked == run_id)
        {
            return;
        }
        self.restamp_resumable_mark(run_id);
    }

    /// The machine has just marked `run_id` resumable by suspending it while
    /// it ran: it waits from now, whatever an earlier mark of it stamped.
    pub(crate) fn restamp_resumable_mark(&mut self, run_id: &RunId) {
        self.resumable_mark_clock =
            Some((run_id.clone(), meerkat_core::time_compat::Instant::now()));
    }

    /// How long this registration has marked `run_id` resumable at `now`, by
    /// the stamp taken when its mark was applied. `None` for a run the stamp
    /// does not name: not stamped is not zero. The caller reads the
    /// machine's mark first.
    pub(crate) fn resumable_mark_elapsed(
        &self,
        run_id: &RunId,
        now: meerkat_core::time_compat::Instant,
    ) -> Option<std::time::Duration> {
        self.resumable_mark_clock
            .as_ref()
            .filter(|(marked, _)| marked == run_id)
            .map(|(_, at)| now.saturating_duration_since(*at))
    }

    /// The inputs `run_id` still holds: associated with it and Staged,
    /// Applied or AppliedPendingConsumption, with their phases, in admission
    /// order.
    fn resumable_run_kept_inputs(&self, run_id: &RunId) -> Vec<(InputId, InputLifecycleState)> {
        let run = mm_dsl::RunId::from_domain(run_id);
        let mut kept: Vec<(u64, String, InputId, InputLifecycleState)> =
            self.with_dsl_state(|state| {
                self.admission_order
                    .iter()
                    .filter_map(|input_id| {
                        let key = Self::dsl_key(input_id);
                        if state.input_run_associations.get(&key) != Some(&run) {
                            return None;
                        }
                        let phase =
                            Self::input_phase_to_lifecycle(state.input_phases.get(&key).copied()?);
                        matches!(
                            phase,
                            InputLifecycleState::Staged
                                | InputLifecycleState::Applied
                                | InputLifecycleState::AppliedPendingConsumption
                        )
                        .then(|| {
                            let seq = state
                                .input_admission_seq
                                .get(&key)
                                .copied()
                                .unwrap_or(u64::MAX);
                            (seq, key, input_id.clone(), phase)
                        })
                    })
                    .collect()
            });
        kept.sort_by(|(left_seq, left_key, ..), (right_seq, right_key, ..)| {
            left_seq
                .cmp(right_seq)
                .then_with(|| left_key.cmp(right_key))
        });
        kept.into_iter()
            .map(|(_, _, input_id, phase)| (input_id, phase))
            .collect()
    }

    /// Release the resumable run `run_id` to ordinary requeue
    /// (`ReleaseResumableRun`): every input it still holds returns to Queued
    /// in its recovery lane, a Staged one through `RollbackStaged` and an
    /// Applied or AppliedPendingConsumption one through
    /// `ReplayAppliedRunContributor`. Returns the requeued inputs.
    ///
    /// Requeueing an applied input cannot run an input whose boundary
    /// committed: a run is resumable only while the store holds a provisional
    /// tail whose cursor names it and whose bound inputs are all still bound,
    /// and a boundary commit drops the provisional tail in the same
    /// transaction that consumes the inputs (HeadCanonical:
    /// `store/sqlite.rs` around line 6066; WholeBlob:
    /// `promote_whole_blob_provisional_in_txn`; the SPI runtime store keeps
    /// both in one batch). Callers release only while the durable rows are
    /// unchanged since registration (recovery held or refused the tail, or
    /// no recovery ran); after a recovery commit the registration is stale
    /// and takes the durability-reload path instead.
    pub(crate) fn release_resumable_run_inputs(
        &mut self,
        run_id: &RunId,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        let dsl_run_id = mm_dsl::RunId::from_domain(run_id);
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::ReleaseResumableRun {
                run_id: dsl_run_id.clone(),
            },
            "ReleaseResumableRun",
        )?;
        let kept = self.resumable_run_kept_inputs(run_id);
        let mut requeued = Vec::with_capacity(kept.len());
        for (input_id, from) in kept {
            let lane = self.input_recovery_lane(&input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated recovery lane missing for released resumable input '{input_id}'"
                ))
            })?;
            if from == InputLifecycleState::Staged {
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::RollbackStaged {
                        input_id: Self::dsl_key(&input_id),
                        lane: mm_dsl::InputLane::from(lane),
                    },
                    "RollbackStaged(ReleaseResumableRun)",
                )?;
            } else {
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::ReplayAppliedRunContributor {
                        input_id: Self::dsl_key(&input_id),
                        run_id: dsl_run_id.clone(),
                        lane: mm_dsl::InputLane::from(lane),
                    },
                    "ReplayAppliedRunContributor(ReleaseResumableRun)",
                )?;
            }
            let now = Utc::now();
            if let Some(state) = self.ledger.get_mut(&input_id) {
                state.history.push(InputStateHistoryEntry {
                    timestamp: now,
                    from,
                    to: InputLifecycleState::Queued,
                    reason: Some("ReleaseResumableRun".into()),
                });
                state.updated_at = now;
            }
            requeued.push(input_id);
        }
        // A kept input (a resume of retained work, or governed work admitted
        // under its own association) still without its controller client
        // returns to its lane held again (the release dropped its hold with
        // the run's): the runtime loop asks its host at its next ask, and no
        // batch selects it before. A hold the machine refuses fails the
        // release, which its caller rolls back (a persistent driver with
        // durability health requires a reload from the store instead), so no
        // such input is ever requeued unheld.
        let held_at = meerkat_core::time_compat::Instant::now();
        for input_id in &requeued {
            if self.kept_input_waits_unstaged(input_id) {
                self.hold_input_controller(input_id, held_at)
                    .map_err(|error| {
                        RuntimeDriverError::Internal(format!(
                            "released kept input '{input_id}' could not be held for its \
                             controller: {error}"
                        ))
                    })?;
            }
        }
        Ok(requeued)
    }

    /// End the resumable run `run_id` without resuming it and without
    /// touching its inputs (`SettleResumableRun`): the mark is cleared and
    /// the run is recorded terminal. For retire, destroy and reset, whose own
    /// sweeps terminalize the inputs with their receipts.
    pub(crate) fn end_resumable_run(
        &mut self,
        run_id: &RunId,
        reason: &InputAbandonReason,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::SettleResumableRun {
                run_id: mm_dsl::RunId::from_domain(run_id),
                reason: mm_dsl::InputAbandonReason::from(reason),
            },
            "SettleResumableRun",
        )
    }

    /// Settle the resumable run `run_id` (`SettleResumableRun`) and abandon
    /// every input it still holds with `reason`, without a receipt. Only the
    /// reasons the input reader accepts without a receipt are allowed:
    /// `ResumeRefused`, `Cancelled` and `RequeueExpired`; use
    /// [`Self::end_resumable_run`] where the caller's own sweep terminalizes
    /// the inputs. Returns the abandoned inputs.
    pub(crate) fn settle_resumable_run_inputs(
        &mut self,
        run_id: &RunId,
        reason: InputAbandonReason,
    ) -> Result<Vec<InputId>, RuntimeDriverError> {
        if !matches!(
            reason,
            InputAbandonReason::ResumeRefused
                | InputAbandonReason::Cancelled
                | InputAbandonReason::RequeueExpired
        ) {
            return Err(RuntimeDriverError::Internal(format!(
                "a resumable run settles its inputs without a receipt only as ResumeRefused, \
                 Cancelled or RequeueExpired, not {reason:?}"
            )));
        }
        self.end_resumable_run(run_id, &reason)?;
        let kept = self.resumable_run_kept_inputs(run_id);
        let mut abandoned = Vec::with_capacity(kept.len());
        for (input_id, from) in kept {
            let attempt_count = u64::from(self.input_attempt_count(&input_id));
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::AbandonInput {
                    input_id: Self::dsl_key(&input_id),
                    reason: mm_dsl::InputAbandonReason::from(&reason),
                    attempt_count,
                },
                "AbandonInput(SettleResumableRun)",
            )?;
            self.sync_terminal_projection_from_machine(
                &input_id,
                from,
                InputLifecycleState::Abandoned,
                "SettleResumableRun",
            )?;
            self.events
                .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Abandoned {
                        input_id: input_id.clone(),
                        reason: reason.clone(),
                    },
                )));
            abandoned.push(input_id);
        }
        Ok(abandoned)
    }

    pub(crate) fn abandon_pending_inputs(
        &mut self,
        reason: InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        let abandoned = self.abandon_all_non_terminal(reason)?;
        self.post_admission_signal = PostAdmissionSignal::None;
        Ok(abandoned)
    }

    /// The inputs the ended resumable run `run_id` still holds (staged for
    /// it, or applied by one of its committed rounds), in admission order.
    /// Nothing finishes them: the run does not resume past the retire that
    /// ended it, and a retired drain runs only queued inputs.
    pub(crate) fn ended_resumable_run_kept_inputs(&self, run_id: &RunId) -> Vec<InputId> {
        self.resumable_run_kept_inputs(run_id)
            .into_iter()
            .map(|(input_id, _)| input_id)
            .collect()
    }

    /// Abandon exactly `input_ids` with `reason` through the generated
    /// `AbandonInput`. The caller stages any receipt the reason needs.
    pub(crate) fn abandon_inputs(
        &mut self,
        input_ids: &[InputId],
        reason: InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        self.abandon_non_terminal_inputs(input_ids, &reason)
    }

    /// Machine-owned realization for a validated run-completion transition.
    ///
    /// Delegates to `consume_inputs`, which drives the DSL `ConsumeInput`
    /// transition and mirrors the `Consumed` phase on each contributor's
    /// shell `InputState`.
    pub(crate) fn machine_realize_run_completed(
        &mut self,
        run_id: &RunId,
        consumed_input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        self.consume_inputs(consumed_input_ids, run_id)
    }

    /// Machine-owned realization for a validated failed-run replay plan.
    pub(crate) fn machine_realize_run_failed(
        &mut self,
        run_id: &RunId,
        contributing_input_ids: &[InputId],
        replay_plan: &ReplayQueuedContributorsPlan,
        contributor_disposition: crate::meerkat_machine::driver::FailedRunContributorDisposition,
    ) -> Result<(), RuntimeDriverError> {
        use crate::meerkat_machine::driver::FailedRunContributorDisposition;
        match contributor_disposition {
            FailedRunContributorDisposition::Consumed => {
                tracing::debug!(
                    run_id = ?run_id,
                    contributors = contributing_input_ids.len(),
                    "runtime consumed contributors after a machine-owned terminal failure"
                );
                self.consume_inputs(contributing_input_ids, run_id)
            }
            FailedRunContributorDisposition::Terminalized => {
                // The one failure class that must not re-enter a work lane:
                // the loop concluded non-progress and dropped an `apply` whose
                // in-flight fate it cannot observe, so a late-draining consumer
                // could still carry the instruction out. Terminalizing here -
                // inside the same realization, and so inside the same durable
                // commit, as the run terminal - means the input is never
                // durably *Queued* for a successor, not even for an instant.
                //
                // Two boundary facts that claim does not cover, stated rather
                // than implied:
                //
                // * A crash before the commit leaves the row durably `Staged`,
                //   and successor recovery normalizes `Staged` to `Queued` and
                //   re-runs it. That is safe and is the pre-existing recovery
                //   contract: the crash killed the in-flight `apply` with the
                //   process, so nothing can drain late.
                // * A store-commit *failure* without a crash is different, and
                //   the two drivers diverge here: the ephemeral checkpoint is
                //   restored, while a persistent post-checkpoint failure is
                //   NOT snapshot-restored - it marks the shell as requiring a
                //   durable reload and fails closed. Either way the durable
                //   row stays `Staged` for same-process recovery to re-queue
                //   on a fresh executor, while the torn-down consumer's
                //   channel may still hold the command. That is the residual
                //   double-execution window this disposition does not close.
                //
                // `NeverExecuted`, not `Cancelled`: nobody asked for this work
                // to stop, and a host reading the durable reason to answer
                // "why did my work not run" must not be told an operator
                // cancelled it.
                tracing::error!(
                    run_id = ?run_id,
                    contributors = contributing_input_ids.len(),
                    "runtime terminalized the contributors of a run that never began executing; \
                     they are deliberately not re-queued because an execution this loop could not \
                     observe could still land"
                );
                self.abandon_staged_inputs(
                    contributing_input_ids,
                    InputAbandonReason::NeverExecuted,
                )?;
                // A contributor one of the run's committed rounds already
                // applied did execute: its effect is the run's committed
                // history, so it ends consumed, never as never executed.
                self.consume_applied_contributors_of_run(run_id, contributing_input_ids)
            }
            FailedRunContributorDisposition::Refused => {
                // The executor refused the request with nothing applied, so
                // the contributors never executed either, and they end the
                // same way: inside this realization, with the stored reason
                // `NeverExecuted`. Unlike the class above nothing is in
                // flight and nothing went wrong in the runtime: the refusal
                // is the request's answer, and a replay would only have it
                // refused again up to the retry cap.
                tracing::debug!(
                    run_id = ?run_id,
                    contributors = contributing_input_ids.len(),
                    "runtime ended the contributors of a run whose request was refused"
                );
                self.abandon_staged_inputs(
                    contributing_input_ids,
                    InputAbandonReason::NeverExecuted,
                )?;
                // As above: a contributor a committed round of the run
                // already applied did execute, and ends consumed.
                self.consume_applied_contributors_of_run(run_id, contributing_input_ids)
            }
            FailedRunContributorDisposition::EndedWithResumedRun => {
                // A resumed run continues from its provisional tail, so a
                // call of its committed rounds may already have run: none of
                // its contributors returns to a lane, where it would be
                // dispatched again as a new run over that tail. They end
                // here, inside this realization and so in the commit of the
                // run's terminal, every one with the stored reason
                // `ResumedRunFailed`: the staged ones, and the ones a
                // committed round already applied. A consumed terminal
                // would carry no reason, and the reason is what tells a
                // reader that the run may have carried the input out and
                // that nothing may deliver it again on its own. The run's
                // failure receipt is the batch's, unchanged. The loop
                // closes the run's tail after this commit.
                tracing::warn!(
                    run_id = ?run_id,
                    contributors = contributing_input_ids.len(),
                    "runtime ended the contributors of a failed resumed run with the run; they \
                     are not queued for another attempt"
                );
                self.abandon_staged_inputs(
                    contributing_input_ids,
                    InputAbandonReason::ResumedRunFailed,
                )?;
                self.abandon_applied_contributors_of_run(
                    run_id,
                    contributing_input_ids,
                    &InputAbandonReason::ResumedRunFailed,
                )
                .map(|_| ())
            }
            FailedRunContributorDisposition::Replayed => {
                tracing::debug!(
                    run_id = ?run_id,
                    kind = replay_plan.notice_kind,
                    queue = replay_plan.queue_work_ids.len(),
                    steer = replay_plan.steer_work_ids.len(),
                    "runtime replayed queued contributors"
                );

                // A resumed run can hold contributors that a committed round
                // of the same run already applied. They replay with the staged
                // ones: left applied, they would stay bound to a run that
                // ended, and a later registration would find that run open
                // and resumable again.
                self.replay_applied_contributors_of_run(run_id, contributing_input_ids)?;
                // `rollback_staged` drives generated `ResolveStagedRollback`
                // authority and re-inserts surviving contributors into the correct
                // lane - no separate lane seeding is needed here.
                self.rollback_staged(contributing_input_ids)
            }
        }
    }

    /// Return to its recovery lane each contributor of the failed `run_id`
    /// that a committed round of that run already applied (`Applied` or
    /// `AppliedPendingConsumption`, still associated with the run). Only a
    /// resumed run has such contributors: an ordinary run applies its inputs
    /// at the boundary that also consumes them.
    fn replay_applied_contributors_of_run(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        for (input_id, from) in self.applied_contributors_of_run(run_id, input_ids) {
            let input_id = &input_id;
            let lane = self.input_recovery_lane(input_id).ok_or_else(|| {
                RuntimeDriverError::Internal(format!(
                    "generated recovery lane missing for replay of applied input '{input_id}'"
                ))
            })?;
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::ReplayAppliedRunContributor {
                    input_id: Self::dsl_key(input_id),
                    run_id: mm_dsl::RunId::from_domain(run_id),
                    lane: mm_dsl::InputLane::from(lane),
                },
                "ReplayAppliedRunContributor(failed run)",
            )?;
            let now = Utc::now();
            if let Some(state) = self.ledger.get_mut(input_id) {
                state.history.push(InputStateHistoryEntry {
                    timestamp: now,
                    from,
                    to: InputLifecycleState::Queued,
                    reason: Some(format!("ReplayAppliedRunContributor({run_id})")),
                });
                state.updated_at = now;
            }
        }
        Ok(())
    }

    /// The contributors among `input_ids` that a committed round of `run_id`
    /// already applied (`Applied` or `AppliedPendingConsumption`, still
    /// associated with the run), with their phase. Only a resumed run has
    /// such contributors: an ordinary run applies its inputs at the boundary
    /// that also consumes them.
    fn applied_contributors_of_run(
        &self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> Vec<(InputId, InputLifecycleState)> {
        input_ids
            .iter()
            .filter_map(|input_id| {
                let phase = self.input_phase(input_id)?;
                (matches!(
                    phase,
                    InputLifecycleState::Applied | InputLifecycleState::AppliedPendingConsumption
                ) && self.input_last_run_id(input_id).as_ref() == Some(run_id))
                .then(|| (input_id.clone(), phase))
            })
            .collect()
    }

    /// `Applied` to `AppliedPendingConsumption` for a contributor a
    /// committed round of `run_id` already applied, as its run's terminal
    /// takes it.
    fn mark_applied_contributor_pending_consumption(
        &mut self,
        input_id: &InputId,
        run_id: &RunId,
    ) -> Result<(), RuntimeDriverError> {
        self.dsl_apply(
            mm_dsl::MeerkatMachineInput::MarkAppliedPendingConsumption {
                input_id: Self::dsl_key(input_id),
            },
            "MarkAppliedPendingConsumption(ended run)",
        )?;
        let now = Utc::now();
        if let Some(state) = self.ledger.get_mut(input_id) {
            state.history.push(InputStateHistoryEntry {
                timestamp: now,
                from: InputLifecycleState::Applied,
                to: InputLifecycleState::AppliedPendingConsumption,
                reason: Some(format!("MarkAppliedPendingConsumption(ended run {run_id})")),
            });
            state.updated_at = now;
        }
        Ok(())
    }

    /// Consume each contributor a committed round of the ended `run_id`
    /// already applied: its effect is the run's committed history. An
    /// `Applied` one becomes pending consumption first.
    fn consume_applied_contributors_of_run(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        let applied = self.applied_contributors_of_run(run_id, input_ids);
        for (input_id, phase) in &applied {
            if *phase == InputLifecycleState::Applied {
                self.mark_applied_contributor_pending_consumption(input_id, run_id)?;
            }
        }
        let applied = applied
            .into_iter()
            .map(|(input_id, _)| input_id)
            .collect::<Vec<_>>();
        self.consume_inputs(&applied, run_id)
    }

    /// Abandon with `reason` each contributor a committed round of the ended
    /// `run_id` already applied, as `abandon_staged_inputs` abandons the staged
    /// ones, so none of the run's inputs stays bound to it. Returns how many
    /// were abandoned.
    fn abandon_applied_contributors_of_run(
        &mut self,
        run_id: &RunId,
        input_ids: &[InputId],
        reason: &InputAbandonReason,
    ) -> Result<usize, RuntimeDriverError> {
        let dsl_reason = mm_dsl::InputAbandonReason::from(reason);
        let applied = self.applied_contributors_of_run(run_id, input_ids);
        for (input_id, from) in &applied {
            let attempt_count = u64::from(self.input_attempt_count(input_id));
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::AbandonInput {
                    input_id: Self::dsl_key(input_id),
                    reason: dsl_reason,
                    attempt_count,
                },
                "AbandonInput(AppliedRunContributor)",
            )?;
            self.sync_terminal_projection_from_machine(
                input_id,
                *from,
                InputLifecycleState::Abandoned,
                "Abandon",
            )?;
            self.events
                .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Abandoned {
                        input_id: input_id.clone(),
                        reason: reason.clone(),
                    },
                )));
        }
        Ok(applied.len())
    }

    /// Machine-owned realization for a validated cancelled run.
    pub(crate) fn machine_realize_run_cancelled(
        &mut self,
        run_id: &RunId,
        contributing_input_ids: &[InputId],
    ) -> Result<(), RuntimeDriverError> {
        tracing::debug!(
            run_id = ?run_id,
            contributors = contributing_input_ids.len(),
            "runtime abandoned cancelled run contributors"
        );
        let _ =
            self.abandon_staged_inputs(contributing_input_ids, InputAbandonReason::Cancelled)?;
        // A resumed run's contributors one of its committed rounds already
        // applied end with the cancellation too: none stays bound to the run.
        let _ = self.abandon_applied_contributors_of_run(
            run_id,
            contributing_input_ids,
            &InputAbandonReason::Cancelled,
        )?;
        Ok(())
    }

    /// Machine-owned realization for a validated boundary-application step.
    pub(crate) fn machine_realize_boundary_applied(
        &mut self,
        run_id: &RunId,
        receipt: &RunBoundaryReceipt,
    ) -> Result<(), RuntimeDriverError> {
        tracing::debug!(
            contributors = receipt.contributing_input_ids.len(),
            sequence = receipt.sequence,
            "runtime boundary applied"
        );

        for input_id in &receipt.contributing_input_ids {
            let key = Self::dsl_key(input_id);
            if !self.with_dsl_state(|state| state.input_phases.contains_key(&key)) {
                continue;
            }
            // The matches_last_run guard on the DSL / shell is enforced by
            // the MeerkatMachine contributor-set validation before this
            // realization runs; here we just drive the transitions.
            //
            // A resumed run's contributor can already be applied by one of
            // the run's committed rounds: it only becomes pending consumption
            // at this boundary. One already pending consumption has nothing
            // left to apply.
            if self.input_phase(input_id) == Some(InputLifecycleState::Applied)
                && self.input_bound_to_open_run(input_id, run_id)
            {
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::MarkAppliedPendingConsumption {
                        input_id: key.clone(),
                    },
                    "MarkAppliedPendingConsumption",
                )?;
                self.dsl_apply(
                    mm_dsl::MeerkatMachineInput::RecordBoundarySeq {
                        input_id: key,
                        run_id: mm_dsl::RunId::from_domain(run_id),
                        boundary: Some(
                            mm_dsl::RecoveredRunApplyBoundary::try_from(receipt.boundary).map_err(
                                |reason| RuntimeDriverError::ValidationFailed {
                                    reason: reason.to_string(),
                                },
                            )?,
                        ),
                    },
                    "RecordBoundarySeq",
                )?;
                let now = Utc::now();
                if let Some(state) = self.ledger.get_mut(input_id) {
                    state.history.push(InputStateHistoryEntry {
                        timestamp: now,
                        from: InputLifecycleState::Applied,
                        to: InputLifecycleState::AppliedPendingConsumption,
                        reason: Some(format!(
                            "MarkAppliedPendingConsumption(resumed, boundary_sequence={})",
                            receipt.sequence
                        )),
                    });
                    state.updated_at = now;
                }
                continue;
            }
            if self.input_phase(input_id) != Some(InputLifecycleState::Staged) {
                continue;
            }

            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::MarkApplied {
                    input_id: key.clone(),
                },
                "MarkApplied",
            )?;
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::MarkAppliedPendingConsumption {
                    input_id: key.clone(),
                },
                "MarkAppliedPendingConsumption",
            )?;
            // The boundary sequence is machine-derived: RecordBoundarySeq
            // reads the canonical per-run counter inside the generated
            // machine. The receipt's `sequence` is a read-only projection of
            // that same counter, never a producer.
            self.dsl_apply(
                mm_dsl::MeerkatMachineInput::RecordBoundarySeq {
                    input_id: key,
                    run_id: mm_dsl::RunId::from_domain(run_id),
                    boundary: Some(
                        mm_dsl::RecoveredRunApplyBoundary::try_from(receipt.boundary).map_err(
                            |reason| RuntimeDriverError::ValidationFailed {
                                reason: reason.to_string(),
                            },
                        )?,
                    ),
                },
                "RecordBoundarySeq",
            )?;

            let now = Utc::now();
            if let Some(state) = self.ledger.get_mut(input_id) {
                state.history.push(InputStateHistoryEntry {
                    timestamp: now,
                    from: InputLifecycleState::Staged,
                    to: InputLifecycleState::Applied,
                    reason: Some(format!("MarkApplied({run_id})")),
                });
                state.history.push(InputStateHistoryEntry {
                    timestamp: now,
                    from: InputLifecycleState::Applied,
                    to: InputLifecycleState::AppliedPendingConsumption,
                    reason: Some(format!(
                        "MarkAppliedPendingConsumption(boundary_sequence={})",
                        receipt.sequence
                    )),
                });
                state.updated_at = now;
            }
            self.stamp_operator_notice_told(input_id, now);
            self.events
                .push(self.make_envelope(RuntimeEvent::InputLifecycle(
                    InputLifecycleEvent::Applied {
                        input_id: input_id.clone(),
                        run_id: run_id.clone(),
                    },
                )));
        }
        Ok(())
    }
}

impl EphemeralRuntimeDriver {
    /// The direct driver admission: `input` as an ordinary input, or, with
    /// `operator_notice`, as an urgent operator notice.
    fn accept_input_as(
        &mut self,
        input: Input,
        operator_notice: Option<crate::input::OperatorNoticeMark>,
    ) -> Result<AcceptOutcome, RuntimeDriverError> {
        let custody = self.try_credential_custody(&input)?;
        self.authenticate_work_with_credential(&input, &custody)?;
        let resolved = self.resolve_admission(&input)?;
        let resolved = match operator_notice {
            Some(mark) => resolved.with_operator_notice(&input, mark)?,
            None => resolved,
        };
        let flags = resolved.coarse_flags();
        self.ensure_contract_session_authority()?;
        let checkpoint = self.rollback_snapshot();
        let outcome = match self.accept_resolved_input_with_credential(input, resolved, &custody) {
            Ok(outcome) => outcome,
            Err(err) => {
                self.restore_rollback_snapshot(checkpoint);
                return Err(err);
            }
        };
        if let AcceptOutcome::Accepted { input_id, .. } = &outcome
            && let Err(err) = self.machine_apply_accept_with_completion_signal(input_id, flags)
        {
            self.restore_rollback_snapshot(checkpoint);
            return Err(err);
        }
        Ok(outcome)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl crate::traits::RuntimeDriver for EphemeralRuntimeDriver {
    async fn accept_input(&mut self, input: Input) -> Result<AcceptOutcome, RuntimeDriverError> {
        self.accept_input_as(input, None)
    }

    async fn on_runtime_event(
        &mut self,
        _event: RuntimeEventEnvelope,
    ) -> Result<(), RuntimeDriverError> {
        Ok(())
    }

    async fn recover(&mut self) -> Result<RecoveryReport, RuntimeDriverError> {
        self.recover_ephemeral()
    }
    fn runtime_state(&self) -> RuntimeState {
        self.runtime_phase_snapshot()
    }
    fn input_state(&self, input_id: &InputId) -> Option<&InputState> {
        self.ledger.get(input_id)
    }
    fn input_phase(&self, input_id: &InputId) -> Option<InputLifecycleState> {
        EphemeralRuntimeDriver::input_phase(self, input_id)
    }
    fn input_last_run_id(&self, input_id: &InputId) -> Option<RunId> {
        EphemeralRuntimeDriver::input_last_run_id(self, input_id)
    }
    fn input_last_boundary_sequence(&self, input_id: &InputId) -> Option<u64> {
        EphemeralRuntimeDriver::input_last_boundary_sequence(self, input_id)
    }
    fn stored_input_state(&self, input_id: &InputId) -> Option<StoredInputState> {
        EphemeralRuntimeDriver::stored_input_state(self, input_id)
    }
    fn stored_input_states_snapshot(&self) -> Result<Vec<StoredInputState>, RuntimeDriverError> {
        EphemeralRuntimeDriver::stored_input_states_snapshot(self)
    }
    fn input_id_for_idempotency_key(&self, idempotency_key: &str) -> Option<InputId> {
        EphemeralRuntimeDriver::input_id_for_idempotency_key(self, idempotency_key)
    }
    fn active_input_ids(&self) -> Vec<InputId> {
        self.ledger
            .iter()
            .filter(|(id, _)| self.input_is_non_terminal_by_authority(id))
            .map(|(id, _)| id.clone())
            .collect()
    }
}

#[cfg(test)]
#[path = "operator_notice_tests.rs"]
mod operator_notice_tests;

#[cfg(test)]
mod tests {
    use super::{AdmissionValidationFacts, EphemeralRuntimeDriver};
    use crate::identifiers::{IdempotencyKey, LogicalRuntimeId, SupersessionKey};
    use crate::input::{
        Input, InputDurability, InputHeader, InputOrigin, InputVisibility, OperationInput,
        PeerConvention, PeerInput, PromptInput,
    };
    use crate::input_state::{
        InputAbandonReason, InputLifecycleState, InputStateSeed, InputTerminalOutcome,
    };
    use crate::meerkat_machine::dsl as mm_dsl;
    use crate::runtime_event::{InputLifecycleEvent, RuntimeEvent};
    use crate::traits::{RuntimeDriver, RuntimeDriverError};
    use crate::{RuntimeState, WakeMode};
    use chrono::Utc;
    use meerkat_core::lifecycle::{InputId, RunId};
    use meerkat_core::ops::{OpEvent, OperationId};

    fn peer_message_input() -> Input {
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "peer-1".into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::Message),
            content: "peer body".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        })
    }

    fn prompt_input(text: &str) -> Input {
        Input::Prompt(PromptInput::new(text, None))
    }

    /// The binder's final decision runs with the document's DSL authority
    /// already held: the authority cannot be taken while `within` decides,
    /// so no wait for it can follow the decision. A refusing binder changes
    /// nothing.
    #[test]
    fn bind_scoped_context_within_decides_with_the_dsl_authority_held() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("scoped-binding-within"));
        let authority = driver.shared_dsl_authority();
        driver
            .bind_scoped_context_within("binding-1".into(), "scope".into(), 1, |commit| {
                if authority.try_lock().is_ok() {
                    return Err(RuntimeDriverError::ValidationFailed {
                        reason: "the binder decided without the DSL authority held".into(),
                    });
                }
                commit();
                Ok(())
            })
            .expect("the binding commits under the held DSL authority");
        driver.with_dsl_state(|state| {
            assert_eq!(state.scoped_context_binding.as_deref(), Some("binding-1"));
            assert_eq!(state.scoped_context_generation, 1);
        });
        let refused =
            driver.bind_scoped_context_within("binding-2".into(), "scope".into(), 2, |_| {
                Err(RuntimeDriverError::ValidationFailed {
                    reason: "refused".into(),
                })
            });
        assert!(refused.is_err());
        driver.with_dsl_state(|state| {
            assert_eq!(state.scoped_context_binding.as_deref(), Some("binding-1"));
            assert_eq!(state.scoped_context_generation, 1);
        });
    }

    /// A bind whose generation does not advance past the bound one is refused
    /// with the typed answer naming both generations, and changes nothing.
    #[test]
    fn a_bind_that_does_not_advance_the_generation_is_refused_with_its_type() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("scoped-binding-generation"));
        driver
            .bind_scoped_context_within("binding-1".into(), "scope".into(), 3, |commit| {
                commit();
                Ok(())
            })
            .expect("the first binding commits");
        for requested in [3, 2] {
            let refused = driver.bind_scoped_context_within(
                "binding-2".into(),
                "scope".into(),
                requested,
                |commit| {
                    commit();
                    Ok(())
                },
            );
            assert!(
                matches!(
                    refused,
                    Err(RuntimeDriverError::ScopedContextGenerationNotAdvanced {
                        bound: 3,
                        requested: answered,
                    }) if answered == requested
                ),
                "generation {requested} is refused with its type, got {refused:?}"
            );
        }
        driver.with_dsl_state(|state| {
            assert_eq!(state.scoped_context_binding.as_deref(), Some("binding-1"));
            assert_eq!(state.scoped_context_generation, 3);
        });
    }

    fn operation_input() -> Input {
        let operation_id = OperationId::new();
        Input::Operation(OperationInput {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::System,
                durability: InputDurability::Derived,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            operation_id: operation_id.clone(),
            event: OpEvent::Cancelled { id: operation_id },
        })
    }

    fn progress_input_with_supersession(label: &str, supersession_key: &str) -> Input {
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "peer-1".into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: Some(SupersessionKey::new(supersession_key)),
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::ResponseProgress {
                request_id: format!("request-{label}"),
                phase: crate::input::ResponseProgressPhase::InProgress,
            }),
            content: format!("progress {label}").into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        })
    }

    fn force_control_shadow(
        driver: &mut EphemeralRuntimeDriver,
        phase: RuntimeState,
        current_run_id: Option<RunId>,
        pre_run_phase: Option<RuntimeState>,
    ) {
        let mut control = driver.write_control_projection();
        control.phase = phase;
        control.current_run_id = current_run_id;
        control.pre_run_phase = pre_run_phase;
    }

    #[test]
    fn set_control_projection_does_not_write_dsl_authority() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("projection-only"));
        let run_id = RunId::new();

        driver.set_control_projection(
            RuntimeState::Running,
            Some(run_id),
            Some(RuntimeState::Attached),
        );

        assert_eq!(
            driver.runtime_phase_snapshot(),
            RuntimeState::Idle,
            "control projection writes must not mutate DSL lifecycle truth",
        );
        assert_eq!(
            driver.current_run_id(),
            None,
            "control projection writes must not mutate DSL run binding truth",
        );
        assert_eq!(
            driver.control_snapshot().phase,
            RuntimeState::Running,
            "the shell projection still records the mechanical projection",
        );
    }

    #[test]
    fn completed_rotation_recovery_retains_observable_operation_receipt() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("rotation-recovery"));
        let previous = crate::store::SupervisorBindingReceipt::new(
            "previous".into(),
            "peer-previous".into(),
            "inproc://previous".into(),
            "11".repeat(32),
            7,
        );
        let next = crate::store::SupervisorBindingReceipt::new(
            "next".into(),
            "peer-next".into(),
            "inproc://next".into(),
            "22".repeat(32),
            8,
        );
        let operation_id =
            meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId::from(
                uuid::Uuid::new_v4(),
            );
        let expected = crate::store::SupervisorAuthoritySnapshot::RotationOperation(
            crate::store::SupervisorRotationReceipt::new(
                operation_id,
                crate::store::SupervisorRotationPersistencePhase::Completed,
                None,
                previous,
                next,
            ),
        );

        driver
            .install_registered_authority_for_test(
                mm_dsl::SessionId::from("session-rotation-recovery".to_string()),
                None,
                None,
                None,
                None,
                expected.clone(),
            )
            .expect("recover completed rotation receipt");

        assert_eq!(driver.supervisor_authority_snapshot(), expected);
        let authority = driver.shared_dsl_authority();
        let mut authority = authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transition = mm_dsl::MeerkatMachineMutator::apply(
            &mut *authority,
            mm_dsl::MeerkatMachineInput::ObserveSupervisorRotation {
                operation_id: operation_id.to_string(),
                observer_peer_id: Some("peer-next".into()),
                observer_signing_public_key: Some("22".repeat(32)),
                observer_epoch: 8,
            },
        )
        .expect("current authority observes completed operation after cold recovery");
        assert!(transition.effects().iter().any(|effect| matches!(
            effect,
            mm_dsl::MeerkatMachineEffect::SupervisorRotationObservationResolved {
                status: mm_dsl::SupervisorRotationObservationStatusKind::Completed,
                ..
            }
        )));
    }

    #[test]
    fn nonterminal_rotation_history_is_rejected_by_generated_authority() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("nonterminal-rotation-history"));
        let previous = crate::store::SupervisorBindingReceipt::new(
            "previous".into(),
            "peer-previous".into(),
            "inproc://previous".into(),
            "11".repeat(32),
            7,
        );
        let next = crate::store::SupervisorBindingReceipt::new(
            "next".into(),
            "peer-next".into(),
            "inproc://next".into(),
            "22".repeat(32),
            8,
        );
        let operation_id =
            meerkat_contracts::wire::supervisor_bridge::SupervisorRotationOperationId::from(
                uuid::Uuid::new_v4(),
            );
        let authority = crate::store::SupervisorAuthoritySnapshot::WithRotationHistory {
            current: Box::new(crate::store::SupervisorAuthoritySnapshot::Bound(
                next.clone(),
            )),
            terminal_receipts: std::collections::BTreeMap::from([(
                operation_id,
                crate::store::SupervisorRotationReceipt::new(
                    operation_id,
                    crate::store::SupervisorRotationPersistencePhase::NextPublishPending,
                    None,
                    previous,
                    next,
                ),
            )]),
        };

        let error = driver
            .install_registered_authority_for_test(
                mm_dsl::SessionId::from("session-nonterminal-rotation-history".to_string()),
                None,
                None,
                None,
                None,
                authority,
            )
            .expect_err("generated terminal-phase guard must reject pending history");

        let RuntimeDriverError::Internal(message) = error else {
            panic!("rotation recovery must retain its typed Internal result: {error:?}");
        };
        assert!(
            message.contains("test supervisor authority recovery")
                && message.contains("guard rejected"),
            "generated rejection must flow through the existing public error mapping: {message}",
        );
    }

    #[tokio::test]
    async fn direct_accept_uses_dsl_phase_not_control_projection_shadow() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("admission-shadow"));
        force_control_shadow(&mut driver, RuntimeState::Stopped, None, None);

        let outcome = driver.accept_input(peer_message_input()).await.unwrap();

        assert!(
            outcome.is_accepted(),
            "direct RuntimeDriver admission should follow DSL phase, not a stale control shadow",
        );
    }

    #[tokio::test]
    async fn priority_enqueue_order_is_assigned_by_machine() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("priority-order"));

        let normal_a = prompt_input("normal-a");
        let normal_a_id = normal_a.id().clone();
        driver.accept_input(normal_a).await.unwrap();

        let normal_b = prompt_input("normal-b");
        let normal_b_id = normal_b.id().clone();
        driver.accept_input(normal_b).await.unwrap();

        let priority = prompt_input("priority");
        let priority_id = priority.id().clone();
        driver.accept_input(priority).await.unwrap();
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::PrioritizeInput {
                    input_id: priority_id.to_string(),
                },
                "PrioritizeInput(test)",
            )
            .unwrap();

        assert_eq!(
            driver.dsl_queue_lane(),
            vec![
                priority_id.clone(),
                normal_a_id.clone(),
                normal_b_id.clone()
            ]
        );
        let (priority_seq, normal_a_seq) = driver.with_dsl_state(|state| {
            (
                state.input_admission_seq[&priority_id.to_string()],
                state.input_admission_seq[&normal_a_id.to_string()],
            )
        });
        assert!(
            priority_seq < normal_a_seq,
            "priority order must be represented by generated admission sequence"
        );
    }

    #[tokio::test]
    async fn live_boundary_unavailable_atomically_relanes_steer_as_queued_fallback() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("live-boundary-unavailable"));
        driver
            .contract_begin_run_authority(RunId::new())
            .expect("active run authority");
        let input = Input::Prompt(PromptInput::new(
            "active steer becomes queued fallback",
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
                    ..Default::default()
                },
            ),
        ));
        let input_id = input.id().clone();
        let resolved = driver
            .resolve_admission_with_active_turn_boundary(&input, true)
            .expect("active steer admission");
        driver
            .accept_resolved_input(input, resolved)
            .await
            .expect("active steer accepted");

        assert_eq!(driver.dsl_steer_lane(), vec![input_id.clone()]);
        assert!(driver.dsl_queue_lane().is_empty());
        assert_eq!(
            driver.input_recovery_lane(&input_id),
            Some(meerkat_core::types::HandlingMode::Steer)
        );

        driver
            .machine_normalize_live_boundary_unavailable(&input_id)
            .expect("typed unavailable normalization");

        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::Queued)
        );
        assert!(driver.dsl_steer_lane().is_empty());
        assert_eq!(driver.dsl_queue_lane(), vec![input_id.clone()]);
        assert!(driver.steer_lane().is_empty());
        assert_eq!(driver.queue_lane(), std::slice::from_ref(&input_id));
        assert_eq!(
            driver.input_recovery_lane(&input_id),
            Some(meerkat_core::types::HandlingMode::Queue)
        );
        let semantics = driver
            .admitted_runtime_semantics(&input_id)
            .expect("normalized runtime semantics");
        assert_eq!(
            semantics.execution_handling_mode,
            Some(meerkat_core::types::HandlingMode::Queue)
        );
        assert!(!semantics.live_interrupt_required);
        assert_eq!(
            driver
                .stored_input_state(&input_id)
                .expect("persistable normalized input")
                .seed
                .recovery_lane,
            Some(meerkat_core::types::HandlingMode::Queue)
        );
        driver
            .validate_queue_payloads("post unavailable normalization")
            .expect("machine-owned queue payload remains available");
    }

    #[tokio::test]
    async fn backlog_deferral_order_is_assigned_by_machine() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("backlog-deferral"));

        let first = prompt_input("first");
        let first_id = first.id().clone();
        driver.accept_input(first).await.unwrap();

        let second = prompt_input("second");
        let second_id = second.id().clone();
        driver.accept_input(second).await.unwrap();

        driver
            .defer_queued_inputs_behind_backlog(std::slice::from_ref(&first_id), None)
            .unwrap();

        assert_eq!(
            driver.dsl_queue_lane(),
            vec![second_id.clone(), first_id.clone()]
        );
        let (first_seq, second_seq) = driver.with_dsl_state(|state| {
            (
                state.input_admission_seq[&first_id.to_string()],
                state.input_admission_seq[&second_id.to_string()],
            )
        });
        assert!(
            first_seq > second_seq,
            "deferred order must be represented by generated admission sequence"
        );
    }

    /// Field class (0.7.23 crew gateway): the machine's own
    /// max-attempts abandonment during a failed run's rollback must not turn
    /// the loop's whole-batch defer sweep into a guard rejection — that
    /// rejection wedged the runtime queue behind a dropped wake.
    #[tokio::test]
    async fn defer_is_total_over_machine_abandoned_batch_members() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("defer-abandoned"));

        let poison = prompt_input("poison");
        let poison_id = poison.id().clone();
        driver.accept_input(poison).await.unwrap();

        let innocent = prompt_input("innocent");
        let innocent_id = innocent.id().clone();
        driver.accept_input(innocent).await.unwrap();

        let run_id = RunId::new();
        driver
            .contract_begin_run_authority(run_id.clone())
            .expect("runtime run authority should begin through generated DSL");
        for _ in 0..3 {
            driver
                .machine_realize_stage_batch(std::slice::from_ref(&poison_id), &run_id)
                .unwrap();
            driver
                .rollback_staged(std::slice::from_ref(&poison_id))
                .unwrap();
        }
        assert_eq!(
            driver.input_phase(&poison_id),
            Some(InputLifecycleState::Abandoned),
            "retry policy must abandon the poison input at the generated cap"
        );

        driver
            .defer_queued_inputs_behind_backlog(&[poison_id.clone(), innocent_id.clone()], None)
            .expect(
                "defer sweep must be total over batch members the machine already resolved \
                 terminally",
            );

        assert_eq!(
            driver.input_phase(&poison_id),
            Some(InputLifecycleState::Abandoned),
            "the no-op defer arm must not resurrect a terminally resolved input"
        );
        assert_eq!(driver.dsl_queue_lane(), vec![innocent_id]);
    }

    /// Batch members that were boundary-applied mid-run (Applied /
    /// AppliedPendingConsumption, no lane entry) are the second trigger of
    /// the same defer-wedge class: the failure rollback correctly skips
    /// them, and the defer sweep must no-op on them.
    #[tokio::test]
    async fn defer_is_total_over_boundary_applied_batch_members() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("defer-applied"));

        let applied = prompt_input("applied at boundary");
        let applied_id = applied.id().clone();
        driver.accept_input(applied).await.unwrap();

        let staged = prompt_input("still staged");
        let staged_id = staged.id().clone();
        driver.accept_input(staged).await.unwrap();

        let run_id = RunId::new();
        driver
            .contract_begin_run_authority(run_id.clone())
            .expect("runtime run authority should begin through generated DSL");
        driver
            .machine_realize_stage_batch(&[applied_id.clone(), staged_id.clone()], &run_id)
            .unwrap();
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::MarkApplied {
                    input_id: EphemeralRuntimeDriver::dsl_key(&applied_id),
                },
                "MarkApplied",
            )
            .unwrap();
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::MarkAppliedPendingConsumption {
                    input_id: EphemeralRuntimeDriver::dsl_key(&applied_id),
                },
                "MarkAppliedPendingConsumption",
            )
            .unwrap();

        driver
            .rollback_staged(&[applied_id.clone(), staged_id.clone()])
            .unwrap();
        assert_eq!(
            driver.input_phase(&staged_id),
            Some(InputLifecycleState::Queued)
        );
        assert_eq!(
            driver.input_phase(&applied_id),
            Some(InputLifecycleState::AppliedPendingConsumption)
        );

        driver
            .defer_queued_inputs_behind_backlog(&[applied_id.clone(), staged_id.clone()], None)
            .expect("defer sweep must be total over boundary-applied batch members");
        assert_eq!(
            driver.input_phase(&applied_id),
            Some(InputLifecycleState::AppliedPendingConsumption),
            "the no-op defer arm must not move a boundary-applied input"
        );
        assert_eq!(driver.dsl_queue_lane(), vec![staged_id]);
    }

    /// Totality must not blanket-absorb genuine corruption: an untracked
    /// input in the defer sweep stays a loud typed rejection.
    #[tokio::test]
    async fn defer_rejects_untracked_inputs() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("defer-untracked"));

        let queued = prompt_input("queued");
        driver.accept_input(queued).await.unwrap();

        let untracked = InputId::new();
        driver
            .defer_queued_inputs_behind_backlog(std::slice::from_ref(&untracked), None)
            .expect_err("an untracked input in the defer sweep is authority corruption");
    }

    /// Fail `run_id` as the runtime loop's failed-run realization does
    /// before it rolls the run's contributors back: `RunFailed` makes it the
    /// run whose terminal the machine holds, and the run's return leaves the
    /// running phase.
    fn fail_the_run(driver: &mut EphemeralRuntimeDriver, run_id: &RunId) {
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::RunFailed {
                    run_id: mm_dsl::RunId::from_domain(run_id),
                    runtime_apply_failure_cause: Some(
                        mm_dsl::RuntimeApplyFailureCause::RuntimeTurn,
                    ),
                    runtime_apply_failure_message: Some("the turn fails at its start".to_string()),
                    machine_terminal_failure_observed: false,
                    terminal_failure_source: None,
                    error: "the turn fails at its start".to_string(),
                },
                "RunFailed",
            )
            .unwrap();
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::Fail {
                    run_id: mm_dsl::RunId::from_domain(run_id),
                },
                "Fail",
            )
            .unwrap();
    }

    /// End `input_id` at the generated retry cap as three failed starts of
    /// `run_id` do. The third start's run fails (`RunFailed`, which makes
    /// `run_id` the run whose terminal the machine holds) and the failed
    /// run's rollback ends the input.
    fn end_at_the_retry_cap(
        driver: &mut EphemeralRuntimeDriver,
        input_id: &InputId,
        run_id: &RunId,
    ) {
        for start in 1..=3 {
            driver
                .machine_realize_stage_batch(std::slice::from_ref(input_id), run_id)
                .unwrap();
            if start == 3 {
                fail_the_run(driver, run_id);
            }
            driver
                .rollback_staged(std::slice::from_ref(input_id))
                .unwrap();
        }
        assert_eq!(
            driver.input_phase(input_id),
            Some(InputLifecycleState::Abandoned),
            "retry policy must abandon the input at the generated cap"
        );
    }

    /// Archive `input_id` as a persistent driver does after the durable
    /// receipt of its terminal: the machine tracks it no longer.
    fn archive_as_after_its_receipt(driver: &mut EphemeralRuntimeDriver, input_id: &InputId) {
        driver
            .archive_terminal_inputs_after_durable_commit(std::slice::from_ref(input_id))
            .expect("the ended input is archived as after its durable receipt");
        assert_eq!(
            driver.input_phase(input_id),
            None,
            "the archive removes the input from the machine's tracking"
        );
    }

    /// The persistent form of the same class. A persistent driver archives
    /// the input the retry cap ended, with its receipt, before the defer
    /// sweep, and the archive removes every per-input member of the machine.
    /// The machine answers the sweep from the record its own staged rollback
    /// resolution wrote: the sweep is a no-op for that input, which is not
    /// returned to tracking or to a lane. The record is the evidence, not
    /// the absence: an untracked input it does not name is still refused in
    /// the same state, and so is a cancellation's sweep of the recorded one.
    #[tokio::test]
    async fn defer_is_total_over_an_input_archived_after_the_retry_cap_ended_it() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("defer-archived-after-cap"));

        let poison = prompt_input("poison");
        let poison_id = poison.id().clone();
        driver.accept_input(poison).await.unwrap();

        let innocent = prompt_input("innocent");
        let innocent_id = innocent.id().clone();
        driver.accept_input(innocent).await.unwrap();

        let run_id = RunId::new();
        driver
            .contract_begin_run_authority(run_id.clone())
            .expect("runtime run authority should begin through generated DSL");
        end_at_the_retry_cap(&mut driver, &poison_id, &run_id);
        archive_as_after_its_receipt(&mut driver, &poison_id);

        driver
            .defer_queued_inputs_behind_backlog(&[poison_id.clone(), innocent_id.clone()], None)
            .expect(
                "defer sweep must be total over a batch member the machine ended at the retry \
                 cap and the driver archived",
            );
        assert_eq!(
            driver.input_phase(&poison_id),
            None,
            "the no-op defer arm must not return an archived input to tracking"
        );
        assert!(
            !driver.has_queued_input(&poison_id),
            "the no-op defer arm must not return an archived input to a lane"
        );
        assert_eq!(driver.dsl_queue_lane(), vec![innocent_id]);

        let unrecorded = InputId::new();
        driver
            .defer_queued_inputs_behind_backlog(std::slice::from_ref(&unrecorded), None)
            .expect_err(
                "an untracked input the staged rollback record does not name is still \
                 authority corruption",
            );
        driver
            .defer_queued_inputs_behind_backlog(std::slice::from_ref(&poison_id), Some(&run_id))
            .expect_err("the record does not answer a cancellation's sweep");
    }

    /// The record is one run's, and the sweep's arm matches that run. An
    /// input the cap ended in one run is not answered once another run has
    /// been staged, nor after that other run failed and ended an input of
    /// its own: the sweep of the later run passes over its own ended input
    /// and still refuses the earlier one.
    #[tokio::test]
    async fn defer_refuses_an_input_a_staged_rollback_of_an_earlier_run_ended() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("defer-record-is-one-runs"));

        let earlier = prompt_input("ended in the earlier run");
        let earlier_id = earlier.id().clone();
        driver.accept_input(earlier).await.unwrap();
        let later = prompt_input("ended in the later run");
        let later_id = later.id().clone();
        driver.accept_input(later).await.unwrap();
        let queued = prompt_input("queued behind both");
        let queued_id = queued.id().clone();
        driver.accept_input(queued).await.unwrap();

        let earlier_run = RunId::new();
        driver
            .contract_begin_run_authority(earlier_run.clone())
            .expect("the earlier run's authority begins through generated DSL");
        end_at_the_retry_cap(&mut driver, &earlier_id, &earlier_run);
        archive_as_after_its_receipt(&mut driver, &earlier_id);
        driver
            .defer_queued_inputs_behind_backlog(std::slice::from_ref(&earlier_id), None)
            .expect("the earlier run's own sweep passes over the input its rollback ended");

        // The later run is staged: the earlier run's record is over.
        let later_run = RunId::new();
        driver
            .contract_begin_run_authority(later_run.clone())
            .expect("the later run's authority begins through generated DSL");
        driver
            .machine_realize_stage_batch(std::slice::from_ref(&later_id), &later_run)
            .unwrap();
        driver
            .defer_queued_inputs_behind_backlog(std::slice::from_ref(&earlier_id), None)
            .expect_err("a later stage ends the earlier run's record");
        driver
            .rollback_staged(std::slice::from_ref(&later_id))
            .unwrap();

        // The later run fails and ends its own input at the cap.
        end_at_the_retry_cap_after_one_start(&mut driver, &later_id, &later_run);
        archive_as_after_its_receipt(&mut driver, &later_id);
        driver
            .defer_queued_inputs_behind_backlog(std::slice::from_ref(&earlier_id), None)
            .expect_err("the later run's sweep does not answer the earlier run's input");
        driver
            .defer_queued_inputs_behind_backlog(&[later_id.clone(), queued_id.clone()], None)
            .expect("the later run's sweep passes over the input its own rollback ended");
        assert_eq!(driver.input_phase(&later_id), None);
        assert_eq!(driver.dsl_queue_lane(), vec![queued_id]);
    }

    /// The remaining two failed starts of an input that already failed one
    /// start of `run_id`: the last one fails the run and ends the input.
    fn end_at_the_retry_cap_after_one_start(
        driver: &mut EphemeralRuntimeDriver,
        input_id: &InputId,
        run_id: &RunId,
    ) {
        driver
            .machine_realize_stage_batch(std::slice::from_ref(input_id), run_id)
            .unwrap();
        driver
            .rollback_staged(std::slice::from_ref(input_id))
            .unwrap();
        driver
            .machine_realize_stage_batch(std::slice::from_ref(input_id), run_id)
            .unwrap();
        fail_the_run(driver, run_id);
        driver
            .rollback_staged(std::slice::from_ref(input_id))
            .unwrap();
        assert_eq!(
            driver.input_phase(input_id),
            Some(InputLifecycleState::Abandoned),
            "retry policy must abandon the input at the generated cap"
        );
    }

    #[tokio::test]
    async fn authorized_batch_hydration_requires_exact_source() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("batch-source"));
        let input = prompt_input("queued");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();

        let batch = crate::meerkat_machine::driver::test_authorized_runtime_loop_batch_from_source(
            vec![input_id.clone()],
            crate::meerkat_machine::driver::RuntimeLoopBatchSource::Steer,
        );

        let err = driver
            .hydrate_authorized_batch(&batch)
            .expect_err("queue input must not be hydrated through steer authority");

        assert!(
            err.to_string()
                .contains("authorized runtime batch from steer did not match"),
            "unexpected error: {err}"
        );
        assert_eq!(
            driver.queue_lane(),
            vec![input_id],
            "failed source conformance must leave machine-owned lane truth intact"
        );
    }

    #[tokio::test]
    async fn authorized_batch_hydration_requires_exact_prefix() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("batch-prefix"));
        let first = prompt_input("first");
        let first_id = first.id().clone();
        driver.accept_input(first).await.unwrap();
        let second = prompt_input("second");
        let second_id = second.id().clone();
        driver.accept_input(second).await.unwrap();

        let batch =
            crate::meerkat_machine::driver::test_authorized_runtime_loop_batch(vec![second_id]);

        let err = driver
            .hydrate_authorized_batch(&batch)
            .expect_err("later queue member must not skip an older prefix");

        assert!(
            err.to_string()
                .contains("authorized runtime batch from queue did not match"),
            "unexpected error: {err}"
        );
        assert_eq!(
            driver.queue_lane(),
            vec![first_id, batch.input_ids()[0].clone()],
            "failed prefix conformance must leave machine-owned lane truth intact"
        );
    }

    #[tokio::test]
    async fn coalesce_input_requires_generated_existing_target_authority() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("coalesce-guard"));

        let first = prompt_input("first");
        let first_id = first.id().clone();
        driver.accept_input(first).await.unwrap();

        let err = driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::CoalesceInput {
                    input_id: first_id.to_string(),
                    aggregate_id: InputId::new().to_string(),
                },
                "CoalesceInput",
            )
            .unwrap_err();

        assert!(
            matches!(err, RuntimeDriverError::Internal(message) if message.contains("CoalesceInput")),
            "unauthorized coalesce should fail closed through generated guards"
        );
    }

    #[tokio::test]
    async fn progress_coalesce_target_is_supplied_by_generated_admission_authority() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("coalesce-authority"));

        let first = progress_input_with_supersession("first", "same-window");
        let first_id = first.id().clone();
        driver.accept_input(first).await.unwrap();

        let second = progress_input_with_supersession("second", "same-window");
        let second_id = second.id().clone();
        driver.accept_input(second).await.unwrap();

        assert_eq!(
            driver.input_phase(&first_id),
            Some(crate::input_state::InputLifecycleState::Coalesced)
        );
        assert_eq!(
            driver.input_terminal_outcome(&first_id),
            Some(crate::input_state::InputTerminalOutcome::Coalesced {
                aggregate_id: second_id.clone()
            })
        );
        assert!(!driver.has_queued_input(&first_id));
        assert!(driver.has_queued_input(&second_id));
        driver.with_dsl_state(|state| {
            assert!(
                !state
                    .admission_authorized_existing_actions
                    .contains_key(&second_id.to_string())
            );
            assert!(
                !state
                    .admission_authorized_existing_targets
                    .contains_key(&second_id.to_string())
            );
        });
    }

    #[tokio::test]
    async fn idempotency_dedup_is_resolved_by_generated_machine_map() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("dedup-authority"));
        let key = IdempotencyKey::new("machine-owned-dedup");

        let mut first = prompt_input("first");
        let first_id = first.id().clone();
        if let Input::Prompt(prompt) = &mut first {
            prompt.header.idempotency_key = Some(key.clone());
        }
        let first_outcome = driver.accept_input(first).await.unwrap();
        assert!(first_outcome.is_accepted());

        driver.with_dsl_state(|state| {
            assert_eq!(
                state.admission_idempotency_inputs.get(&key.to_string()),
                Some(&first_id.to_string()),
                "generated machine state must own the idempotency key binding"
            );
        });

        let mut duplicate = prompt_input("second");
        let duplicate_id = duplicate.id().clone();
        if let Input::Prompt(prompt) = &mut duplicate {
            prompt.header.idempotency_key = Some(key.clone());
        }
        let duplicate_outcome = driver.accept_input(duplicate).await.unwrap();

        match duplicate_outcome {
            crate::accept::AcceptOutcome::Deduplicated {
                input_id,
                existing_id,
                ..
            } => {
                assert_eq!(input_id, duplicate_id);
                assert_eq!(existing_id, first_id);
            }
            other => panic!("expected generated deduplicated outcome, got {other:?}"),
        }
        assert!(
            driver.input_state(&duplicate_id).is_none(),
            "deduplicated inputs must not be admitted into the shell ledger"
        );
        driver.with_dsl_state(|state| {
            assert_eq!(
                state.admission_idempotency_inputs.get(&key.to_string()),
                Some(&first_id.to_string()),
                "duplicate resolution must not rewrite the generated key owner"
            );
        });
    }

    /// The prompt of one scheduled delivery attempt under `key`.
    fn keyed_prompt(text: &str, key: &IdempotencyKey) -> Input {
        let mut input = prompt_input(text);
        if let Input::Prompt(prompt) = &mut input {
            prompt.header.idempotency_key = Some(key.clone());
        }
        input
    }

    /// Admit `input` as a deduplicate-only admission.
    async fn accept_existing_only(
        driver: &mut EphemeralRuntimeDriver,
        input: Input,
    ) -> Result<crate::accept::AcceptOutcome, RuntimeDriverError> {
        let resolved = driver
            .resolve_admission(&input)?
            .with_admission_requirement(crate::accept::AdmissionRequirement::ExistingOnly);
        driver.accept_resolved_input(input, resolved).await
    }

    /// A deduplicate-only admission never admits fresh: with no input
    /// admitted earlier under its key it refuses NoExistingAdmission and
    /// leaves no input and no key binding behind; after an ordinary admission
    /// under the key it deduplicates against that input.
    #[tokio::test]
    async fn existing_only_admission_deduplicates_or_refuses_without_admitting() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("existing-only"));
        let key = IdempotencyKey::new("scheduled-delivery");

        let early = keyed_prompt("redelivery before any admission", &key);
        let early_id = early.id().clone();
        match accept_existing_only(&mut driver, early).await {
            Err(RuntimeDriverError::NoExistingAdmission { key: refused }) => {
                assert_eq!(refused, key.to_string());
            }
            other => panic!("expected NoExistingAdmission, got {other:?}"),
        }
        assert!(
            driver.input_state(&early_id).is_none(),
            "a refused existing-only admission admits nothing"
        );
        driver.with_dsl_state(|state| {
            assert!(
                !state
                    .admission_idempotency_inputs
                    .contains_key(&key.to_string()),
                "a refused existing-only admission binds no key"
            );
        });

        let first = keyed_prompt("first delivery", &key);
        let first_id = first.id().clone();
        assert!(
            driver
                .accept_input(first)
                .await
                .expect("ordinary admission")
                .is_accepted()
        );
        let redelivery = keyed_prompt("redelivery", &key);
        let redelivery_id = redelivery.id().clone();
        match accept_existing_only(&mut driver, redelivery)
            .await
            .expect("existing-only admission deduplicates")
        {
            crate::accept::AcceptOutcome::Deduplicated { existing_id, .. } => {
                assert_eq!(existing_id, first_id);
            }
            other => panic!("expected Deduplicated, got {other:?}"),
        }
        assert!(driver.input_state(&redelivery_id).is_none());
    }

    /// A store-less runtime releases a terminal input's key binding when it
    /// archives the input. A deduplicate-only redelivery after the archive
    /// refuses and admits nothing: the archive and the lookup both run under
    /// the driver, so the lookup sees the binding or its absence, never both,
    /// and the archived input never runs a second time.
    #[tokio::test]
    async fn existing_only_admission_refuses_once_the_archive_released_the_binding() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("existing-only-archived"));
        let key = IdempotencyKey::new("archived-delivery");
        let first = keyed_prompt("first delivery", &key);
        let first_id = first.id().clone();
        assert!(
            driver
                .accept_input(first)
                .await
                .expect("ordinary admission")
                .is_accepted()
        );
        assert!(
            driver
                .abandon_queued_input(&first_id, InputAbandonReason::Stopped)
                .expect("terminal transition")
        );
        driver
            .archive_terminal_input_after_durable_commit(&first_id)
            .expect("terminal archival");
        driver.with_dsl_state(|state| {
            assert!(
                !state
                    .admission_idempotency_inputs
                    .contains_key(&key.to_string()),
                "the archive released the key binding"
            );
        });

        let redelivery = keyed_prompt("redelivery after the archive", &key);
        let redelivery_id = redelivery.id().clone();
        assert!(matches!(
            accept_existing_only(&mut driver, redelivery).await,
            Err(RuntimeDriverError::NoExistingAdmission { .. })
        ));
        assert!(
            driver.input_state(&redelivery_id).is_none(),
            "the archived input is not admitted a second time"
        );
    }

    /// An input without an idempotency key has no earlier admission to
    /// deduplicate against, so a deduplicate-only admission refuses it.
    #[tokio::test]
    async fn existing_only_admission_refuses_an_input_without_a_key() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("existing-only-keyless"));
        let input = prompt_input("keyless redelivery");
        let input_id = input.id().clone();
        match accept_existing_only(&mut driver, input).await {
            Err(RuntimeDriverError::NoExistingAdmission { key }) => assert!(key.is_empty()),
            other => panic!("expected NoExistingAdmission, got {other:?}"),
        }
        assert!(driver.input_state(&input_id).is_none());
    }

    #[tokio::test]
    async fn a_keyed_external_event_with_a_changed_payload_is_an_idempotency_conflict() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("event-dedup"));
        let event = |status: &str| {
            Input::ExternalEvent(crate::input::ExternalEventInput {
                header: InputHeader {
                    id: InputId::new(),
                    timestamp: chrono::Utc::now(),
                    source: InputOrigin::External {
                        source_name: "webhook".into(),
                    },
                    durability: InputDurability::Durable,
                    visibility: InputVisibility::default(),
                    idempotency_key: Some(IdempotencyKey::new("event-1")),
                    supersession_key: None,
                    correlation_id: None,
                    ingress_context: None,
                    retained_resume: None,
                    authority_association: None,
                    requester: None,
                },
                event_type: "build".into(),
                payload: serde_json::json!({ "status": status }),
                blocks: None,
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                render_metadata: None,
                objective_id: None,
            })
        };
        let first = event("green");
        let first_id = first.id().clone();
        assert!(driver.accept_input(first).await.unwrap().is_accepted());
        match driver.accept_input(event("green")).await.unwrap() {
            crate::accept::AcceptOutcome::Deduplicated { existing_id, .. } => {
                assert_eq!(existing_id, first_id);
            }
            other => panic!("the same event replays as a dedupe, got {other:?}"),
        }
        match driver.accept_input(event("red")).await {
            Err(RuntimeDriverError::InputIdempotencyConflict { existing_id }) => {
                assert_eq!(existing_id, first_id);
            }
            other => panic!("a changed payload under the key must conflict, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn admission_validation_rejection_class_is_generated() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("validation-authority"));

        let mut input = prompt_input("derived prompt");
        let input_id = input.id().clone();
        if let Input::Prompt(prompt) = &mut input {
            prompt.header.durability = InputDurability::Derived;
        }

        let generated_reason = driver
            .resolve_admission_validation(
                &input_id,
                AdmissionValidationFacts {
                    input_kind: input.kind(),
                    input_origin: &input.header().source,
                    durability: input.header().durability,
                    peer_handling_mode_valid: true,
                    peer_response_terminal_structurally_valid: true,
                    peer_response_terminal_observed_status:
                        mm_dsl::PeerResponseTerminalObservedStatus::NotPeerTerminal,
                },
            )
            .expect("generated validation feedback should resolve");
        assert_eq!(
            generated_reason,
            Some(mm_dsl::AdmissionRejectReasonKind::ExternalDerivedDurabilityForbidden),
            "derived operator prompt must reject on the external-derived rule"
        );

        let outcome = driver.accept_input(input).await.unwrap();
        match outcome {
            crate::accept::AcceptOutcome::Rejected {
                reason: crate::accept::RejectReason::DurabilityViolation { detail },
            } => {
                assert!(
                    !detail.is_empty(),
                    "shell detail should describe the raw validation error"
                );
            }
            other => panic!("expected generated rejection class, got {other:?}"),
        }
        assert!(
            driver.input_state(&input_id).is_none(),
            "rejected inputs must not enter the shell ledger"
        );
        driver.with_dsl_state(|state| {
            assert!(
                !state.input_phases.contains_key(&input_id.to_string()),
                "rejected inputs must not create lifecycle machine facts"
            );
        });
    }

    #[test]
    fn admission_validation_durability_reasons_are_machine_emitted() {
        use crate::identifiers::InputKind;
        use mm_dsl::AdmissionRejectReasonKind as Reason;

        let driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("validation-reasons"));

        let operator = InputOrigin::Operator;
        let system = InputOrigin::System;
        let flow = InputOrigin::Flow {
            flow_id: "flow-1".into(),
            step_index: 0,
        };
        let peer = InputOrigin::Peer {
            peer_id: "peer-1".into(),
            display_identity: None,
            runtime_id: None,
        };
        let external = InputOrigin::External {
            source_name: "webhook".into(),
        };

        let cases: Vec<(InputKind, &InputOrigin, InputDurability, Option<Reason>)> = vec![
            // External-ingress origins cannot submit derived inputs at all.
            (
                InputKind::Prompt,
                &operator,
                InputDurability::Derived,
                Some(Reason::ExternalDerivedDurabilityForbidden),
            ),
            (
                InputKind::PeerMessage,
                &peer,
                InputDurability::Derived,
                Some(Reason::ExternalDerivedDurabilityForbidden),
            ),
            (
                InputKind::ExternalEvent,
                &external,
                InputDurability::Derived,
                Some(Reason::ExternalDerivedDurabilityForbidden),
            ),
            (
                InputKind::Continuation,
                &operator,
                InputDurability::Derived,
                Some(Reason::ExternalDerivedDurabilityForbidden),
            ),
            // Internal origins may not derive these input kinds.
            (
                InputKind::Prompt,
                &system,
                InputDurability::Derived,
                Some(Reason::DerivedDurabilityForbiddenForInputKind),
            ),
            (
                InputKind::PeerMessage,
                &system,
                InputDurability::Derived,
                Some(Reason::DerivedDurabilityForbiddenForInputKind),
            ),
            (
                InputKind::PeerRequest,
                &system,
                InputDurability::Derived,
                Some(Reason::DerivedDurabilityForbiddenForInputKind),
            ),
            (
                InputKind::PeerResponseTerminal,
                &system,
                InputDurability::Derived,
                Some(Reason::DerivedDurabilityForbiddenForInputKind),
            ),
            (
                InputKind::FlowStep,
                &flow,
                InputDurability::Derived,
                Some(Reason::DerivedDurabilityForbiddenForInputKind),
            ),
            // Internal origins may derive reconstructable input kinds.
            (
                InputKind::PeerResponseProgress,
                &system,
                InputDurability::Derived,
                None,
            ),
            (
                InputKind::ExternalEvent,
                &system,
                InputDurability::Derived,
                None,
            ),
            (
                InputKind::Operation,
                &system,
                InputDurability::Derived,
                None,
            ),
            // Durable/Ephemeral are always authorized.
            (InputKind::Prompt, &operator, InputDurability::Durable, None),
            (
                InputKind::Prompt,
                &operator,
                InputDurability::Ephemeral,
                None,
            ),
        ];

        for (input_kind, input_origin, durability, expected) in cases {
            let input_id = InputId::new();
            let resolved = driver
                .resolve_admission_validation(
                    &input_id,
                    AdmissionValidationFacts {
                        input_kind,
                        input_origin,
                        durability,
                        peer_handling_mode_valid: true,
                        peer_response_terminal_structurally_valid: true,
                        peer_response_terminal_observed_status:
                            mm_dsl::PeerResponseTerminalObservedStatus::NotPeerTerminal,
                    },
                )
                .expect("generated validation must resolve");
            assert_eq!(
                resolved, expected,
                "machine-emitted reason mismatch for {input_kind:?}/{input_origin:?}/{durability:?}"
            );
        }
    }

    #[tokio::test]
    async fn consume_on_accept_terminal_outcome_is_machine_owned() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("consume-on-accept-terminal"));

        let input = operation_input();
        let input_id = input.id().clone();
        let outcome = driver.accept_input(input).await.unwrap();

        match outcome {
            crate::accept::AcceptOutcome::Accepted { seed, .. } => {
                assert_eq!(seed.phase, InputLifecycleState::Consumed);
                assert_eq!(
                    seed.terminal_outcome,
                    Some(InputTerminalOutcome::Consumed),
                    "accepted result must project terminal outcome from generated machine state"
                );
            }
            other => panic!("expected consume-on-accept accepted outcome, got {other:?}"),
        }
        assert_eq!(
            driver.input_terminal_outcome(&input_id),
            Some(InputTerminalOutcome::Consumed)
        );
        driver.with_dsl_state(|state| {
            assert_eq!(
                state.input_terminal_kind.get(&input_id.to_string()),
                Some(&mm_dsl::InputTerminalKind::Consumed),
                "ConsumeOnAccept must write generated terminal kind"
            );
        });
    }

    #[tokio::test]
    async fn staged_rollback_retry_exhaustion_is_machine_owned() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("rollback-resolution"));

        let input = prompt_input("retry me");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();

        let run_id = RunId::new();
        driver
            .contract_begin_run_authority(run_id.clone())
            .expect("runtime run authority should begin through generated DSL");

        for attempt in 1..3 {
            driver
                .machine_realize_stage_batch(std::slice::from_ref(&input_id), &run_id)
                .unwrap();
            assert_eq!(driver.input_attempt_count(&input_id), attempt);

            driver
                .rollback_staged(std::slice::from_ref(&input_id))
                .unwrap();
            assert_eq!(
                driver.input_phase(&input_id),
                Some(InputLifecycleState::Queued),
                "machine should requeue while generated retry policy has attempts remaining"
            );
            assert_eq!(driver.input_terminal_outcome(&input_id), None);
        }

        driver
            .machine_realize_stage_batch(std::slice::from_ref(&input_id), &run_id)
            .unwrap();
        assert_eq!(driver.input_attempt_count(&input_id), 3);
        driver
            .rollback_staged(std::slice::from_ref(&input_id))
            .unwrap();

        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::Abandoned)
        );
        assert_eq!(
            driver.input_terminal_outcome(&input_id),
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 3 },
            })
        );
        assert!(!driver.has_queued_input(&input_id));
    }

    #[tokio::test]
    async fn stage_input_removes_machine_owned_queue_membership() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("stage-authority"));
        let input = prompt_input("stage me");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();

        let run_id = RunId::new();
        driver.contract_begin_run_authority(run_id.clone()).unwrap();
        driver
            .machine_realize_stage_batch(std::slice::from_ref(&input_id), &run_id)
            .unwrap();

        assert!(driver.dsl_queue_lane().is_empty());
        assert!(driver.queue_lane().is_empty());
    }

    #[tokio::test]
    async fn authorized_hydration_rejects_non_prefix_batch() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("queue-authority-prefix"));
        let first = prompt_input("first");
        driver.accept_input(first).await.unwrap();
        let second = prompt_input("second");
        let second_id = second.id().clone();
        driver.accept_input(second).await.unwrap();
        let batch =
            crate::meerkat_machine::driver::test_authorized_runtime_loop_batch(vec![second_id]);

        let err = driver
            .hydrate_authorized_batch(&batch)
            .expect_err("a non-prefix batch must fail closed");
        assert!(
            matches!(&err, RuntimeDriverError::Internal(message) if message.contains("machine-owned lane prefix")),
            "unexpected queue authority error: {err:?}"
        );
    }

    #[tokio::test]
    async fn authorized_hydration_rejects_missing_ledger_payload() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("queue-authority-payload"));
        let input = prompt_input("authorized");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();
        driver
            .ledger
            .get_mut(&input_id)
            .expect("accepted ledger state")
            .persisted_input = None;
        let batch =
            crate::meerkat_machine::driver::test_authorized_runtime_loop_batch(vec![input_id]);

        let err = driver
            .hydrate_authorized_batch(&batch)
            .expect_err("a missing authoritative payload must fail closed");
        assert!(
            matches!(&err, RuntimeDriverError::Internal(message) if message.contains("without a persisted payload")),
            "unexpected queue payload error: {err:?}"
        );
    }

    #[tokio::test]
    async fn recovery_applied_stays_applied() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("recovery-applied"));

        let input = prompt_input("hello");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();

        let run_id = RunId::new();
        driver.contract_begin_run_authority(run_id.clone()).unwrap();
        driver
            .machine_realize_stage_batch(std::slice::from_ref(&input_id), &run_id)
            .unwrap();
        driver.apply_input(&input_id, &run_id).unwrap();

        let report = driver.recover_ephemeral().unwrap();
        assert_eq!(report.inputs_recovered, 1);
        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::AppliedPendingConsumption)
        );
        driver.validate_queue_payloads("test recovery").unwrap();
    }

    /// A run input awaits its boundary from staging until the boundary
    /// consumes it, read from the generated phase: queued input does not
    /// count, a staged or applied one does, and a consumed one no longer does.
    #[tokio::test]
    async fn run_input_awaits_boundary_follows_the_generated_phase() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("awaits-boundary"));
        assert!(
            !driver.run_input_awaits_boundary().unwrap(),
            "no input at all"
        );

        let input = prompt_input("the turn");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();
        let queued = prompt_input("queued behind it");
        driver.accept_input(queued).await.unwrap();
        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::Queued)
        );
        assert!(
            !driver.run_input_awaits_boundary().unwrap(),
            "queued input has not been taken up by a run"
        );

        let run_id = RunId::new();
        driver
            .contract_begin_run_authority(run_id.clone())
            .expect("runtime run authority should begin through generated DSL");
        driver
            .machine_realize_stage_batch(std::slice::from_ref(&input_id), &run_id)
            .unwrap();
        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::Staged)
        );
        assert!(driver.run_input_awaits_boundary().unwrap(), "staged");

        driver.apply_input(&input_id, &run_id).unwrap();
        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::AppliedPendingConsumption)
        );
        assert!(
            driver.run_input_awaits_boundary().unwrap(),
            "applied, not consumed"
        );

        driver
            .consume_inputs(std::slice::from_ref(&input_id), &run_id)
            .unwrap();
        assert_eq!(
            driver.input_phase(&input_id),
            Some(InputLifecycleState::Consumed)
        );
        assert!(
            !driver.run_input_awaits_boundary().unwrap(),
            "consumed by its boundary; the other input is only queued"
        );
    }

    /// A ledger row without its generated phase is an error, never "no run
    /// input awaits a boundary".
    #[tokio::test]
    async fn run_input_awaits_boundary_refuses_a_missing_generated_phase() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("awaits-boundary-missing"));
        let input = prompt_input("phase lost");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();
        {
            let mut authority = driver.dsl.lock();
            let mut state = authority.state().clone();
            state.input_phases.remove(&input_id.to_string());
            *authority = super::recover_ingress_dsl_authority(state);
        }
        let error = driver
            .run_input_awaits_boundary()
            .expect_err("a missing generated phase is not an answer");
        assert!(
            matches!(error, RuntimeDriverError::Internal(ref reason) if reason.contains(&input_id.to_string())),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn missing_input_lifecycle_authority_fails_terminality_closed() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("missing-input-authority"));

        let input = prompt_input("missing authority");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();
        {
            let mut authority = driver.dsl.lock();
            let mut state = authority.state().clone();
            state.input_phases.remove(&input_id.to_string());
            *authority = super::recover_ingress_dsl_authority(state);
        }

        let err = driver
            .input_is_terminal_by_authority(&input_id)
            .expect_err("missing machine lifecycle authority must fail closed");
        assert!(
            matches!(&err, RuntimeDriverError::Internal(message) if message.contains("missing generated input lifecycle authority")),
            "unexpected terminality error: {err:?}"
        );
        assert!(
            driver.active_input_ids().is_empty(),
            "active-input projection must not fabricate non-terminal truth without generated authority"
        );

        let err = driver
            .machine_realize_stage_batch(std::slice::from_ref(&input_id), &RunId::new())
            .expect_err("staging must not synthesize a queued phase without machine authority");
        assert!(
            matches!(&err, RuntimeDriverError::Internal(message) if message.contains("generated input lifecycle phase missing before staging")),
            "unexpected staging error: {err:?}"
        );
    }

    #[tokio::test]
    async fn cancelled_peer_response_terminal_rejects_and_cleans_pending_via_machine() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("cancelled-peer-terminal"));
        let peer_id = "550e8400-e29b-41d4-a716-446655440000";
        let request_uuid = uuid::Uuid::parse_str("018f6f79-7a82-7c4e-a552-a3b86f9630f1").unwrap();
        let request_id = meerkat_core::PeerCorrelationId::from_uuid(request_uuid);
        // Without a registered session the machine records no request, and
        // the cleanup assertion below would hold whatever the rejection did.
        driver
            .ensure_contract_session_authority()
            .expect("generated session registration");
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::PeerRequestSent {
                    corr_id: request_id.into(),
                    addressee: mm_dsl::PeerId(peer_id.to_string()),
                },
                "PeerRequestSent(test)",
            )
            .unwrap();
        driver.with_dsl_state(|state| {
            assert!(
                state
                    .pending_peer_requests
                    .contains_key(&mm_dsl::PeerCorrelationId::from(request_uuid)),
                "the request is pending before the invalid terminal observation"
            );
        });

        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: Some("Analyst".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::ResponseTerminal {
                request_id: request_uuid.to_string(),
                status: meerkat_core::handles::PeerResponseTerminalProjectionStatus::Cancelled,
            }),
            content: meerkat_core::types::ContentInput::Text(String::new()),
            payload: Some(serde_json::json!({"ok": false})),
            handling_mode: None,
            in_reply_to: None,
        });

        let outcome = driver.accept_input(input).await.unwrap();
        match outcome {
            crate::accept::AcceptOutcome::Rejected {
                reason: crate::accept::RejectReason::PeerResponseTerminalInvalid { detail },
            } => assert!(detail.contains("rejected by generated authority")),
            other => panic!("expected generated peer terminal rejection, got {other:?}"),
        }
        driver.with_dsl_state(|state| {
            assert!(
                !state
                    .pending_peer_requests
                    .contains_key(&mm_dsl::PeerCorrelationId::from(request_uuid)),
                "invalid terminal observation must clean pending peer truth through generated authority"
            );
        });
    }

    /// An invalid (cancelled) terminal observation of `request_uuid` whose
    /// admitted signer is `peer_id`.
    fn cancelled_terminal_observation(peer_id: &str, request_uuid: uuid::Uuid) -> Input {
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: peer_id.into(),
                    display_identity: Some("Analyst".into()),
                    runtime_id: None,
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::ResponseTerminal {
                request_id: request_uuid.to_string(),
                status: meerkat_core::handles::PeerResponseTerminalProjectionStatus::Cancelled,
            }),
            content: meerkat_core::types::ContentInput::Text(String::new()),
            payload: Some(serde_json::json!({"ok": false})),
            handling_mode: None,
            in_reply_to: None,
        })
    }

    /// Only the request's addressee can cancel it. An invalid terminal
    /// observation whose admitted signer is another peer is refused as
    /// before, and the generated rejection, guarded on the recorded
    /// addressee, leaves the request pending; the same observation from the
    /// addressee then cancels it.
    #[tokio::test]
    async fn an_invalid_terminal_observation_from_another_peer_leaves_the_request_pending() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("other-peer-cancelled-terminal"));
        let addressee = "550e8400-e29b-41d4-a716-446655440000";
        let other_peer = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
        let request_uuid = uuid::Uuid::parse_str("018f6f79-7a82-7c4e-a552-a3b86f9630f2").unwrap();
        let corr_id = mm_dsl::PeerCorrelationId::from(request_uuid);
        // Without a registered session the machine records no request.
        driver
            .ensure_contract_session_authority()
            .expect("generated session registration");
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::PeerRequestSent {
                    corr_id: corr_id.clone(),
                    addressee: mm_dsl::PeerId(addressee.to_string()),
                },
                "PeerRequestSent(test)",
            )
            .unwrap();
        driver.with_dsl_state(|state| {
            assert!(state.pending_peer_requests.contains_key(&corr_id));
            assert_eq!(
                state.pending_peer_request_addressees.get(&corr_id),
                Some(&mm_dsl::PeerId(addressee.to_string()))
            );
        });

        for (signer, pending_after) in [(other_peer, true), (addressee, false)] {
            let outcome = driver
                .accept_input(cancelled_terminal_observation(signer, request_uuid))
                .await
                .unwrap();
            match outcome {
                crate::accept::AcceptOutcome::Rejected {
                    reason: crate::accept::RejectReason::PeerResponseTerminalInvalid { detail },
                } => assert!(detail.contains("rejected by generated authority")),
                other => panic!("expected generated peer terminal rejection, got {other:?}"),
            }
            driver.with_dsl_state(|state| {
                assert_eq!(
                    state.pending_peer_requests.contains_key(&corr_id),
                    pending_after,
                    "after an invalid terminal observation signed by {signer}, the request is pending: {pending_after}"
                );
                assert_eq!(
                    state.pending_peer_request_addressees.get(&corr_id).cloned(),
                    pending_after.then(|| mm_dsl::PeerId(addressee.to_string())),
                );
            });
        }
    }

    /// Open the unregister drain with `disposition` on the driver's contract
    /// session authority.
    fn begin_unregister_with(
        driver: &mut EphemeralRuntimeDriver,
        queued_inputs: mm_dsl::UnregisterQueuedInputsDisposition,
        requeue_max_age_ms: u64,
    ) {
        let state = driver.dsl.lock().state().clone();
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::BeginUnregisterSession {
                    session_id: state
                        .session_id
                        .clone()
                        .expect("contract session authority is registered"),
                    agent_runtime_id: state.active_runtime_id.clone(),
                    fence_token: state.active_fence_token,
                    generation: state.active_runtime_generation,
                    runtime_epoch_id: state.active_runtime_epoch_id.clone(),
                    queued_inputs,
                    requeue_max_age_ms,
                },
                "BeginUnregisterSession",
            )
            .expect("the unregister drain opens");
    }

    /// A durable queued prompt, an ephemeral queued prompt and a staged
    /// prompt, on a driver with a registered contract session.
    async fn stop_classification_fixture(
        name: &str,
    ) -> (EphemeralRuntimeDriver, InputId, InputId, InputId) {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new(name));
        driver
            .ensure_contract_session_authority()
            .expect("contract session authority");
        let staged = prompt_input("staged by the running turn");
        let staged_id = staged.id().clone();
        driver.accept_input(staged).await.unwrap();
        let run_id = RunId::new();
        driver.contract_begin_run_authority(run_id.clone()).unwrap();
        driver
            .machine_realize_stage_batch(std::slice::from_ref(&staged_id), &run_id)
            .unwrap();
        let durable = prompt_input("queued behind the running turn");
        let durable_id = durable.id().clone();
        driver.accept_input(durable).await.unwrap();
        let mut ephemeral = PromptInput::new("queued and ephemeral", None);
        ephemeral.header.durability = InputDurability::Ephemeral;
        let ephemeral = Input::Prompt(ephemeral);
        let ephemeral_id = ephemeral.id().clone();
        driver.accept_input(ephemeral).await.unwrap();
        (driver, durable_id, ephemeral_id, staged_id)
    }

    /// Under an unregister that began with the requeue disposition, the
    /// generated stop classifier keeps exactly the durable queued prompt:
    /// marked, still queued, payload kept. The ephemeral prompt and the
    /// staged one, which belongs to the running turn, end as stopped.
    #[tokio::test]
    async fn a_requeue_stop_keeps_only_the_eligible_queued_prompt() {
        let (mut driver, durable_id, ephemeral_id, staged_id) =
            stop_classification_fixture("stop-requeue-keeps-eligible").await;
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );

        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        let retained = driver.stop_non_terminal_inputs(&before_exit).unwrap();

        assert_eq!(before_exit, vec![durable_id.clone()]);
        assert_eq!(retained, vec![durable_id.clone()]);
        let kept = driver.ledger.get(&durable_id).expect("kept row");
        assert_eq!(kept.stop_requeue.map(|mark| mark.max_age_ms), Some(900_000));
        assert!(
            kept.persisted_input.is_some(),
            "a kept input keeps its payload"
        );
        assert_eq!(
            driver.input_phase(&durable_id),
            Some(InputLifecycleState::Queued)
        );
        for stopped in [&ephemeral_id, &staged_id] {
            assert_eq!(
                driver.input_terminal_outcome(stopped),
                Some(InputTerminalOutcome::Abandoned {
                    reason: InputAbandonReason::Stopped
                }),
                "{stopped}"
            );
            assert!(driver.ledger.get(stopped).unwrap().stop_requeue.is_none());
        }
    }

    /// Under the stop disposition, and on a stop outside any unregister, the
    /// classifier keeps nothing: every non-terminal input ends as stopped,
    /// exactly as before the requeue disposition existed.
    #[tokio::test]
    async fn a_stopping_unregister_and_a_plain_stop_keep_nothing() {
        for begin in [true, false] {
            let (mut driver, durable_id, ephemeral_id, staged_id) =
                stop_classification_fixture("stop-keeps-nothing").await;
            if begin {
                begin_unregister_with(
                    &mut driver,
                    mm_dsl::UnregisterQueuedInputsDisposition::Stop,
                    0,
                );
            }

            let active = driver.active_input_ids();
            let before_exit = driver.stop_retained_input_ids(&active).unwrap();
            let retained = driver.stop_non_terminal_inputs(&before_exit).unwrap();

            assert!(before_exit.is_empty(), "begin={begin}");
            assert!(retained.is_empty(), "begin={begin}");
            for stopped in [&durable_id, &ephemeral_id, &staged_id] {
                assert_eq!(
                    driver.input_terminal_outcome(stopped),
                    Some(InputTerminalOutcome::Abandoned {
                        reason: InputAbandonReason::Stopped
                    }),
                    "begin={begin} {stopped}"
                );
                assert!(driver.ledger.get(stopped).unwrap().stop_requeue.is_none());
            }
        }
    }

    /// Under the requeue disposition a prompt queued in the steer lane behind
    /// the running turn is not kept: it ends as stopped, unmarked, while the
    /// durable prompt queued in the queue lane is kept.
    #[tokio::test]
    async fn a_requeue_stop_does_not_keep_a_queued_steer_prompt() {
        let (mut driver, durable_id, _, _) =
            stop_classification_fixture("stop-requeue-steer").await;
        let steer = Input::Prompt(PromptInput::new(
            "steer behind the running turn",
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    handling_mode: Some(meerkat_core::types::HandlingMode::Steer),
                    ..Default::default()
                },
            ),
        ));
        let steer_id = steer.id().clone();
        let resolved = driver
            .resolve_admission_with_active_turn_boundary(&steer, true)
            .expect("steer admission behind the running turn");
        driver
            .accept_resolved_input(steer, resolved)
            .await
            .expect("steer accepted");
        assert_eq!(driver.dsl_steer_lane(), vec![steer_id.clone()]);
        assert_eq!(
            driver.input_phase(&steer_id),
            Some(InputLifecycleState::Queued)
        );
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );

        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        let retained = driver.stop_non_terminal_inputs(&before_exit).unwrap();

        assert_eq!(retained, vec![durable_id]);
        assert_eq!(
            driver.input_terminal_outcome(&steer_id),
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::Stopped
            })
        );
        assert!(driver.ledger.get(&steer_id).unwrap().stop_requeue.is_none());
    }

    /// Under the requeue disposition only a prompt is kept: a durable
    /// external event and a directed flow step, both queued behind the
    /// running turn, end as stopped and unmarked, so the directed one keeps
    /// its terminal carrier and the event never runs again.
    #[tokio::test]
    async fn a_requeue_stop_does_not_keep_a_queued_event_or_a_directed_input() {
        let (mut driver, durable_id, _, _) =
            stop_classification_fixture("stop-requeue-event-directed").await;
        let event = Input::ExternalEvent(crate::input::ExternalEventInput {
            header: InputHeader {
                id: InputId::new(),
                timestamp: chrono::Utc::now(),
                source: InputOrigin::External {
                    source_name: "webhook".into(),
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                requester: None,
            },
            event_type: "build".into(),
            payload: serde_json::json!({ "status": "queued" }),
            blocks: None,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            render_metadata: None,
            objective_id: None,
        });
        let event_id = event.id().clone();
        assert!(driver.accept_input(event).await.unwrap().is_accepted());
        let directed_uuid = meerkat_core::time_compat::new_uuid_v7();
        let directed = crate::mob_adapter::create_tracked_flow_step_input(
            "requeue-directed",
            meerkat_core::types::ContentInput::Text("directed work".to_string()),
            "requeue-flow",
            None,
            &directed_uuid.to_string(),
        )
        .expect("tracked flow step");
        let directed_id = directed.id().clone();
        assert!(driver.accept_input(directed).await.unwrap().is_accepted());
        for queued in [&event_id, &directed_id] {
            assert_eq!(
                driver.input_phase(queued),
                Some(InputLifecycleState::Queued),
                "{queued}"
            );
        }
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );

        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        let retained = driver.stop_non_terminal_inputs(&before_exit).unwrap();

        assert_eq!(before_exit, vec![durable_id.clone()]);
        assert_eq!(retained, vec![durable_id]);
        for stopped in [&event_id, &directed_id] {
            assert_eq!(
                driver.input_terminal_outcome(stopped),
                Some(InputTerminalOutcome::Abandoned {
                    reason: InputAbandonReason::Stopped
                }),
                "{stopped}"
            );
            assert!(driver.ledger.get(stopped).unwrap().stop_requeue.is_none());
        }
    }

    /// The stop's mark stays on a kept input until it runs or expires, so
    /// every attachment that still finds it queued checks its age, counted
    /// from the stop, again: a check within the bound leaves it queued and
    /// marked, and a later one, past the bound, selects it for expiry.
    #[tokio::test]
    async fn every_attachment_that_finds_a_kept_input_queued_checks_its_age_again() {
        let (mut driver, durable_id, _, _) =
            stop_classification_fixture("stop-requeue-age-rechecked").await;
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );
        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        assert_eq!(
            driver.stop_non_terminal_inputs(&before_exit).unwrap(),
            vec![durable_id.clone()]
        );
        let stopped_at = driver
            .ledger
            .get(&durable_id)
            .and_then(|state| state.stop_requeue)
            .expect("the stop marks the input it keeps")
            .stopped_at;

        let within = stopped_at + chrono::Duration::milliseconds(900_000);
        assert!(crate::input_state::expired_stop_requeued_inputs(&driver, within).is_empty());
        assert!(
            driver
                .ledger
                .get(&durable_id)
                .is_some_and(|state| state.stop_requeue.is_some()),
            "a check within the bound leaves the mark"
        );
        assert_eq!(
            driver.input_phase(&durable_id),
            Some(InputLifecycleState::Queued)
        );
        let past = stopped_at + chrono::Duration::milliseconds(900_001);
        assert_eq!(
            crate::input_state::expired_stop_requeued_inputs(&driver, past),
            vec![durable_id]
        );
    }

    /// A second graceful requeue stop over an input an earlier one kept,
    /// before any start ran it, marks it again: the second stop's time and
    /// max age replace the earlier mark, which is not kept. So the input's
    /// age counts from the last stop that kept it, and the max age bounds
    /// that last outage alone, however long before it the input was admitted
    /// or first kept. RED before: the age counted from the input's admission,
    /// so the input, admitted 20 minutes back, was over the second stop's
    /// 10-minute max age the moment that stop kept it.
    #[tokio::test]
    async fn a_second_requeue_stop_marks_a_kept_input_again_from_its_own_time() {
        let (mut driver, durable_id, _, _) =
            stop_classification_fixture("stop-requeue-second-stop").await;
        // Admitted 20 minutes ago and kept by a first stop 10 minutes ago
        // with a 15-minute max age, as the next registration recovers it.
        let now = Utc::now();
        let first_stop = now - chrono::Duration::minutes(10);
        {
            let row = driver.ledger.get_mut(&durable_id).expect("the kept row");
            let admitted_at = now - chrono::Duration::minutes(20);
            row.persisted_input
                .as_mut()
                .expect("a kept input keeps its payload")
                .header_mut()
                .timestamp = admitted_at;
            row.created_at = admitted_at;
            row.stop_requeue = Some(crate::input_state::StopRequeueMark {
                stopped_at: first_stop,
                max_age_ms: 900_000,
            });
        }

        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            600_000,
        );
        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        assert_eq!(
            driver.stop_non_terminal_inputs(&before_exit).unwrap(),
            vec![durable_id.clone()],
            "the second stop keeps the input again"
        );
        let mark = driver
            .ledger
            .get(&durable_id)
            .and_then(|state| state.stop_requeue)
            .expect("the second stop marks the input");
        assert!(
            mark.stopped_at >= now && mark.max_age_ms == 600_000,
            "the second stop's time and max age replace the first stop's mark: {mark:?}"
        );

        // Fifteen minutes after the first stop is five minutes into the
        // second outage: the first stop's mark no longer counts.
        let first_bound = first_stop + chrono::Duration::milliseconds(900_001);
        assert!(
            crate::input_state::expired_stop_requeued_inputs(&driver, first_bound).is_empty(),
            "past the first stop's max age, the input is inside the second's"
        );
        let within = mark.stopped_at + chrono::Duration::milliseconds(600_000);
        assert!(
            crate::input_state::expired_stop_requeued_inputs(&driver, within).is_empty(),
            "at the second stop's max age, counted from that stop, the input still runs"
        );
        let past = mark.stopped_at + chrono::Duration::milliseconds(600_001);
        assert_eq!(
            crate::input_state::expired_stop_requeued_inputs(&driver, past),
            vec![durable_id],
            "past it, the input expires"
        );
    }

    /// A requeue stop that suspends the in-flight run marks it resumable
    /// before its first classification: the stop then keeps the run's staged
    /// input bound to it with the stop's mark, and the verdicts before and
    /// after the executor's exit agree, so the stop neither stages a carrier
    /// for that input nor refuses. Outside a requeue stop, or for a session
    /// without durable rounds, the machine refuses the suspension. Unrun:
    /// written while Cargo is not run.
    #[tokio::test]
    async fn a_suspended_run_is_marked_before_the_stop_classifies_and_keeps_its_inputs() {
        use crate::meerkat_machine::driver::{DriverEntry, machine_suspend_run_for_stop};
        let requeue_stop = mm_dsl::RunSuspensionCause::RequeueStop;

        let (driver, durable_id, ephemeral_id, staged_id) =
            stop_classification_fixture("suspend-before-classification").await;
        let run_id = driver
            .current_run_id()
            .expect("the fixture's run is current");
        let mut entry = DriverEntry::Ephemeral(driver);
        assert!(
            !machine_suspend_run_for_stop(&mut entry, &run_id, true, requeue_stop)
                .expect("the machine answers"),
            "no requeue stop is draining"
        );
        let DriverEntry::Ephemeral(mut driver) = entry else {
            panic!("the entry stays ephemeral");
        };
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );
        let mut entry = DriverEntry::Ephemeral(driver);
        assert!(
            !machine_suspend_run_for_stop(&mut entry, &run_id, false, requeue_stop)
                .expect("the machine answers"),
            "a session without durable rounds is not suspended"
        );
        assert!(
            machine_suspend_run_for_stop(&mut entry, &run_id, true, requeue_stop)
                .expect("the machine answers")
        );
        let DriverEntry::Ephemeral(mut driver) = entry else {
            panic!("the entry stays ephemeral");
        };
        assert_eq!(driver.current_run_id(), None);
        assert_eq!(
            driver.with_dsl_state(|state| state.resumable_run_id.clone()),
            Some(mm_dsl::RunId::from_domain(&run_id))
        );

        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        assert!(before_exit.contains(&staged_id), "{before_exit:?}");
        assert!(before_exit.contains(&durable_id), "{before_exit:?}");
        assert!(!before_exit.contains(&ephemeral_id), "{before_exit:?}");
        let retained = driver
            .stop_non_terminal_inputs(&before_exit)
            .expect("the verdicts agree before and after the exit");
        assert_eq!(retained.len(), before_exit.len());
        assert_eq!(
            driver.input_phase(&staged_id),
            Some(InputLifecycleState::Staged)
        );
        assert_eq!(driver.input_last_run_id(&staged_id), Some(run_id));
        assert!(
            driver
                .ledger
                .get(&staged_id)
                .unwrap()
                .stop_requeue
                .is_some()
        );
    }

    /// A stop recorded on a run a store fence gap suspended stands at a
    /// graceful requeue stop that begins later: the stop classifier keeps
    /// none of the stopped run's inputs (they end under the stop) and still
    /// keeps the session's eligible queued prompt. The resumed-run plan
    /// refuses the stopped run as well (it mirrors `ResumeRun`'s
    /// `run_not_stopped`). Before, the requeue stop kept the stopped run's
    /// input bound for the next start, whose fresh machine resumed the run.
    /// Unrun: written while Cargo is not run.
    #[tokio::test]
    async fn a_requeue_stop_keeps_no_input_of_a_suspended_run_whose_stop_was_asked() {
        use crate::meerkat_machine::driver::{DriverEntry, machine_suspend_run_for_stop};
        use crate::meerkat_machine::dsl::command_capabilities::AuthorizedResumedRun;

        let (mut driver, durable_id, _ephemeral_id, staged_id) =
            stop_classification_fixture("stopped-suspended-run-requeue").await;
        let run_id = driver
            .current_run_id()
            .expect("the fixture's run is current");
        let dsl_run = mm_dsl::RunId::from_domain(&run_id);
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::StartConversationRun {
                    run_id: dsl_run.clone(),
                    primitive_kind: mm_dsl::TurnPrimitiveKind::ConversationTurn,
                    admitted_content_shape: mm_dsl::ContentShape::Conversation,
                    vision_enabled: false,
                    image_tool_results_enabled: false,
                    max_extraction_retries: 0,
                },
                "StartConversationRun",
            )
            .expect("the run's turn starts");
        let mut entry = DriverEntry::Ephemeral(driver);
        assert!(
            machine_suspend_run_for_stop(
                &mut entry,
                &run_id,
                true,
                mm_dsl::RunSuspensionCause::FenceGap
            )
            .expect("the machine answers"),
            "a fence gap suspends the run"
        );
        let DriverEntry::Ephemeral(mut driver) = entry else {
            panic!("the entry stays ephemeral");
        };
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::StopCurrentRunForRun {
                    run_id: dsl_run.clone(),
                },
                "StopCurrentRunForRun",
            )
            .expect("a stop of the suspended run is recorded");
        assert!(
            driver.with_dsl_state(|state| {
                AuthorizedResumedRun::authorize_resumed_run_from_state(state, &dsl_run).is_none()
            }),
            "the resumed-run plan refuses a run whose stop was asked"
        );

        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );
        let active = driver.active_input_ids();
        let retained = driver.stop_retained_input_ids(&active).unwrap();
        assert!(
            !retained.contains(&staged_id),
            "the stopped run's input is not kept for the next start: {retained:?}"
        );
        assert!(
            retained.contains(&durable_id),
            "the eligible queued prompt is still kept: {retained:?}"
        );
    }

    /// A store fence gap suspends the in-flight run outside any stop: the
    /// run stops being current and is marked resumable, and its staged input
    /// keeps its phase, its run and its stage attempts, with no stop mark.
    /// A requeue stop's cause is refused outside a stop, a fence gap is
    /// refused while the registration drains for its unregister, and a
    /// session without durable rounds is not suspended. Unrun: written while
    /// Cargo is not run.
    #[tokio::test]
    async fn a_fence_gap_suspends_the_run_outside_a_stop_and_keeps_its_input_bound() {
        use crate::meerkat_machine::driver::{DriverEntry, machine_suspend_run_for_stop};
        let fence_gap = mm_dsl::RunSuspensionCause::FenceGap;

        let (mut driver, _durable_id, _ephemeral_id, staged_id) =
            stop_classification_fixture("fence-gap-suspension").await;
        let run_id = driver
            .current_run_id()
            .expect("the fixture's run is current");
        // The gap comes once the run's turn is under way.
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::StartConversationRun {
                    run_id: mm_dsl::RunId::from_domain(&run_id),
                    primitive_kind: mm_dsl::TurnPrimitiveKind::ConversationTurn,
                    admitted_content_shape: mm_dsl::ContentShape::Conversation,
                    vision_enabled: false,
                    image_tool_results_enabled: false,
                    max_extraction_retries: 0,
                },
                "StartConversationRun",
            )
            .expect("the run's turn starts");
        assert_eq!(
            driver.with_dsl_state(|state| state.turn_phase),
            mm_dsl::TurnPhase::ApplyingPrimitive,
            "the run's turn is under way when the gap comes"
        );
        let attempts_before = driver.with_dsl_state(|state| state.input_attempt_counts.clone());
        let mut entry = DriverEntry::Ephemeral(driver);
        assert!(
            !machine_suspend_run_for_stop(
                &mut entry,
                &run_id,
                true,
                mm_dsl::RunSuspensionCause::RequeueStop
            )
            .expect("the machine answers"),
            "a requeue stop's suspension needs a stop that requeues"
        );
        assert!(
            !machine_suspend_run_for_stop(&mut entry, &run_id, false, fence_gap)
                .expect("the machine answers"),
            "a session without durable rounds is not suspended"
        );
        assert!(
            machine_suspend_run_for_stop(&mut entry, &run_id, true, fence_gap)
                .expect("the machine answers"),
            "a fence gap suspends the run outside any stop"
        );
        let DriverEntry::Ephemeral(driver) = entry else {
            panic!("the entry stays ephemeral");
        };
        assert_eq!(driver.current_run_id(), None);
        assert_eq!(
            driver.with_dsl_state(|state| state.resumable_run_id.clone()),
            Some(mm_dsl::RunId::from_domain(&run_id))
        );
        assert_eq!(
            driver.with_dsl_state(|state| state.turn_phase),
            mm_dsl::TurnPhase::Ready,
            "the resume can start the run's turn again"
        );
        assert_eq!(
            driver.input_phase(&staged_id),
            Some(InputLifecycleState::Staged)
        );
        assert_eq!(driver.input_last_run_id(&staged_id), Some(run_id));
        assert_eq!(
            driver.with_dsl_state(|state| state.input_attempt_counts.clone()),
            attempts_before,
            "no stage attempt is spent on the suspension"
        );
        assert!(
            driver
                .ledger
                .get(&staged_id)
                .unwrap()
                .stop_requeue
                .is_none(),
            "a fence gap is no stop: the input carries no stop mark"
        );

        let (mut driver, _, _, _) = stop_classification_fixture("fence-gap-while-draining").await;
        let run_id = driver
            .current_run_id()
            .expect("the fixture's run is current");
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );
        let mut entry = DriverEntry::Ephemeral(driver);
        assert!(
            !machine_suspend_run_for_stop(&mut entry, &run_id, true, fence_gap)
                .expect("the machine answers"),
            "a draining registration suspends only for its stop"
        );
    }

    /// A resumed run's start clears the requeue marks a graceful stop left on
    /// its inputs, so a later crash of the run is never read as an expired
    /// stop; inputs without a mark are left alone. Unrun: written while Cargo
    /// is not run.
    #[tokio::test]
    async fn a_resumed_runs_start_clears_the_stop_marks_of_its_inputs() {
        let (mut driver, durable_id, ephemeral_id, _) =
            stop_classification_fixture("resumed-run-clears-stop-marks").await;
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );
        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        assert_eq!(
            driver.stop_non_terminal_inputs(&before_exit).unwrap(),
            vec![durable_id.clone()]
        );
        assert!(driver.any_stop_requeue_mark(std::slice::from_ref(&durable_id)));

        let both = [durable_id.clone(), ephemeral_id.clone()];
        assert_eq!(
            driver.clear_stop_requeue_marks(&both),
            vec![durable_id.clone()]
        );
        assert!(!driver.any_stop_requeue_mark(&both));
        assert!(
            driver.clear_stop_requeue_marks(&both).is_empty(),
            "a cleared mark is cleared once"
        );
    }

    /// Under the requeue disposition a durable prompt bound to an objective
    /// is not kept, even when queued in the queue lane: it ends as stopped
    /// and unmarked, as under the stop disposition. A member's kickoff has
    /// exactly this shape (an operator prompt whose turn metadata carries
    /// only its objective), and the mob records the kickoff's outcome in the
    /// stopping process, so a kept kickoff would run after a restart that
    /// record already calls failed.
    #[tokio::test]
    async fn a_requeue_stop_does_not_keep_a_queued_objective_bound_prompt() {
        let (mut driver, durable_id, _, _) =
            stop_classification_fixture("stop-requeue-objective-bound").await;
        let metadata = meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
            transcript_identity: meerkat_core::types::TranscriptMessageIdentity {
                objective_id: Some(meerkat_core::interaction::ObjectiveId::new()),
                ..Default::default()
            },
            ..Default::default()
        };
        let bound = Input::Prompt(PromptInput::new(
            "kickoff queued behind the running turn",
            Some(metadata),
        ));
        let bound_id = bound.id().clone();
        assert!(driver.accept_input(bound).await.unwrap().is_accepted());
        assert_eq!(
            driver.input_phase(&bound_id),
            Some(InputLifecycleState::Queued)
        );
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );

        let active = driver.active_input_ids();
        let before_exit = driver.stop_retained_input_ids(&active).unwrap();
        let retained = driver.stop_non_terminal_inputs(&before_exit).unwrap();

        assert_eq!(retained, vec![durable_id]);
        assert_eq!(
            driver.input_terminal_outcome(&bound_id),
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::Stopped
            })
        );
        assert!(driver.ledger.get(&bound_id).unwrap().stop_requeue.is_none());
    }

    /// The stop refuses, before it changes any input, when its verdicts
    /// differ from the set the classifier retained before the executor's
    /// exit, whose complement got the runless carriers: a kept input with a
    /// carrier, or a stopped one without, is never committed.
    #[tokio::test]
    async fn a_stop_whose_verdicts_differ_from_the_pre_exit_set_changes_nothing() {
        let (mut driver, durable_id, ephemeral_id, staged_id) =
            stop_classification_fixture("stop-verdicts-must-agree").await;
        begin_unregister_with(
            &mut driver,
            mm_dsl::UnregisterQueuedInputsDisposition::Requeue,
            900_000,
        );

        for claimed_before_exit in [Vec::new(), vec![durable_id.clone(), ephemeral_id.clone()]] {
            let error = driver
                .stop_non_terminal_inputs(&claimed_before_exit)
                .expect_err("differing verdicts are refused");
            assert!(
                error.to_string().contains("the stop classifier retained"),
                "{error}"
            );
            for untouched in [&durable_id, &ephemeral_id] {
                assert_eq!(
                    driver.input_phase(untouched),
                    Some(InputLifecycleState::Queued),
                    "{untouched}"
                );
                assert!(driver.ledger.get(untouched).unwrap().stop_requeue.is_none());
            }
            assert_eq!(driver.input_terminal_outcome(&staged_id), None);
        }
    }

    /// The generated begin refuses a requeue without a max age and a stop
    /// with one, so the disposition and its max age always agree.
    #[tokio::test]
    async fn the_unregister_disposition_and_its_max_age_must_agree() {
        for (queued_inputs, max_age_ms) in [
            (mm_dsl::UnregisterQueuedInputsDisposition::Requeue, 0),
            (mm_dsl::UnregisterQueuedInputsDisposition::Stop, 60_000),
        ] {
            let mut driver =
                EphemeralRuntimeDriver::new(LogicalRuntimeId::new("unregister-disposition-shape"));
            driver
                .ensure_contract_session_authority()
                .expect("contract session authority");
            let state = driver.dsl.lock().state().clone();
            let refused = driver.dsl_apply(
                mm_dsl::MeerkatMachineInput::BeginUnregisterSession {
                    session_id: state.session_id.clone().unwrap(),
                    agent_runtime_id: state.active_runtime_id.clone(),
                    fence_token: state.active_fence_token,
                    generation: state.active_runtime_generation,
                    runtime_epoch_id: state.active_runtime_epoch_id.clone(),
                    queued_inputs,
                    requeue_max_age_ms: max_age_ms,
                },
                "BeginUnregisterSession",
            );
            assert!(refused.is_err(), "{queued_inputs:?} with {max_age_ms}");
        }
    }

    #[tokio::test]
    async fn abandon_all_non_terminal_projects_generated_terminal_outcome() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("abandon-projection"));
        let input = prompt_input("abandon me");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();

        let abandoned = driver
            .abandon_all_non_terminal(InputAbandonReason::Stopped)
            .unwrap();

        assert_eq!(abandoned, 1);
        assert_eq!(
            driver.input_terminal_outcome(&input_id),
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::Stopped
            }),
            "generated machine projection is the only terminal-outcome owner"
        );
    }

    /// The archive step holds each row's audit buffer from its last check
    /// until it closed the buffer. The generated archive needs the machine
    /// authority, so while the test holds that, the step is past its last
    /// check and before the row's removal: an append made then waits, and is
    /// refused once the row is archived.
    #[tokio::test]
    async fn an_audit_append_during_the_terminal_archive_waits_and_is_refused() {
        use crate::input_audit::tests::{audit_buffer_is_held, try_stage_refusal_after_row_write};

        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("archive-holds-audit"));
        let input = prompt_input("archive me");
        let input_id = input.id().clone();
        driver.accept_input(input).await.unwrap();
        driver
            .abandon_all_non_terminal(InputAbandonReason::Stopped)
            .unwrap();
        let live = driver
            .ledger()
            .get(&input_id)
            .expect("terminal row")
            .authorization_audit
            .clone();
        assert!(live.is_empty());
        let committed = [(
            input_id.clone(),
            live.freeze_for_persistence().expect("no record"),
        )];
        assert_eq!(
            driver
                .archivable_terminal_input_ids_in(std::slice::from_ref(&input_id))
                .expect("terminal row"),
            vec![input_id.clone()]
        );
        let session_id = meerkat_core::types::SessionId::new();
        let run_id = RunId::new();
        let authority = driver.shared_dsl_authority();
        let (answered, answer) = std::sync::mpsc::channel();
        let archived = std::thread::scope(|threads| {
            let machine_held = authority.lock().expect("generated owner");
            let archive =
                threads.spawn(|| driver.archive_terminal_inputs_with_committed_audit(&committed));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !audit_buffer_is_held(&live) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the archive holds the row's audit buffer while the generated archive runs"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            threads.spawn(|| {
                answered
                    .send(try_stage_refusal_after_row_write(
                        &live,
                        &input_id,
                        &session_id,
                        &run_id,
                    ))
                    .expect("the test waits for the answer");
            });
            assert_eq!(
                answer
                    .recv_timeout(std::time::Duration::from_millis(100))
                    .map(|appended| appended.is_ok()),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout),
                "the append waits while the archive holds the buffer"
            );
            drop(machine_held);
            archive.join().expect("archive thread")
        });
        assert_eq!(
            archived.expect("the held archive"),
            super::CommittedAuditArchive::Archived
        );
        assert!(driver.ledger().get(&input_id).is_none());
        assert!(
            answer
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("the append returns once the archive released the buffer")
                .is_err(),
            "the archived row's audit buffer refuses the record"
        );
        assert!(live.is_empty());
    }

    #[tokio::test]
    async fn dsl_preview_preserves_poisoned_live_authority_and_generated_guards() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("poisoned-preview"));
        driver
            .ensure_contract_session_authority()
            .expect("actual generated contract-session registration");
        let input = prompt_input("retain the actual queued input");
        let input_id = input.id().clone();
        driver
            .accept_input(input)
            .await
            .expect("actual tracked input");
        let binding = "exact-original-association".repeat(256);
        let batch = "exact-original-participants".repeat(256);
        // Opaque equality facts confer no authentication or permission.
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::BindInputAuthority {
                    input_id: input_id.to_string(),
                    authority_binding: binding.clone(),
                    authority_batch_key: batch.clone(),
                },
                "BindInputAuthority(poisoned preview fixture)",
            )
            .expect("bind the actual tracked input");
        // Consume the original admission signal through the actual loop seam.
        // A later preview must return its effect without publishing that signal.
        let _ = driver.take_post_admission_signal();
        let before = driver.with_dsl_state(Clone::clone);
        let signal_before = driver.post_admission_signal();
        assert_eq!(signal_before, super::PostAdmissionSignal::None);
        let authority = driver.shared_dsl_authority();
        for poison in [false, true] {
            if poison {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _guard = authority.lock().expect("healthy fixture mutex");
                    panic!("deliberate valid-state preview fixture poison");
                }));
                assert!(result.is_err());
                assert!(authority.is_poisoned());
            }
            let effects = driver
                .dsl_preview(
                    mm_dsl::MeerkatMachineInput::AcceptWithCompletion {
                        input_id: mm_dsl::InputId::from_domain(&input_id),
                        request_immediate_processing: true,
                        interrupt_yielding: false,
                        wake_if_idle: false,
                    },
                    "AcceptWithCompletion(valid live preview)",
                )
                .expect("valid healthy or poisoned preview");
            assert!(effects.iter().any(|effect| matches!(
                effect,
                mm_dsl::MeerkatMachineEffect::PostAdmissionSignal {
                    signal: mm_dsl::PostAdmissionSignalKind::RequestImmediateProcessing,
                }
            )));
            assert_eq!(driver.with_dsl_state(Clone::clone), before);
            assert_eq!(driver.post_admission_signal(), signal_before);
            let error = driver
                .dsl_preview(
                    mm_dsl::MeerkatMachineInput::BindInputAuthority {
                        input_id: input_id.to_string(),
                        authority_binding: "different-association".into(),
                        authority_batch_key: batch.clone(),
                    },
                    "BindInputAuthority(conflicting live preview)",
                )
                .expect_err("the retained exact binding cannot change in preview");
            assert!(matches!(error, RuntimeDriverError::Internal(detail)
                if detail.contains("BindInputAuthority(conflicting live preview)")
                    && detail.contains("GuardRejected")));
            assert_eq!(driver.with_dsl_state(Clone::clone), before);
            assert_eq!(driver.post_admission_signal(), signal_before);
            if poison {
                assert!(authority.is_poisoned(), "preview cannot clear poison");
            }
        }
    }

    #[tokio::test]
    async fn terminal_archive_removes_both_native_authority_bindings() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("authority-archive"));
        let input = prompt_input("archive exact input");
        let input_id = input.id().clone();
        let key = input_id.to_string();
        driver.accept_input(input).await.expect("accepted input");
        // Exercise generated association custody and actual archival. These
        // opaque test values confer no authentication or operation permission.
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::BindInputAuthority {
                    input_id: key.clone(),
                    authority_binding: "exact-association".into(),
                    authority_batch_key: "exact-participants".into(),
                },
                "test immutable association",
            )
            .expect("bind accepted input");
        driver.with_dsl_state(|state| {
            assert!(state.input_authority_bindings.contains_key(&key));
            assert!(state.input_authority_batch_keys.contains_key(&key));
            let mut orphan = state.clone();
            orphan.input_phases.remove(&key);
            orphan.admission_authorized_plans.remove(&key);
            assert!(
                mm_dsl::MeerkatMachineAuthority::recover_from_state(orphan).is_err(),
                "orphan authority entries must fail the generated invariant"
            );
        });
        assert!(
            driver
                .abandon_queued_input(&input_id, InputAbandonReason::Stopped)
                .expect("ordinary terminal transition")
        );
        driver
            .archive_terminal_input_after_durable_commit(&input_id)
            .expect("exact terminal archival transition");
        driver.with_dsl_state(|state| {
            assert!(!state.input_phases.contains_key(&key));
            assert!(!state.admission_authorized_plans.contains_key(&key));
            assert!(!state.input_authority_bindings.contains_key(&key));
            assert!(!state.input_authority_batch_keys.contains_key(&key));
        });
        assert!(driver.ledger().get(&input_id).is_none());
    }

    #[test]
    fn recovered_terminal_lifecycle_requires_terminal_witness() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("recover-terminal-witness"));
        let input_id = InputId::new();
        let seed = InputStateSeed {
            phase: InputLifecycleState::Consumed,
            last_run_id: None,
            last_boundary_sequence: None,
            admission_sequence: None,
            terminal_outcome: None,
            attempt_count: 0,
            recovery_lane: None,
        };

        let err = driver
            .recover_terminal_input_lifecycle(&input_id, &seed, None)
            .expect_err("terminal recovery without terminal outcome must fail closed");
        assert!(
            matches!(&err, RuntimeDriverError::Internal(message) if message.contains("behavioral input terminality")),
            "unexpected recovery error: {err:?}"
        );

        let generated_err = driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::RecoverInputLifecycle {
                    input_id: input_id.to_string(),
                    phase: mm_dsl::InputPhase::Consumed,
                    terminal_kind: None,
                    superseded_by: None,
                    aggregate_id: None,
                    abandon_reason: None,
                    abandon_attempt_count: 0,
                    attempt_count: 0,
                    run_id: None,
                    boundary_sequence: None,
                    admission_sequence: None,
                    admission_sequence_recovery: None,
                    recovery_lane: None,
                    lane: None,
                    runtime_boundary: None,
                    runtime_execution_kind: None,
                    runtime_peer_response_terminal_apply_intent: None,
                    is_prompt: false,
                    live_boundary_delivery: None,
                },
                "RecoverInputLifecycle(test)",
            )
            .expect_err("generated recovery authority must reject missing terminal kind");
        assert!(
            matches!(&generated_err, RuntimeDriverError::Internal(message) if message.contains("RecoverInputLifecycle")),
            "unexpected generated recovery error: {generated_err:?}"
        );
    }

    #[test]
    fn recovered_max_attempts_terminal_reason_owns_attempt_payload() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("recover-max-attempts"));
        let input_id = InputId::new();
        let split_seed = InputStateSeed {
            phase: InputLifecycleState::Abandoned,
            last_run_id: None,
            last_boundary_sequence: None,
            admission_sequence: None,
            terminal_outcome: Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 3 },
            }),
            attempt_count: 2,
            recovery_lane: None,
        };

        let err = driver
            .recover_terminal_input_lifecycle(&input_id, &split_seed, None)
            .expect_err("max-attempts recovery must reject a split attempt witness");
        assert!(
            matches!(&err, RuntimeDriverError::Internal(message) if message.contains("RecoverInputLifecycle")),
            "unexpected recovery error: {err:?}"
        );

        let below_policy_seed = InputStateSeed {
            phase: InputLifecycleState::Abandoned,
            last_run_id: None,
            last_boundary_sequence: None,
            admission_sequence: None,
            terminal_outcome: Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 2 },
            }),
            attempt_count: 2,
            recovery_lane: None,
        };

        let err = driver
            .recover_terminal_input_lifecycle(&input_id, &below_policy_seed, None)
            .expect_err("max-attempts recovery must reject attempts below machine policy");
        assert!(
            matches!(&err, RuntimeDriverError::Internal(message) if message.contains("RecoverInputLifecycle")),
            "unexpected recovery policy error: {err:?}"
        );

        let err = crate::meerkat_machine::authorize_stored_input_state_seed(
            &input_id,
            &below_policy_seed,
        )
        .expect_err("stored max-attempts seed must reject attempts below machine policy");
        assert!(
            err.contains("stored input-state seed"),
            "unexpected stored seed policy error: {err:?}"
        );
    }

    #[test]
    fn resolve_admission_uses_generated_machine_phase_not_control_projection() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("phase-drift"));
        force_control_shadow(
            &mut driver,
            RuntimeState::Running,
            Some(RunId::new()),
            Some(RuntimeState::Attached),
        );

        let input = peer_message_input();
        let projected = driver.resolve_admission(&input).unwrap();
        assert!(projected.requires_active_runtime_pre_admission());
        let flags = projected.coarse_flags();
        assert_eq!(projected.policy().wake_mode, WakeMode::WakeIfIdle);
        assert!(!flags.interrupt_yielding);
        assert!(!flags.request_immediate_processing);
    }

    // Resumable-run primitives.

    #[test]
    fn settle_refuses_a_reason_that_needs_a_receipt() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("settle-reasons"));
        for reason in [
            InputAbandonReason::Retired,
            InputAbandonReason::Reset,
            InputAbandonReason::Stopped,
            InputAbandonReason::Destroyed,
            InputAbandonReason::NeverExecuted,
        ] {
            let error = driver
                .settle_resumable_run_inputs(&RunId::new(), reason.clone())
                .expect_err("a reason that needs a receipt is refused");
            assert!(
                error.to_string().contains("without a receipt only"),
                "{reason:?}: {error}"
            );
        }
    }

    #[test]
    fn primitives_refuse_a_run_that_is_not_marked() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("unmarked-run"));
        let run_id = RunId::new();
        assert!(driver.release_resumable_run_inputs(&run_id).is_err());
        assert!(
            driver
                .settle_resumable_run_inputs(&run_id, InputAbandonReason::ResumeRefused)
                .is_err()
        );
        assert!(
            driver
                .end_resumable_run(&run_id, &InputAbandonReason::Retired)
                .is_err()
        );
    }

    /// The machine records a discarded input of the stored cursor only for
    /// the run it has marked resumable, and the record outlives the mark:
    /// the stored cursor names the input until the continued run commits a
    /// round of its own.
    #[test]
    fn a_discarded_cursor_input_is_recorded_only_for_the_marked_run() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("discarded-input"));
        let run_id = RunId::new();
        let other = RunId::new();
        let discarded = InputId::new();
        let recorded = |driver: &EphemeralRuntimeDriver| {
            driver.with_dsl_state(|state| {
                state
                    .recovery_discarded_cursor_inputs
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
            })
        };
        assert!(
            !driver.record_recovery_discarded_cursor_input(&run_id, &discarded),
            "no run is marked: the machine refuses the record"
        );
        assert!(driver.mark_run_resumable(&run_id));
        assert!(
            !driver.record_recovery_discarded_cursor_input(&other, &discarded),
            "another run than the marked one: the machine refuses the record"
        );
        assert_eq!(recorded(&driver), Vec::<String>::new());
        assert!(driver.record_recovery_discarded_cursor_input(&run_id, &discarded));
        assert!(
            driver.record_recovery_discarded_cursor_input(&run_id, &discarded),
            "recording an input already recorded changes nothing"
        );
        assert_eq!(recorded(&driver), vec![discarded.to_string()]);
        driver
            .end_resumable_run(&run_id, &InputAbandonReason::Retired)
            .expect("the marked run ends");
        assert_eq!(
            recorded(&driver),
            vec![discarded.to_string()],
            "the record is a fact of the registration: it stays when the mark clears"
        );
        assert!(
            !driver.record_recovery_discarded_cursor_input(&run_id, &InputId::new()),
            "the mark is gone: the machine refuses a further record"
        );
    }

    #[test]
    fn a_marked_run_ends_once_and_records_its_terminal() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("marked-run"));
        let run_id = RunId::new();
        let other = RunId::new();
        assert!(driver.mark_run_resumable(&run_id));
        assert!(
            !driver.mark_run_resumable(&other),
            "one run is resumable at a time"
        );
        assert_eq!(
            driver.with_dsl_state(|state| state.resumable_run_id.clone()),
            Some(mm_dsl::RunId::from_domain(&run_id))
        );
        driver
            .end_resumable_run(&run_id, &InputAbandonReason::Retired)
            .expect("the marked run ends");
        assert_eq!(
            driver.with_dsl_state(|state| state.resumable_run_id.clone()),
            None
        );
        assert_eq!(
            driver.with_dsl_state(|state| state.turn_terminal_run_id.clone()),
            Some(mm_dsl::RunId::from_domain(&run_id))
        );
        assert!(
            driver
                .end_resumable_run(&run_id, &InputAbandonReason::Retired)
                .is_err(),
            "an ended run is no longer resumable"
        );
    }

    /// Where the driver's marked run stands with its admission, as a host's
    /// poll composes it: the machine's mark, the machine's hold and the
    /// registration's note, read together.
    fn admission_state_of(
        driver: &EphemeralRuntimeDriver,
    ) -> Option<crate::resumed_run_admission::ResumedRunAdmissionState> {
        let mark = driver.with_dsl_state(|state| {
            state
                .resumable_run_id
                .as_ref()
                .and_then(crate::meerkat_machine::dsl_authority::current_run_id_from_dsl)
        });
        crate::resumed_run_admission::resumed_run_admission_state(
            mark.as_ref(),
            driver.resumed_run_admission_held().as_ref(),
            driver.resumed_run_admission_note(),
            meerkat_core::time_compat::Instant::now(),
        )
    }

    /// The rounds, cause and reason of a held run, or `None` for a held run
    /// with no note; panics for a run that is not held.
    fn held_rounds_of(
        driver: &EphemeralRuntimeDriver,
    ) -> Option<(
        u64,
        crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause,
        String,
    )> {
        match admission_state_of(driver) {
            Some(crate::resumed_run_admission::ResumedRunAdmissionState::Held(held)) => held
                .undecided
                .map(|undecided| (undecided.rounds, undecided.cause, undecided.reason)),
            other => panic!("the run reads held: {other:?}"),
        }
    }

    fn hold_unavailable(driver: &mut EphemeralRuntimeDriver, run_id: &RunId, reason: &str) {
        driver
            .hold_resumed_run_for_admission(
                run_id,
                crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause::AnsweredUnavailable,
                reason,
            )
            .expect("the machine holds the marked run");
    }

    /// Held is the machine's: a run the machine holds for which this
    /// registration noted no round reads held, with its rounds absent, never
    /// as not held. A hold then notes the round.
    #[test]
    fn a_run_the_machine_holds_with_no_note_reads_held_with_its_rounds_absent() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("held-no-note"));
        let run_id = RunId::new();
        assert_eq!(admission_state_of(&driver), None, "no mark, no answer");
        assert!(driver.mark_run_resumable(&run_id));
        assert_eq!(
            admission_state_of(&driver),
            Some(crate::resumed_run_admission::ResumedRunAdmissionState::MarkedNotHeld)
        );
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::HoldResumedRunForAdmission {
                    run_id: mm_dsl::RunId::from_domain(&run_id),
                },
                "HoldResumedRunForAdmission",
            )
            .expect("the machine holds the marked run");
        assert_eq!(
            held_rounds_of(&driver),
            None,
            "the machine's hold alone reads held, its rounds absent"
        );
        hold_unavailable(&mut driver, &run_id, "first round");
        assert_eq!(
            held_rounds_of(&driver),
            Some((
                1,
                crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause::AnsweredUnavailable,
                "first round".to_string()
            ))
        );
    }

    /// A second run held in the same registration starts over: the first
    /// run's rounds, cause and reason are never shown for it, before or
    /// after its own first round.
    #[test]
    fn a_second_run_held_in_one_registration_starts_its_rounds_over() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("second-held-run"));
        let first = RunId::new();
        assert!(driver.mark_run_resumable(&first));
        hold_unavailable(&mut driver, &first, "first run, round one");
        hold_unavailable(&mut driver, &first, "first run, round two");
        assert_eq!(
            held_rounds_of(&driver).map(|(rounds, _, reason)| (rounds, reason)),
            Some((2, "first run, round two".to_string()))
        );
        driver
            .end_resumable_run(&first, &InputAbandonReason::Retired)
            .expect("the first run is settled");
        assert_eq!(
            admission_state_of(&driver),
            None,
            "a settled run is answered no more"
        );

        let second = RunId::new();
        assert!(driver.mark_run_resumable(&second));
        assert_eq!(
            admission_state_of(&driver),
            Some(crate::resumed_run_admission::ResumedRunAdmissionState::MarkedNotHeld),
            "the first run's note does not make the second run held"
        );
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::HoldResumedRunForAdmission {
                    run_id: mm_dsl::RunId::from_domain(&second),
                },
                "HoldResumedRunForAdmission",
            )
            .expect("the machine holds the second run");
        assert_eq!(
            held_rounds_of(&driver),
            None,
            "the first run's rounds are never the second run's"
        );
        driver
            .hold_resumed_run_for_admission(
                &second,
                crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause::TimedOut,
                "second run, round one",
            )
            .expect("the machine holds the second run");
        assert_eq!(
            held_rounds_of(&driver),
            Some((
                1,
                crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause::TimedOut,
                "second run, round one".to_string()
            )),
            "its rounds count from one, with its own cause and reason"
        );
    }

    /// A hold the machine refuses notes nothing: a run that is not marked
    /// gets no note, and the note of the run that is held stays as it was.
    #[test]
    fn a_hold_the_machine_refuses_notes_nothing_and_forgets_nothing() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("refused-hold"));
        let held = RunId::new();
        assert!(driver.mark_run_resumable(&held));
        hold_unavailable(&mut driver, &held, "the held run's round");
        let unmarked = RunId::new();
        assert!(
            driver
                .hold_resumed_run_for_admission(
                    &unmarked,
                    crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause::TimedOut,
                    "a run the machine does not mark",
                )
                .is_err(),
            "the machine refuses to hold a run it does not mark"
        );
        assert_eq!(
            held_rounds_of(&driver),
            Some((
                1,
                crate::resumed_run_admission::ResumedRunAdmissionUndecidedCause::AnsweredUnavailable,
                "the held run's round".to_string()
            )),
            "the refused hold changed nothing of the held run's note"
        );
    }

    /// A recycle of the driver keeps the machine's mark and hold, and with
    /// them the registration's note of the held run and the time since its
    /// mark.
    #[test]
    fn a_recycle_keeps_the_held_runs_note_and_the_time_since_its_mark() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("recycled-hold"));
        let run_id = RunId::new();
        assert!(driver.mark_run_resumable(&run_id));
        hold_unavailable(&mut driver, &run_id, "before the recycle");
        std::thread::sleep(std::time::Duration::from_millis(30));
        let before = driver
            .resumable_mark_elapsed(&run_id, meerkat_core::time_compat::Instant::now())
            .expect("the mark of the run is stamped");
        driver
            .recycle_preserving_work()
            .expect("the driver recycles");
        assert_eq!(
            held_rounds_of(&driver).map(|(rounds, _, reason)| (rounds, reason)),
            Some((1, "before the recycle".to_string())),
            "the recycle keeps the held run's note"
        );
        assert!(
            driver
                .resumable_mark_elapsed(&run_id, meerkat_core::time_compat::Instant::now())
                .is_some_and(|elapsed| elapsed >= before),
            "and the time since its mark goes on"
        );
    }

    /// The time since a run's mark starts at the mark, goes on when the same
    /// run is marked again (a mark restored after a reset or a destroy that
    /// failed), starts over for a suspension's mark, and is not known (never
    /// zero) for a run the stamp does not name.
    #[test]
    fn the_time_since_a_mark_goes_on_for_the_same_run_and_starts_over_for_a_suspension() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("mark-stamp"));
        let run_id = RunId::new();
        assert!(driver.mark_run_resumable(&run_id));
        std::thread::sleep(std::time::Duration::from_millis(30));
        driver.note_resumable_mark(&run_id);
        assert!(
            driver
                .resumable_mark_elapsed(&run_id, meerkat_core::time_compat::Instant::now())
                .is_some_and(|elapsed| elapsed >= std::time::Duration::from_millis(30)),
            "the same run marked again keeps its stamp"
        );
        assert_eq!(
            driver.resumable_mark_elapsed(&RunId::new(), meerkat_core::time_compat::Instant::now()),
            None,
            "another run has no time of this stamp: not known, never zero"
        );
        driver.restamp_resumable_mark(&run_id);
        assert!(
            driver
                .resumable_mark_elapsed(&run_id, meerkat_core::time_compat::Instant::now())
                .is_some_and(|elapsed| elapsed < std::time::Duration::from_millis(30)),
            "a suspension's mark starts the time over"
        );
    }

    #[test]
    fn releasing_a_marked_run_without_kept_inputs_requeues_nothing() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("release-empty"));
        let run_id = RunId::new();
        assert!(driver.mark_run_resumable(&run_id));
        assert_eq!(
            driver
                .release_resumable_run_inputs(&run_id)
                .expect("the marked run is released"),
            Vec::<InputId>::new()
        );
        assert_eq!(
            driver.with_dsl_state(|state| state.resumable_run_id.clone()),
            None
        );
    }

    /// The quiescence counter at S3 (meerkat_machine/driver.rs
    /// `machine_begin_resumed_run`): the Prepare that starts a marked
    /// resumable run under its own id bumps once. The ResumeRun that follows
    /// is applied inside the same hold of the authority's lock.
    #[tokio::test]
    async fn the_quiescence_counter_moves_at_s3_a_resumed_runs_prepare() {
        use crate::meerkat_machine::driver::{
            DriverEntry, ResumedRunStart, machine_begin_resumed_run, machine_suspend_run_for_stop,
        };

        let (mut driver, _durable_id, _ephemeral_id, staged_id) =
            stop_classification_fixture("quiescence-s3-resumed-prepare").await;
        let run_id = driver
            .current_run_id()
            .expect("the fixture's run is current");
        driver
            .dsl_apply(
                mm_dsl::MeerkatMachineInput::StartConversationRun {
                    run_id: mm_dsl::RunId::from_domain(&run_id),
                    primitive_kind: mm_dsl::TurnPrimitiveKind::ConversationTurn,
                    admitted_content_shape: mm_dsl::ContentShape::Conversation,
                    vision_enabled: false,
                    image_tool_results_enabled: false,
                    max_extraction_retries: 0,
                },
                "StartConversationRun",
            )
            .expect("the run's turn starts");
        let mut entry = DriverEntry::Ephemeral(driver);
        assert!(
            machine_suspend_run_for_stop(
                &mut entry,
                &run_id,
                true,
                mm_dsl::RunSuspensionCause::FenceGap
            )
            .expect("the machine answers"),
            "a fence gap suspends the run and marks it resumable"
        );

        let counter = entry.quiescence_counter();
        let before = counter.load();
        let started =
            machine_begin_resumed_run(&mut entry, &run_id).expect("the marked run resumes");
        assert_eq!(
            started,
            ResumedRunStart::Started {
                input_ids: vec![staged_id]
            },
            "the run is current again with its bound input"
        );
        assert_eq!(
            counter.load(),
            before + 1,
            "S3: the resumed run's Prepare bumps once"
        );
        let DriverEntry::Ephemeral(driver) = entry else {
            panic!("the entry stays ephemeral");
        };
        assert_eq!(driver.current_run_id(), Some(run_id));
    }

    /// Records `count` events through the driver's recording door and
    /// returns the inputs they name, oldest first.
    fn record_events(driver: &mut EphemeralRuntimeDriver, count: usize) -> Vec<InputId> {
        (0..count)
            .map(|_| {
                let input_id = InputId::new();
                driver.emit_event(RuntimeEvent::InputLifecycle(InputLifecycleEvent::Queued {
                    input_id: input_id.clone(),
                }));
                input_id
            })
            .collect()
    }

    /// Drains the driver and returns the inputs the drained events name, in
    /// the order the drain returned them.
    fn drain_named_inputs(driver: &mut EphemeralRuntimeDriver) -> Vec<InputId> {
        let drained = driver.drain_events();
        let drained_count = drained.len();
        let named: Vec<InputId> = drained
            .into_iter()
            .filter_map(|envelope| match envelope.event {
                RuntimeEvent::InputLifecycle(InputLifecycleEvent::Queued { input_id }) => {
                    Some(input_id)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            named.len(),
            drained_count,
            "every drained event is one this test recorded"
        );
        named
    }

    /// Asserts that a drain returned exactly `expected`, in order. A failure
    /// names the counts or the first entry that differs, not the lists.
    fn assert_drained_inputs(actual: &[InputId], expected: &[InputId], what: &str) {
        assert_eq!(actual.len(), expected.len(), "{what}: count");
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(actual, expected, "{what}: entry {index}");
        }
    }

    /// A rollback snapshot carries no recorded event. One taken after 5,000
    /// recorded events and restored after a drain puts none of them back:
    /// what a drain handed out is the caller's, and the record stays empty.
    #[test]
    fn a_rollback_snapshot_carries_no_recorded_event() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("event-record-snapshot"));
        record_events(&mut driver, 5_000);

        let snapshot = driver.rollback_snapshot();
        assert!(
            !driver.drain_events().is_empty(),
            "the recorded events are drained"
        );
        driver.restore_rollback_snapshot(snapshot);

        let restored = driver.drain_events().len();
        assert_eq!(
            restored, 0,
            "the restored snapshot put {restored} events back into the record"
        );
    }

    /// A restore drops exactly the events recorded after its snapshot and
    /// keeps the ones recorded before it, in order. Nested snapshots restore
    /// in stack order, each to its own point.
    #[test]
    fn a_rollback_restore_drops_exactly_the_events_recorded_after_its_snapshot() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("event-record-restore"));
        let before_outer = record_events(&mut driver, 10);
        let outer = driver.rollback_snapshot();
        let before_inner = record_events(&mut driver, 3);
        let inner = driver.rollback_snapshot();
        record_events(&mut driver, 7);

        driver.restore_rollback_snapshot(inner);
        // Read the record at this point through a copy: a drain of the
        // driver itself would empty what the outer restore is checked on.
        let mut at_inner_restore = driver.clone();
        assert_drained_inputs(
            &drain_named_inputs(&mut at_inner_restore),
            &[before_outer.clone(), before_inner].concat(),
            "the inner restore drops the seven events recorded after it",
        );

        driver.restore_rollback_snapshot(outer);
        assert_drained_inputs(
            &drain_named_inputs(&mut driver),
            &before_outer,
            "the outer restore drops every event recorded after it",
        );
    }

    /// A restore does not bring back what the bound dropped since its
    /// snapshot. 200 undrained events and 100 more pass the bound of 256 by
    /// 44: the restore drops the 100 and leaves the newest 156 of the 200.
    #[test]
    fn a_rollback_restore_does_not_bring_back_events_the_bound_dropped() {
        let mut driver = EphemeralRuntimeDriver::new(LogicalRuntimeId::new("event-record-bound"));
        let before = record_events(&mut driver, 200);
        let snapshot = driver.rollback_snapshot();
        record_events(&mut driver, 100);

        driver.restore_rollback_snapshot(snapshot);
        assert_drained_inputs(
            &drain_named_inputs(&mut driver),
            &before[44..],
            "the restore keeps the events recorded before it that the bound still holds",
        );
    }

    /// A drain does not move the count a snapshot is taken against. A
    /// restore after a drain still drops what was recorded since its
    /// snapshot, the events recorded after the drain included, and the
    /// record works on.
    #[test]
    fn a_rollback_restore_after_a_drain_drops_what_was_recorded_since_its_snapshot() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("event-record-restore-after-drain"));
        record_events(&mut driver, 5);
        let snapshot = driver.rollback_snapshot();
        record_events(&mut driver, 3);
        assert_eq!(
            driver.drain_events().len(),
            8,
            "the drain hands out all eight"
        );
        record_events(&mut driver, 2);

        driver.restore_rollback_snapshot(snapshot);
        let restored = driver.drain_events().len();
        assert_eq!(
            restored, 0,
            "the two events recorded after the snapshot are dropped by its restore"
        );
        let later = record_events(&mut driver, 4);
        assert_drained_inputs(
            &drain_named_inputs(&mut driver),
            &later,
            "the record works on after the restore",
        );
    }

    /// Restores out of stack order, the outer snapshot first and then the
    /// inner: the inner one's mark is above the count by then. It drops
    /// nothing more and brings nothing back.
    #[test]
    fn rollback_restores_out_of_stack_order_drop_nothing_more() {
        let mut driver =
            EphemeralRuntimeDriver::new(LogicalRuntimeId::new("event-record-out-of-order"));
        let before = record_events(&mut driver, 4);
        let outer = driver.rollback_snapshot();
        record_events(&mut driver, 3);
        let inner = driver.rollback_snapshot();
        record_events(&mut driver, 2);

        driver.restore_rollback_snapshot(outer);
        driver.restore_rollback_snapshot(inner);
        let after = record_events(&mut driver, 1);
        assert_drained_inputs(
            &drain_named_inputs(&mut driver),
            &[before, after].concat(),
            "the outer restore, the inner restore, then one more event",
        );
    }
}
